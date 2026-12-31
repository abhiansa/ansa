//! Parse external links into inert requests. Catalog and extension eligibility
//! are checked against the current profile by the launcher.

use std::collections::BTreeMap;

use ansa_domain::{BuiltinCommand, Command, CommandId, CommandKind, is_deeplink_search_text};
use ansa_quicklinks::{encode_component, is_unreserved, is_web_scheme, scheme_of};
use percent_encoding::percent_decode_str;

pub const SCHEME: &str = "ansa";
const COMMAND_ROUTE: &str = "ansa://command/?id=";
const MAX_URL_BYTES: usize = 4096;

// Intentionally no Debug implementation: these values can be private.
pub enum Link {
    Command(CommandId),
    View(View),
    Settings(Settings),
    Search {
        query: String,
        provider: Option<SearchProvider>,
    },
    ExtensionSearch {
        id: CommandId,
        action: String,
        query: String,
    },
}

#[derive(Clone, Copy)]
pub enum View {
    Launcher,
    Extensions,
}

#[derive(Clone, Copy)]
pub enum Settings {
    General,
    Appearance,
    Home,
    Behavior,
}

impl Settings {
    pub const fn key(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Appearance => "appearance",
            Self::Home => "home",
            Self::Behavior => "behavior",
        }
    }
}

#[derive(Clone, Copy)]
pub enum SearchProvider {
    Weather,
    Flight,
    Stock,
}

impl SearchProvider {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Weather => "Weather",
            Self::Flight => "Flight tracker",
            Self::Stock => "Stock quote",
        }
    }

    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Weather => "weather ",
            Self::Flight => "flight ",
            Self::Stock => "stock ",
        }
    }
}

/// Recognizes a potential deeplink argument, including malformed ansa URLs,
/// so that callers can reject it rather than treating it as a normal launch.
pub fn is_deeplink_arg(arg: &str) -> bool {
    arg.split_once(':')
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case(SCHEME))
}

const INVALID: &str = "Unsupported or malformed ansa link.";

pub fn parse(url: &str) -> Result<Link, &'static str> {
    if url.len() > MAX_URL_BYTES {
        return Err(INVALID);
    }
    let (scheme, route) = url.split_once("://").ok_or(INVALID)?;
    if !scheme.eq_ignore_ascii_case(SCHEME) {
        return Err(INVALID);
    }
    let (route, query) = route.split_once('?').ok_or(INVALID)?;
    let route = route.strip_suffix('/').unwrap_or(route);
    let mut params = BTreeMap::new();
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').ok_or(INVALID)?;
        if !matches!(key, "id" | "section" | "q" | "provider" | "action")
            || params.contains_key(key)
        {
            return Err(INVALID);
        }
        params.insert(
            key,
            decode(value, key == "id" && route.eq_ignore_ascii_case("command"))?,
        );
    }
    let mut take = |key| params.remove(key).ok_or(INVALID);
    let link = match route.to_ascii_lowercase().as_str() {
        "command" => {
            let id = CommandId::new(take("id")?).map_err(|_| INVALID)?;
            if params.is_empty() {
                return Ok(Link::Command(id));
            }
            if id.namespace() != "extension" || !is_slug(id.local()) || id.local() == "manage" {
                return Err(INVALID);
            }
            let action = params
                .remove("action")
                .filter(|value| is_slug(value))
                .ok_or(INVALID)?;
            let query = params
                .remove("q")
                .filter(|value| is_deeplink_search_text(value))
                .ok_or(INVALID)?;
            Link::ExtensionSearch { id, action, query }
        }
        "view" => Link::View(match take("id")?.as_str() {
            "launcher" => View::Launcher,
            "extensions" => View::Extensions,
            _ => return Err(INVALID),
        }),
        "settings" => Link::Settings(match take("section")?.as_str() {
            "general" => Settings::General,
            "appearance" => Settings::Appearance,
            "home" => Settings::Home,
            "behavior" => Settings::Behavior,
            _ => return Err(INVALID),
        }),
        "search" => {
            let query = take("q")?;
            if !is_deeplink_search_text(&query) {
                return Err(INVALID);
            }
            let provider = match params.remove("provider").as_deref() {
                None => None,
                Some("weather") => Some(SearchProvider::Weather),
                Some("flight") => Some(SearchProvider::Flight),
                Some("stock") => Some(SearchProvider::Stock),
                _ => return Err(INVALID),
            };
            Link::Search { query, provider }
        }
        _ => return Err(INVALID),
    };
    params.is_empty().then_some(link).ok_or(INVALID)
}

fn is_slug(value: &str) -> bool {
    (1..=32).contains(&value.len())
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn decode(encoded: &str, legacy_id: bool) -> Result<String, &'static str> {
    if encoded.is_empty() {
        return Err(INVALID);
    }
    // Validate all escapes before decoding exactly once. Keys are never decoded.
    let mut parts = encoded.as_bytes().split(|byte| *byte == b'%');
    let plain_byte = |&byte: &u8| is_unreserved(byte) || (legacy_id && byte == b':');
    if !parts.next().is_some_and(|part| part.iter().all(plain_byte))
        || !parts.all(|part| {
            part.len() >= 2
                && part[..2].iter().all(u8::is_ascii_hexdigit)
                && part[2..].iter().all(plain_byte)
        })
    {
        return Err(INVALID);
    }
    let decoded = percent_decode_str(encoded)
        .decode_utf8()
        .map_err(|_| INVALID)?;
    if decoded.chars().any(char::is_control) {
        return Err(INVALID);
    }
    Ok(decoded.into_owned())
}

/// Only stable catalog commands with a supported root action may be linked.
/// Check this when showing Copy Deeplink and again immediately before running.
pub fn is_linkable(command: &Command) -> bool {
    target_id(command).is_some()
}

/// Return the portable ID encoded in a link. Rune's fallback catalog also
/// supplies the macOS/Linux desktop catalog and retains older IDs for these
/// built-ins so existing favorites and usage history keep working.
pub fn target_id(command: &Command) -> Option<CommandId> {
    let linkable = match &command.kind {
        CommandKind::Builtin(builtin) => {
            let canonical = CommandId::builtin(*builtin);
            let legacy = matches!(
                (builtin, command.id.as_str()),
                (BuiltinCommand::About, "ansa:about")
                    | (BuiltinCommand::Settings, "ansa:settings")
                    | (BuiltinCommand::RefreshApplications, "ansa:refresh")
            );
            return (legacy || command.id == canonical).then_some(canonical);
        }
        CommandKind::Application { .. } => command.id.namespace() == "app",
        CommandKind::Quicklink { url } => {
            command.id.namespace() == "quicklink"
                && scheme_of(url).is_some_and(|scheme| is_web_scheme(&scheme))
        }
        CommandKind::FileQuicklink { .. } => false,
        CommandKind::Feature { namespace } => {
            command.id.namespace() == namespace
                && (namespace == "extension"
                    || matches!(
                        command.id.as_str(),
                        crate::CLIPBOARD_MANAGE_COMMAND_ID
                            | crate::SNIPPET_MANAGE_COMMAND_ID
                            | crate::SCRIPT_MANAGE_COMMAND_ID
                            | crate::WINDOW_CATALOG_COMMAND_ID
                    ))
        }
    };
    linkable.then(|| command.id.clone())
}

/// Create a shareable URL from the stable ID, independent of aliases and titles.
pub fn command_url(command: &Command) -> Option<String> {
    let target = target_id(command)?;
    let url = format!("{COMMAND_ROUTE}{}", encode_component(target.as_str()));
    (url.len() <= MAX_URL_BYTES).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ansa_domain::BuiltinCommand;

    #[test]
    fn stable_ids_round_trip_without_reinterpreting_encoded_data() {
        let id = CommandId::new("app:éditeur/one%20&x=more#v").unwrap();
        let command = Command::new(
            id.clone(),
            "Editor",
            CommandKind::Application {
                path: "editor".into(),
            },
        );
        let url = command_url(&command).unwrap();
        assert!(matches!(parse(&url), Ok(Link::Command(parsed)) if parsed == id));
        assert_eq!(url, command_url(&command.with_alias("edit")).unwrap());
        assert_eq!(
            command_url(&BuiltinCommand::About.command()).as_deref(),
            Some("ansa://command/?id=builtin%3Aabout")
        );
        assert!(matches!(
            parse("ANSA://COMMAND?id=builtin:about"),
            Ok(Link::Command(id)) if id == CommandId::builtin(BuiltinCommand::About)
        ));
    }

    #[test]
    fn legacy_rune_builtins_share_their_canonical_links() {
        for (id, builtin) in [
            ("ansa:about", BuiltinCommand::About),
            ("ansa:settings", BuiltinCommand::Settings),
            ("ansa:refresh", BuiltinCommand::RefreshApplications),
        ] {
            let legacy = Command::new(
                CommandId::new(id).unwrap(),
                builtin.title(),
                CommandKind::Builtin(builtin),
            );
            assert_eq!(command_url(&legacy), command_url(&builtin.command()));
        }
        let setup = Command::new(
            CommandId::new("ansa:setup").unwrap(),
            "Start Setup",
            CommandKind::Builtin(BuiltinCommand::Settings),
        );
        assert!(!is_linkable(&setup));
    }

    #[test]
    fn rejects_other_routes_malformed_ids_and_unsupported_parameters() {
        for url in [
            "https://command/?id=builtin%3Aabout",
            "ansa:command/?id=builtin%3Aabout",
            "ansa:nested://command/?id=builtin%3Aabout",
            "ansa://command.example/?id=builtin%3Aabout",
            "ansa://command@other/?id=builtin%3Aabout",
            "ansa://command:80/?id=builtin%3Aabout",
            "ansa://command//?id=builtin%3Aabout",
            "ansa://command/path?id=builtin%3Aabout",
            "ansa://command/?id=builtin%3Aabout#fragment",
            "ansa://command/?id=builtin%3Aabout&id=builtin%3Asettings",
            "ansa://command/?id=builtin%3Aabout&launchType=background",
            "ansa://command/?id=builtin%3A%",
            "ansa://command/?id=builtin%3A%FF",
            "ansa://command/?id=builtin%3A%00",
            "ansa://command/?id=builtin%3Aabout%0A",
            "ansa://command/?id=builtin%3AAbout+Ansa",
            "ansa://command/?id=builtin%253Aabout",
            "ansa://command/?id=about",
            "ansa://command/?id=",
        ] {
            assert!(parse(url).is_err(), "{url}");
        }
        let oversized = format!("{COMMAND_ROUTE}app%3A{}", "a".repeat(MAX_URL_BYTES));
        assert!(parse(&oversized).is_err());
    }

    #[test]
    fn parses_typed_navigation_search_and_extension_requests() {
        assert!(matches!(
            parse("ansa://view/?id=extensions"),
            Ok(Link::View(View::Extensions))
        ));
        assert!(matches!(
            parse("ansa://settings/?section=appearance"),
            Ok(Link::Settings(Settings::Appearance))
        ));
        assert!(matches!(
            parse("ansa://search/?provider=weather&q=S%C3%A3o%20Paulo"),
            Ok(Link::Search { provider: Some(SearchProvider::Weather), query }) if query == "São Paulo"
        ));
        assert!(matches!(
            parse("ansa://search/?q=A%26B"),
            Ok(Link::Search { provider: None, query }) if query == "A&B"
        ));
        assert!(matches!(
            parse("ansa://command/?q=123&action=search&id=extension%3Acatalog"),
            Ok(Link::ExtensionSearch { id, action, query }) if id.local() == "catalog" && action == "search" && query == "123"
        ));
    }

    #[test]
    fn denies_non_allowlisted_targets_keys_and_payloads() {
        for url in [
            "ansa://view/?id=clipboard",
            "ansa://view/?id=camera",
            "ansa://settings/?section=permissions",
            "ansa://search/?provider=arbitrary&q=test",
            "ansa://search/?q=test&%71=other",
            "ansa://search/?q=test&q=other",
            "ansa://search/?q=test&provider=stock&provider=stock",
            "ansa://search/?q=test&token=private",
            "ansa://search/?q=two+words",
            "ansa://search/?q=two%2520words",
            "ansa://search/?q=two%E2%80%AEwords",
            "ansa://search/?q=two%0Awords",
            "ansa://search/?q=%FF",
            "ansa://search/?q=%7B%22message%22%3A%22hello%22%7D",
            "ansa://search/?q=C%3A%5CData",
            "ansa://search/?q=https%3A%2F%2Fexample.com",
            "ansa://command/?id=app%3Aeditor&action=search&q=test",
            "ansa://command/?id=extension%3Amanage&action=search&q=test",
            "ansa://command/?id=extension%3Aexample&q=test",
            "ansa://command/?id=extension%3Aexample&action=search&q=test&provider=stock",
        ] {
            assert!(parse(url).is_err(), "{url}");
        }
        assert!(parse(&format!("ansa://search/?q={}", "a".repeat(121))).is_err());
        assert!(parse(&format!("ansa://search/?q={}", "%E4%BA%AC".repeat(81))).is_err());
    }

    #[test]
    fn only_catalog_navigation_and_supported_actions_can_be_linked() {
        let feature = |namespace: &str, local: &str| {
            Command::new(
                CommandId::from_parts(namespace, local).unwrap(),
                "Feature",
                CommandKind::Feature {
                    namespace: namespace.into(),
                },
            )
        };
        assert!(command_url(&feature("extension", "color-picker")).is_some());
        assert!(command_url(&feature("clipboard", "manage")).is_some());
        assert!(command_url(&feature("script", "manage")).is_some());
        assert!(command_url(&feature("script", "build")).is_none());
        assert!(command_url(&feature("snippet", "paste")).is_none());
        assert!(command_url(&feature("window", "left-half")).is_none());

        let quicklink = |url: &str| {
            Command::new(
                CommandId::new("quicklink:test").unwrap(),
                "Quicklink",
                CommandKind::Quicklink { url: url.into() },
            )
        };
        assert!(command_url(&quicklink("https://example.com")).is_some());
        assert!(command_url(&quicklink("file:///C:/example.txt")).is_none());
    }
}
