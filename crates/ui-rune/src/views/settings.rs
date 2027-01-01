//! Settings window with a searchable sidebar and opaque preference panes.

use std::collections::HashSet;

use ansa_domain::{Command, CommandKind};
use ansa_platform_api::host_lifecycle::HostBackend;
use ansa_storage::{LauncherPreferences, SettingKey, SettingValue};
use rune::{
    Align, BackdropBlur, Color, Cursor, Cx, El, HasPopup, ScrollSpec, Side, TextStyle, Tx, col, el,
    icon, row, text,
};

use crate::Launcher;
use crate::home::PreferenceControl;
use crate::hotkeys::ShortcutKind;
use crate::icon_tile::glyph_tile;
use crate::icons::Icon;
use crate::platform_ui;
use crate::root_lookup::{Feature, Provider, StockProvider};
use crate::settings::{
    EXTENSIONS_SECTION_INDEX, HotkeyEditor, SETTINGS_SECTIONS, SETTINGS_TITLEBAR_HEIGHT,
    section_controls, shortcut_status_label,
};
use crate::theme::{
    CARD_RADIUS, CHIP_RADIUS, CLEAR, CONTROL_RADIUS, CORNER_RADIUS, KEYCAP_RADIUS, Theme,
};

fn sans(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

fn mono(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).mono()
}

fn lookup_key_field(s: &Launcher, provider: Provider, t: &Theme) -> El {
    let label = format!("{} API key", provider.label());
    let field = rune::secret_input(s.root_lookup.key_edit(provider), sans(13.0, 450.0))
        .key(format!("root-key-{}", provider.label()))
        .label(label.clone())
        .placeholder("Enter API key", t.muted_text)
        .w_full()
        .min_h(34.0)
        .padding(8.0)
        .radius(CONTROL_RADIUS)
        .fill(t.field)
        .color(t.text)
        .on_secret_edit(move |s: &mut Launcher| s.root_lookup.key_edit_mut(provider));
    let button = |value, remove| {
        row()
            .key(format!("root-key-{}-{value}", provider.label()))
            .role("button")
            .label(format!("{value} {label}"))
            .focusable(true)
            .hit()
            .cursor(Cursor::Pointer)
            .padding(8.0)
            .radius(CONTROL_RADIUS)
            .hover(t.hover)
            .child(text(value).font(sans(12.0, 550.0)).color(t.text))
            .on_press(move |s: &mut Launcher, _: &mut Tx| s.save_root_lookup_key(provider, remove))
    };
    col()
        .w_full()
        .gap(6.0)
        .child(text(label.clone()).font(sans(13.0, 550.0)).color(t.text))
        .child(
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .child(field.w(0.0).grow(1.0))
                .child(button("Save", false))
                .child(button("Remove", true)),
        )
}

fn root_search_settings(s: &Launcher, t: &Theme) -> El {
    let prefs = &s.root_lookup.preferences;
    let toggles = [
        (
            "root-color",
            "Enable Color Conversion",
            "Preview colors and copy HEX, RGBA, HSL, or OKLCH.",
            prefs.color,
            Feature::Color,
        ),
        (
            "root-flight",
            "Enable Flight Tracker",
            "Look up flight numbers such as AA100. Inline status uses Aviationstack.",
            prefs.flight,
            Feature::Flight,
        ),
        (
            "root-weather",
            "Enable Weather",
            "See conditions and forecasts with queries like weather London tomorrow.",
            prefs.weather,
            Feature::Weather,
        ),
        (
            "root-stocks",
            "Enable Stock Quotes",
            "Show stock quotes in the launcher. Try $AAPL or stock VOD.L.",
            prefs.stocks,
            Feature::Stocks,
        ),
    ];
    let rows = toggles
        .into_iter()
        .map(|(key, title, hint, enabled, feature)| {
            toggle_row(key, title, hint, enabled, t, move |s, tx| {
                s.toggle_root_lookup(feature, tx);
            })
        });
    let mut keys = vec![
        segmented(
            "Stock quote provider",
            "Yahoo Finance needs no key. Choose Finnhub to use your API plan for US quotes.",
            [
                (
                    "Yahoo Finance",
                    prefs.stock_provider == StockProvider::Yahoo,
                    |s, _| {
                        s.set_stock_provider(StockProvider::Yahoo);
                    },
                ),
                (
                    "Finnhub",
                    prefs.stock_provider == StockProvider::Finnhub,
                    |s, _| {
                        s.set_stock_provider(StockProvider::Finnhub);
                    },
                ),
            ],
            t,
        ),
        section_title("Provider keys", "Keys are saved in the Ansa vault.", t),
        lookup_key_field(s, Provider::Aviationstack, t),
        lookup_key_field(s, Provider::Finnhub, t),
    ];
    if !s.root_lookup.key_notice.is_empty() {
        keys.push(
            text(s.root_lookup.key_notice.clone())
                .font(sans(12.0, 500.0))
                .color(t.muted_text)
                .wrap(),
        );
    }
    col()
        .w_full()
        .gap(10.0)
        .child(section_title(
            "Root Search",
            "Show instant answers in the launcher.",
            t,
        ))
        .child(card(rows.collect(), t))
        .child(card(keys, t))
}

fn keycap(label: &str, t: &Theme) -> El {
    row()
        .fill(t.surface_raised)
        .h(22.0)
        .min_w(22.0)
        .px(6.0)
        .center()
        .radius(7.0)
        .child(
            text(label.to_owned())
                .font(mono(10.5, 500.0))
                .color(t.muted_text),
        )
}

fn divider(t: &Theme, vertical: bool) -> El {
    let color = t.border_strong;
    let line = rune::canvas_with(move |[w, h], _| {
        let length = if vertical { h } else { w };
        let mut dots = rune::Shape::new();
        let mut at = 0.0;
        while at + 1.5 <= length {
            let (x, y) = if vertical { (0.0, at) } else { (at, 0.0) };
            dots = dots.rounded_rect([x, y, 1.5, 1.5], 0.75, color);
            at += 5.0;
        }
        dots
    });
    if vertical {
        line.w(1.5).h_full()
    } else {
        line.w_full().h(1.5)
    }
}

pub(super) fn card(children: Vec<El>, t: &Theme) -> El {
    let mut c = col().w_full();
    for child in children {
        c = c
            .child(divider(t, false))
            .child(col().w_full().py(12.0).justify_center().child(child));
    }
    c
}

pub(super) fn note(title: &str, body: &str, t: &Theme) -> El {
    col()
        .w_full()
        .px(16.0)
        .py(13.0)
        .gap(5.0)
        .radius(CARD_RADIUS)
        .border(1.5, t.border_strong)
        .border_dash(1.5, 3.5)
        .child(
            text(title.to_owned())
                .font(sans(13.0, 600.0).lh(18.0))
                .color(t.text),
        )
        .child(
            text(body.to_owned())
                .font(sans(12.0, 450.0).lh(18.0))
                .color(t.muted_text)
                .wrap(),
        )
}

pub(super) fn section_title(title: &str, subtitle: &str, t: &Theme) -> El {
    col()
        .w_full()
        .pb(14.0)
        .gap(2.0)
        .child(text(title.to_owned()).font(sans(18.0, 600.0)).color(t.text))
        .child(
            text(subtitle.to_owned())
                .font(sans(12.5, 450.0))
                .color(t.muted_text)
                .wrap(),
        )
}

pub(super) fn toggle_row<F>(
    key: impl rune::IntoMemoKey,
    title: &str,
    detail: &str,
    on: bool,
    t: &Theme,
    f: F,
) -> El
where
    F: Fn(&mut Launcher, &mut Tx) + 'static,
{
    let mut text_col = col().grow(1.0).min_w(0.0).gap(1.0).justify_center().child(
        text(title.to_owned())
            .font(sans(13.0, 500.0).lh(18.0))
            .color(t.text),
    );
    if !detail.is_empty() {
        text_col = text_col.child(
            text(detail.to_owned())
                .font(sans(11.0, 450.0).lh(16.0))
                .color(t.muted_text)
                .wrap(),
        );
    }
    row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(text_col)
        .child({
            let track = row()
                .key(key)
                .role("switch")
                .label(title.to_owned())
                .checked(on)
                .focusable(true)
                .hit()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut Launcher, tx: &mut Tx| f(s, tx))
                .size(36.0, 20.0)
                .padding(2.0)
                .radius(10.0)
                .fill(if on { t.accent } else { t.surface_raised })
                .hover(if on { t.accent_strong } else { t.border_strong })
                .items_center();
            let track = if on {
                track.justify_end()
            } else {
                track.justify_start()
            };
            track.child(el().size(16.0, 16.0).radius(8.0).fill(if on {
                t.on_accent
            } else {
                t.muted_text
            }))
        })
}

pub(super) fn action_row<F>(
    key: impl rune::IntoMemoKey,
    title: &str,
    value: &str,
    t: &Theme,
    f: F,
) -> El
where
    F: Fn(&mut Launcher, &mut Tx) + 'static,
{
    let action = row()
        .key(key)
        .role("button")
        .label(title.to_owned())
        .focusable(true)
        .hit()
        .h(28.0)
        .pl(8.0)
        .gap(8.0)
        .items_center()
        .radius(6.0)
        .hover(t.hover)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut Launcher, tx: &mut Tx| f(s, tx))
        .child(
            text(value.to_owned())
                .font(mono(11.0, 500.0).lh(18.0))
                .color(t.muted_text)
                .truncate()
                .max_w(260.0),
        )
        .child(icon(Icon::Right.rune(), 14.0).color(t.faint));
    row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(
            text(title.to_owned())
                .font(sans(13.0, 500.0).lh(18.0))
                .color(t.text)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
        .child(action)
}

type SegmentOption = (&'static str, bool, fn(&mut Launcher, &mut Tx));

pub(super) fn segmented(label: &str, detail: &str, options: [SegmentOption; 2], t: &Theme) -> El {
    let mut control = row().gap(4.0);
    for (name, active, action) in options {
        control = control.child(
            row()
                .fill(if active { t.accent } else { CLEAR })
                .key(name)
                .role("button")
                .label(name)
                .focusable(true)
                .hit()
                .h(28.0)
                .px(12.0)
                .center()
                .radius(8.0)
                .hover(if active { t.accent_strong } else { t.hover })
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut Launcher, tx: &mut Tx| action(s, tx))
                .child(text(name).font(sans(12.0, 550.0)).color(if active {
                    t.on_accent
                } else {
                    t.text
                })),
        );
    }
    row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(label.to_owned())
                        .font(sans(13.0, 500.0).lh(18.0))
                        .color(t.text),
                )
                .child(
                    text(detail.to_owned())
                        .font(sans(11.0, 450.0).lh(16.0))
                        .color(t.muted_text)
                        .wrap(),
                ),
        )
        .child(control)
}

const SIDEBAR: f32 = 224.0;
const HEADING_TOP: f32 = 24.0;
const SEARCH_HEIGHT: f32 = 34.0;
const GLOBAL: &[usize] = &[0, 2, 3, 4, 5, 10, 8];
const FEATURES: &[usize] = &[
    1,
    super::files::SECTION,
    crate::settings::DICTATION_SECTION_INDEX,
    crate::settings::MODELS_SECTION_INDEX,
    11,
    12,
    13,
    6,
    7,
    EXTENSIONS_SECTION_INDEX,
];

#[derive(Clone)]
struct Page {
    section: usize,
    extension: Option<String>,
    title: String,
    key: String,
}

impl Page {
    fn active(&self, s: &Launcher) -> bool {
        s.settings.section == self.section && s.settings.extension == self.extension
    }

    fn select(&self, s: &mut Launcher, tx: &mut Tx) {
        s.settings.section = self.section;
        s.settings.extension.clone_from(&self.extension);
        s.settings.focus = 0;
        s.settings.show_application_details = false;
        s.settings.camera_animation = Default::default();
        s.ai.editing = false;
        tx.scroll_into_view_in("settings-nav", self.key.clone());
    }
}

const CATALOG: &[(&str, &str)] = &[
    ("color", "Color Picker"),
    ("spotify", "Spotify"),
    ("github", "GitHub"),
    ("brew", "Homebrew"),
];

fn matching_pages(indices: &[usize], query: &str) -> Vec<Page> {
    indices
        .iter()
        .filter_map(|&section| {
            let (title, slug) = SETTINGS_SECTIONS[section];
            let keywords = match section {
                0 => "window size compact expanded shortcut setup command links profile vault",
                1 => "history retention ocr exclusions paste",
                2 => "glass theme light dark",
                3 => "favorites suggestions",
                4 => "usage learning reset",
                5 => "hotkeys shortcuts backend",
                8 => "clear rankings rescan reset",
                10 => "access privacy",
                super::files::SECTION => {
                    "index directories folders drives volumes hidden exclusions"
                }
                crate::settings::DICTATION_SECTION_INDEX => {
                    "speech microphone voice tinyasr whisper parakeet offline transcribe history model shortcut hold toggle language paste copy"
                }
                crate::settings::MODELS_SECTION_INDEX => {
                    "local models tinyasr whisper parakeet download delete storage speech transcription"
                }
                _ => "",
            };
            format!("{title} {keywords}")
                .to_lowercase()
                .contains(query)
                .then(|| Page {
                    section,
                    extension: None,
                    title: title.into(),
                    key: format!("settings-nav-{slug}"),
                })
        })
        .collect()
}

fn pages(s: &Launcher) -> [Vec<Page>; 3] {
    let query = s.settings.search.text.trim().to_lowercase();
    let extensions = s
        .extensions
        .extensions()
        .iter()
        .map(|e| (e.id.as_str(), e.name.as_str()))
        .chain(
            CATALOG
                .iter()
                .copied()
                .filter(|(id, _)| s.extensions.extension(id).is_none()),
        )
        .filter(|(_, name)| name.to_lowercase().contains(&query))
        .map(|(id, name)| Page {
            section: EXTENSIONS_SECTION_INDEX,
            extension: Some(id.into()),
            title: name.into(),
            key: format!("settings-nav-ext-{id}"),
        })
        .collect();
    [
        matching_pages(GLOBAL, &query),
        matching_pages(FEATURES, &query),
        extensions,
    ]
}

pub(crate) fn navigate(s: &mut Launcher, tx: &mut Tx, down: bool) -> bool {
    let items: Vec<_> = pages(s).into_iter().flatten().collect();
    if items.is_empty() {
        return false;
    }
    let len = items.len();
    let next = items.iter().position(|p| p.active(s)).map_or(0, |i| {
        if down {
            (i + 1) % len
        } else {
            (i + len - 1) % len
        }
    });
    items[next].select(s, tx);
    true
}

fn sidebar(s: &Launcher, t: &Theme, scale: f32) -> El {
    const PAGE_HEIGHT: f32 = 32.0;
    let input = rune::text_input(&s.settings.search, sans(13.0, 450.0).lh(18.0))
        .key("settings-search")
        .label("Search settings")
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .h(32.0)
        .py(6.0)
        .color(t.text)
        .placeholder("Search settings", t.muted_text)
        .on_edit(|s: &mut Launcher| &mut s.settings.search);
    let search = row()
        .w_full()
        .h(SEARCH_HEIGHT)
        .items_center()
        .px(10.0)
        .gap(8.0)
        .radius(CONTROL_RADIUS)
        .fill(t.field)
        .border(1.0, t.border)
        .child(icon(Icon::Search.rune(), 15.0).color(t.muted_text))
        .child(input);
    let mut list = col()
        .key("settings-nav")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .gap(2.0)
        .pb(16.0);
    let groups = pages(s);
    if groups.iter().all(Vec::is_empty) {
        list = list.child(
            text("No matching settings")
                .font(sans(13.0, 450.0))
                .color(t.muted_text),
        );
    }
    for (heading, items) in [None, Some("FEATURES"), Some("EXTENSIONS")]
        .into_iter()
        .zip(groups)
    {
        if items.is_empty() {
            continue;
        }
        if let Some(heading) = heading {
            list = list.child(
                row().w_full().px(10.0).pt(16.0).pb(3.0).child(
                    text(heading)
                        .font(sans(10.5, 550.0).lh(14.0))
                        .color(t.muted_text),
                ),
            );
        }
        for page in items {
            let active = page.active(s);
            let glyph = section_icon(page.section).filled_rune();
            let item = row()
                .key(page.key.clone())
                .role("button")
                .label(page.title.clone())
                .focusable(true)
                .hit()
                .w_full()
                .h(PAGE_HEIGHT)
                .pl(10.0)
                .pr(8.0)
                .items_center()
                .gap(10.0)
                .radius(8.0)
                .fill(if active { t.selected(t.glass) } else { CLEAR })
                .hover(t.hover)
                .cursor(Cursor::Pointer)
                .child(super::centered_glyph(
                    glyph,
                    PAGE_HEIGHT,
                    16.0,
                    if active { t.text } else { t.muted_text },
                    scale,
                ))
                .child(
                    text(page.title.clone())
                        .font(sans(13.5, 450.0).lh(PAGE_HEIGHT))
                        .color(if active && t.dark {
                            Color::WHITE
                        } else if active {
                            t.text
                        } else {
                            t.muted_text
                        })
                        .truncate()
                        .grow(1.0),
                )
                .on_press(move |s: &mut Launcher, tx: &mut Tx| page.select(s, tx));
            list = list.child(item);
        }
    }
    col()
        .w(SIDEBAR)
        .h_full()
        .px(12.0)
        .child(search)
        .child(el().h(16.0))
        .child(list)
}

pub(crate) fn settings_view(s: &Launcher, cx: &mut Cx<Launcher>) -> El {
    let glass = s.glass && !s.opaque_glass && !cx.system_reduced_transparency();
    let nav = Theme::new(s.light, glass);
    let t = Theme::new(s.light, false);
    cx.caption_color(t.text);
    let insets = cx.chrome_insets();
    let (w, h) = cx.window_size();
    let scale = cx.env().scale.max(0.1);
    let root = col().key("settings-root").w_full().h_full().fill(if glass {
        if t.dark {
            Color::srgb(0x282828).alpha(0.55)
        } else {
            nav.glass_tint
        }
    } else {
        t.surface
    });
    let root = if cfg!(target_os = "macos") && glass {
        t.macos_window_glass(root.radius(CORNER_RADIUS).clip_rounded(CORNER_RADIUS))
    } else if glass {
        root.system_material_with(
            rune::SystemMaterial::Glass,
            rune::MaterialParams::new()
                .saturation(1.08)
                .tint(t.background)
                .tint_opacity(if t.dark { 0.62 } else { 0.10 })
                .luminosity_opacity(0.58),
        )
    } else {
        root
    };
    let mac = cfg!(target_os = "macos");
    let title = row()
        .key("settings-titlebar")
        .w_full()
        .h(SETTINGS_TITLEBAR_HEIGHT)
        .items_center()
        .window_drag()
        .pl(insets.leading + 14.0)
        .pr(insets.trailing)
        .child(text("Settings").font(sans(13.0, 600.0)).color(nav.text));

    let content_height = if mac { h } else { h - SETTINGS_TITLEBAR_HEIGHT };
    let body = if let Some(ext) = s
        .settings
        .extension
        .as_deref()
        .and_then(|id| s.extensions.extension(id))
    {
        let command = Command::new(
            ansa_domain::CommandId::from_parts("extension", &ext.id)
                .expect("installed extension id"),
            ext.name.clone(),
            CommandKind::Feature {
                namespace: "extension".into(),
            },
        )
        .with_subtitle(ext.description.clone());
        extension_command_detail(s, &command, &t, scale)
    } else if let Some((_, name)) = CATALOG
        .iter()
        .find(|(id, _)| Some(*id) == s.settings.extension.as_deref())
    {
        col()
            .w_full()
            .pt(HEADING_TOP)
            .px(30.0)
            .child(section_title(
                name,
                "This extension isn’t installed. Review its permissions in the extension store.",
                &t,
            ))
            .child(card(
                vec![action_row(
                    "open-store",
                    "Browse extensions",
                    "Open store",
                    &t,
                    |s, tx| {
                        s.enter_feature_state(crate::features::FeatureKind::Extensions, "");
                        s.open_extension_store_at(s.settings.extension.clone());
                        tx.close_window();
                    },
                )],
                &t,
            ))
    } else if s.settings.section == 13 {
        extension_command_detail(s, &crate::daily::camera_command(), &t, scale)
    } else if s.settings.section == EXTENSIONS_SECTION_INDEX {
        extension_settings_view(s, &t, scale)
    } else {
        settings_content(s, &t, w - SIDEBAR, content_height)
    };
    let corners = [CARD_RADIUS, 0.0, 0.0, CARD_RADIUS];
    let pane = col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .fill(t.background)
        .corners(corners)
        .clip_corners(corners)
        .child(col().w_full().h(content_height).child(body));
    let rail = sidebar(s, &nav, scale).h(h - SETTINGS_TITLEBAR_HEIGHT);
    let (root, rail) = if mac {
        (root, col().w(SIDEBAR).h_full().child(title).child(rail))
    } else {
        (root.child(title), rail)
    };
    let mut root = root.child(row().w_full().h(content_height).child(rail).child(pane));
    if let Some(editor) = &s.settings.hotkey {
        root = root.child(hotkey_popover(s, editor, &t));
    }
    root
}

fn section_icon(index: usize) -> Icon {
    match index {
        0 => Icon::Settings,
        1 => Icon::ClipboardList,
        2 => Icon::Theme,
        3 => Icon::App,
        4 => Icon::Play,
        5 => Icon::Layers,
        6 => Icon::Sparkles,
        7 => Icon::Edit,
        8 => Icon::Refresh,
        9 => Icon::Puzzle,
        10 => Icon::CheckList,
        11 => Icon::Documents,
        12 => Icon::Terminal,
        13 => Icon::Camera,
        crate::settings::DICTATION_SECTION_INDEX => Icon::Microphone,
        crate::settings::MODELS_SECTION_INDEX => Icon::Layers,
        super::files::SECTION => Icon::Folder,
        _ => Icon::Settings,
    }
}

/// Includes hidden apps and disabled extensions so they can be re-enabled.
pub(crate) fn extension_commands(s: &Launcher) -> Vec<Command> {
    let mut seen = HashSet::new();
    let mut commands = Vec::new();
    for command in s
        .engine
        .catalog()
        .iter()
        .cloned()
        .chain(s.extensions.commands())
        .chain(crate::daily::app_commands(&s.native_entries))
        .chain(s.extensions.extensions().iter().filter_map(|extension| {
            Some(Command::new(
                ansa_domain::CommandId::from_parts("extension", &extension.id).ok()?,
                extension.name.clone(),
                CommandKind::Feature {
                    namespace: "extension".to_owned(),
                },
            ))
        }))
    {
        if seen.insert(command.id.as_str().to_owned()) {
            commands.push(command);
        }
    }
    commands.sort_by(|left, right| {
        let left_camera = left.id.as_str() == crate::daily::CAMERA_COMMAND_ID;
        let right_camera = right.id.as_str() == crate::daily::CAMERA_COMMAND_ID;
        right_camera
            .cmp(&left_camera)
            .then_with(|| left.title.to_lowercase().cmp(&right.title.to_lowercase()))
    });
    commands
}

pub(crate) fn resolved_extension_command_id(s: &Launcher) -> Option<String> {
    let commands = extension_commands(s);
    resolved_extension_command_id_in(s, &commands)
}

fn resolved_extension_command_id_in(s: &Launcher, commands: &[Command]) -> Option<String> {
    if let Some(selected) = s.settings.selected_command.as_deref()
        && commands
            .iter()
            .any(|command| command.id.as_str() == selected)
    {
        return Some(selected.to_owned());
    }
    if commands
        .iter()
        .any(|command| command.id.as_str() == crate::daily::CAMERA_COMMAND_ID)
    {
        return Some(crate::daily::CAMERA_COMMAND_ID.to_owned());
    }
    commands
        .first()
        .map(|command| command.id.as_str().to_owned())
}

fn extension_settings_view(s: &Launcher, t: &Theme, scale: f32) -> El {
    let commands = extension_commands(s);
    let selected_id = resolved_extension_command_id_in(s, &commands);
    let selected_command = selected_id
        .as_deref()
        .and_then(|id| commands.iter().find(|command| command.id.as_str() == id));
    let mut rows = col()
        .key("settings-extension-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(8.0)
        .gap(2.0);
    for command in &commands {
        let selected = selected_id.as_deref() == Some(command.id.as_str());
        let presentation = crate::result_presentation::command(command);
        let id = command.id.as_str().to_owned();
        let artwork = if id == crate::daily::CAMERA_COMMAND_ID {
            crate::views::camera::camera_badge(24.0, t, scale)
        } else {
            glyph_tile(presentation.glyph, 24.0, *t, selected, scale)
        };
        rows = rows.child(
            row()
                .key(format!("settings-extension-row-{id}"))
                .role("button")
                .label(command.title.clone())
                .focusable(true)
                .hit()
                .w_full()
                .h(42.0)
                .px(10.0)
                .gap(10.0)
                .items_center()
                .radius(8.0)
                .fill(if selected { t.selected(s.glass) } else { CLEAR })
                .hover(t.hover)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut Launcher, _tx: &mut Tx| {
                    s.settings.selected_command = Some(id.clone());
                    s.settings.show_application_details = false;
                    s.settings.camera_animation =
                        crate::views::camera::CameraSettingsState::default();
                })
                .child(artwork)
                .child(
                    text(command.title.clone())
                        .font(sans(13.0, if selected { 600.0 } else { 500.0 }))
                        .color(t.text)
                        .truncate()
                        .grow(1.0),
                )
                .child(
                    text(presentation.category.to_ascii_lowercase())
                        .font(mono(10.0, 500.0))
                        .color(t.faint),
                ),
        );
    }
    if commands.is_empty() {
        rows = rows.child(
            text("No commands available")
                .font(sans(12.5, 450.0))
                .color(t.muted_text),
        );
    }
    let left = col()
        .key("settings-extension-catalog")
        .w(312.0)
        .min_w(240.0)
        .h_full()
        .min_h(0.0)
        .child(
            row()
                .w_full()
                .h(46.0)
                .px(16.0)
                .gap(8.0)
                .items_center()
                .child(
                    text("Commands")
                        .font(sans(13.5, 600.0))
                        .color(t.text)
                        .grow(1.0),
                )
                .child(
                    text(commands.len().to_string())
                        .font(mono(10.5, 500.0))
                        .color(t.faint),
                ),
        )
        .child(divider(t, false))
        .child(
            row()
                .w_full()
                .h(30.0)
                .px(16.0)
                .gap(8.0)
                .items_center()
                .child(
                    text("Command")
                        .font(sans(11.0, 550.0))
                        .color(t.muted_text)
                        .grow(1.0),
                )
                .child(text("Type").font(sans(11.0, 550.0)).color(t.muted_text)),
        )
        .child(divider(t, false))
        .child(rows);
    let detail = match selected_command {
        Some(command) => extension_command_detail(s, command, t, scale),
        None => col()
            .key("settings-extension-detail")
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .center()
            .child(
                text("Select a command")
                    .font(sans(13.0, 450.0))
                    .color(t.muted_text),
            ),
    };
    row()
        .key("settings-extensions")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(left)
        .child(divider(t, true))
        .child(detail)
}

fn extension_command_detail(s: &Launcher, command: &Command, t: &Theme, scale: f32) -> El {
    let presentation = crate::result_presentation::command(command);
    let is_camera = command.id.as_str() == crate::daily::CAMERA_COMMAND_ID;
    let artwork = if is_camera {
        crate::views::camera::camera_badge(40.0, t, scale)
    } else {
        glyph_tile(presentation.glyph, 40.0, *t, false, scale)
    };
    let description = if is_camera {
        "Open camera to preview inside ansa.".to_owned()
    } else {
        command
            .subtitle
            .as_deref()
            .map(str::trim)
            .filter(|subtitle| !subtitle.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{} command in ansa.", presentation.category))
    };
    let mut content = col()
        .key("settings-extension-detail-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(24.0)
        .gap(0.0)
        .child(
            text("Description")
                .font(sans(12.5, 500.0))
                .color(t.muted_text),
        )
        .child(el().h(8.0))
        .child(
            text(description)
                .font(sans(15.5, 450.0))
                .color(t.text)
                .wrap(),
        );
    if is_camera {
        content =
            content
                .child(el().h(22.0))
                .child(crate::views::camera::camera_open_animation_control(
                    s, t, scale,
                ));
    } else if let CommandKind::Application { path } = &command.kind {
        let id = command.id.clone();
        let game_id = id.clone();
        let enabled = !s.home.history.disabled_applications.contains(id.as_str());
        let game = s.home.history.game_applications.contains(id.as_str());
        content = content
            .child(el().h(22.0))
            .child(toggle_row(
                "settings-application-enabled",
                "Show in launcher",
                "Include this application in search and favorites.",
                enabled,
                t,
                move |s, _tx| s.toggle_application_enabled(&id),
            ))
            .child(toggle_row(
                "settings-application-game",
                "Treat as game",
                "Include this application when searching for games.",
                game,
                t,
                move |s, _tx| s.toggle_application_game(&game_id),
            ))
            .child(toggle_row(
                "settings-application-advanced",
                "Show advanced options",
                "Inspect the native launch entry and its resolved arguments.",
                s.settings.show_application_details,
                t,
                |s, _tx| s.settings.show_application_details = !s.settings.show_application_details,
            ));
        if s.settings.show_application_details {
            let mut fields = vec![("Application entry", path.as_str())];
            if let Some(entry) = s
                .native_entries
                .iter()
                .find(|entry| entry.id == command.id.as_str())
            {
                fields.extend(
                    [
                        ("Executable", entry.target.as_deref()),
                        ("Launch arguments", entry.arguments.as_deref()),
                        ("Working directory", entry.working_directory.as_deref()),
                    ]
                    .into_iter()
                    .filter_map(|(label, value)| {
                        Some((label, value.filter(|value| !value.is_empty())?))
                    }),
                );
            }
            for (label, value) in fields {
                content = content
                    .child(el().h(14.0))
                    .child(text(label).font(sans(12.5, 500.0)).color(t.muted_text))
                    .child(
                        text(value.to_owned())
                            .font(mono(11.0, 450.0))
                            .color(t.text)
                            .wrap(),
                    );
            }
        }
    } else if let Some(extension) = (command.id.namespace() == "extension")
        .then(|| s.extensions.extension(command.id.local()))
        .flatten()
    {
        let id = extension.id.clone();
        let enabled = extension.enabled;
        content = content.child(el().h(22.0)).child(toggle_row(
            "settings-extension-enabled",
            "Enable extension",
            "Show its commands in the launcher.",
            enabled,
            t,
            move |s, _tx| s.set_extension_enabled(&id, !enabled),
        ));
    } else if let CommandKind::Quicklink { url } | CommandKind::FileQuicklink { path: url, .. } =
        &command.kind
    {
        content = content
            .child(el().h(22.0))
            .child(
                text("Destination")
                    .font(sans(12.5, 500.0))
                    .color(t.muted_text),
            )
            .child(
                text(url.clone())
                    .font(mono(11.0, 450.0))
                    .color(t.text)
                    .wrap(),
            );
    } else {
        content = content
            .child(el().h(22.0))
            .child(text("Type").font(sans(12.5, 500.0)).color(t.muted_text))
            .child(el().h(8.0))
            .child(
                text(presentation.category.to_owned())
                    .font(sans(15.0, 450.0))
                    .color(t.text),
            )
            .child(el().h(18.0))
            .child(
                text("No additional settings for this command.")
                    .font(sans(12.0, 450.0))
                    .color(t.muted_text)
                    .wrap(),
            );
    }
    col()
        .key("settings-extension-detail")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .child(
            row()
                .key("settings-extension-detail-header")
                .w_full()
                .h(72.0)
                .px(24.0)
                .gap(12.0)
                .items_center()
                .child(artwork)
                .child(
                    text(command.title.clone())
                        .font(sans(18.0, 600.0))
                        .color(t.text)
                        .truncate()
                        .grow(1.0),
                ),
        )
        .child(divider(t, false))
        .child(content)
}

fn settings_content(s: &Launcher, t: &Theme, width: f32, height: f32) -> El {
    let mut pane = col()
        .key(format!("settings-content-{}", s.settings.section))
        .pt(HEADING_TOP)
        .w_full()
        .h_full()
        .min_h(0.0)
        .min_w(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(30.0)
        .pb(24.0);
    match s.settings.section {
        0 => {
            let prefs = &s.home.preferences;
            pane = pane
                .child(section_title(
                    "General",
                    "Window size, global shortcut, command links and launcher status.",
                    t,
                ))
                .child(card(
                    vec![
                        segmented(
                            "Window size",
                            "Compact shows only the search bar; Expanded shows Home.",
                            [
                                (
                                    "Compact",
                                    prefs.window_mode == ansa_storage::WindowMode::Compact,
                                    |s, _tx| {
                                        s.apply_preference(PreferenceControl::Compact);
                                    },
                                ),
                                (
                                    "Expanded",
                                    prefs.window_mode == ansa_storage::WindowMode::Expanded,
                                    |s, _tx| {
                                        s.apply_preference(PreferenceControl::Expanded);
                                    },
                                ),
                            ],
                            t,
                        ),
                        shortcut_setting_row(s, ShortcutKind::Summon, t),
                        action_row(
                            "settings-setup",
                            "First-run setup",
                            "Open setup",
                            t,
                            |s, tx| s.open_setup_from_settings(false, tx),
                        ),
                        action_row(
                            "settings-deeplink",
                            "Command links (ansa:)",
                            &s.settings.deeplink.status_label(),
                            t,
                            |s, tx| s.register_deeplink_scheme(tx),
                        ),
                    ],
                    t,
                ))
                .child(card(
                    vec![segmented(
                        "Calculator number format",
                        "System uses your regional separators. English uses a decimal point.",
                        [
                            ("System", !s.calculator.english_numbers, |s, _| {
                                s.set_calculator_number_format(false)
                            }),
                            ("English", s.calculator.english_numbers, |s, _| {
                                s.set_calculator_number_format(true)
                            }),
                        ],
                        t,
                    )],
                    t,
                ))
                .child(root_search_settings(s, t))
                .child(card(
                    vec![
                        status_line("Applications", &s.settings_summary().applications, t),
                        status_line("Appearance", &s.settings_summary().appearance, t),
                        status_line("Vault", &s.settings_summary().vault, t),
                        status_line("Profile", &s.settings_summary().storage, t),
                    ],
                    t,
                ));
            if let Some(notice) = &s.settings.deeplink.notice {
                pane = pane.child(
                    text(notice.clone())
                        .font(sans(12.0, 450.0).lh(18.0))
                        .color(t.muted_text)
                        .wrap(),
                );
            }
            if let Some(error) = &s.settings.deeplink.error {
                pane = pane.child(
                    text(error.clone())
                        .font(sans(12.0, 500.0).lh(18.0))
                        .color(t.danger)
                        .wrap(),
                );
            }
            if s.demo {
                pane = pane.child(card(vec![
                    toggle_row(
                        "demo-taskbar",
                        "Open as desktop window",
                        "Show ansa as a normal taskbar window instead of a floating popup.",
                        s.demo_taskbar_window,
                        t,
                        |s, _tx| {
                            let next = !s.demo_taskbar_window;
                            s.set_demo_taskbar_window(next);
                        },
                    ),
                    toggle_row(
                        "demo-shadow",
                        "Disable shadow",
                        "Drop the transparent shadow gutter so captures match the rounded panel exactly.",
                        s.demo_shadow_disabled,
                        t,
                        |s, _tx| {
                            s.demo_shadow_disabled = !s.demo_shadow_disabled;
                        },
                    ),
                ], t));
            }
        }
        1 => {
            let clip = &s.local.clipboard_settings;
            let sources: Vec<ansa_clipboard::SourceApp> = s
                .local
                .clipboard
                .as_ref()
                .map(|service| {
                    let mut out: Vec<ansa_clipboard::SourceApp> = Vec::new();
                    for item in service.items() {
                        if let Some(source) = &item.source
                            && !out
                                .iter()
                                .any(|existing| existing.name().eq_ignore_ascii_case(source.name()))
                        {
                            out.push(source.clone());
                        }
                    }
                    out
                })
                .unwrap_or_default();
            let ocr_detail = if clip.ocr_enabled {
                format!(
                    "Extract searchable text from captured images and PDFs locally. {}",
                    ansa_clipboard::ocr_availability().summary()
                )
            } else {
                "Extract searchable text from captured images and PDFs locally.".to_owned()
            };
            let mut cards = vec![
                toggle_row(
                    "clip-enabled",
                    "Capture clipboard history",
                    "Save copied text, images, files and links in the sealed local vault.",
                    clip.enabled,
                    t,
                    |s, _tx| {
                        let next = !s.local.clipboard_settings.enabled;
                        let _ = s.set_clipboard_setting(
                            SettingKey::ClipboardEnabled,
                            SettingValue::Bool(next),
                        );
                        s.local.clipboard_settings.enabled = next;
                    },
                ),
                shortcut_setting_row(s, ShortcutKind::ClipboardHistory, t),
                shortcut_setting_row(s, ShortcutKind::ClipboardSequential, t),
                action_row(
                    "clip-default-action",
                    "Default activation",
                    clip.default_action.label(),
                    t,
                    |s, _tx| {
                        let next = s.local.clipboard_settings.default_action.next();
                        let _ = s.set_clipboard_setting(
                            SettingKey::ClipboardDefaultAction,
                            SettingValue::ClipboardActivation(next),
                        );
                        s.local.clipboard_settings.default_action = next;
                    },
                ),
                action_row(
                    "clip-retention",
                    "History retention",
                    clip.retention.label(),
                    t,
                    |s, _tx| {
                        let next = s.local.clipboard_settings.retention.next();
                        let _ = s.set_clipboard_setting(
                            SettingKey::ClipboardRetention,
                            SettingValue::ClipboardRetention(next),
                        );
                        s.local.clipboard_settings.retention = next;
                    },
                ),
                toggle_row(
                    "clip-ocr",
                    "OCR images and PDFs",
                    &ocr_detail,
                    clip.ocr_enabled,
                    t,
                    |s, _tx| {
                        let next = !s.local.clipboard_settings.ocr_enabled;
                        let _ = s.set_clipboard_setting(
                            SettingKey::ClipboardOcrEnabled,
                            SettingValue::Bool(next),
                        );
                        s.local.clipboard_settings.ocr_enabled = next;
                    },
                ),
                action_row(
                    "clip-add-excluded",
                    "Add application…",
                    "Choose any application to exclude from clipboard capture",
                    t,
                    |_s, tx| {
                        let options = rune::FileDialogOptions {
                            title: "Exclude application from clipboard".to_owned(),
                            add_to_recent: false,
                            filters: vec![(
                                "Applications".to_owned(),
                                vec![
                                    "exe".to_owned(),
                                    "app".to_owned(),
                                    "desktop".to_owned(),
                                    "lnk".to_owned(),
                                    "bat".to_owned(),
                                    "cmd".to_owned(),
                                ],
                            )],
                            ..Default::default()
                        };
                        tx.open_file(options, |s: &mut Launcher, result, _tx| match result {
                            Ok(Some(path)) => {
                                s.add_excluded_application_path(&path.to_string_lossy());
                            }
                            Ok(None) => {}
                            Err(error) => {
                                s.status = format!("Application picker failed: {error}");
                            }
                        });
                    },
                ),
            ];
            let mut app_entries: Vec<(String, String)> = clip
                .excluded_apps
                .iter()
                .map(|app| (app.id.clone(), app.name.clone()))
                .collect();
            for source in &sources {
                if !app_entries.iter().any(|(id, name)| {
                    id.eq_ignore_ascii_case(source.name())
                        || name.eq_ignore_ascii_case(source.name())
                }) {
                    app_entries.push((source.name().to_owned(), source.name().to_owned()));
                }
            }
            for (id, name) in app_entries {
                let excluded = clip
                    .excluded_apps
                    .iter()
                    .any(|app| app.id.eq_ignore_ascii_case(&id))
                    || clip
                        .excluded_apps
                        .iter()
                        .any(|app| app.id.eq_ignore_ascii_case(&name));
                let toggle_id = id.clone();
                let toggle_name = name.clone();
                cards.push(toggle_row(
                    format!("clip-source-{id}"),
                    &format!("Exclude {name}"),
                    "Ignore copies made by this application.",
                    excluded,
                    t,
                    move |s, _tx| {
                        let mut apps = s.local.clipboard_settings.excluded_apps.clone();
                        if let Some(index) = apps.iter().position(|app| {
                            app.id.eq_ignore_ascii_case(&toggle_id)
                                || app.id.eq_ignore_ascii_case(&toggle_name)
                        }) {
                            apps.remove(index);
                        } else {
                            apps.push(ansa_storage::ExcludedApplication {
                                id: toggle_id.clone(),
                                name: toggle_name.clone(),
                            });
                        }
                        let _ = s.set_clipboard_setting(
                            SettingKey::ClipboardExcludedApps,
                            SettingValue::ClipboardExcludedApps(apps.clone()),
                        );
                        s.local.clipboard_settings.excluded_apps = apps;
                    },
                ));
            }
            cards.push(row().w_full().justify_end().child(action_button_local(
                "clip-clear-settings",
                "Clear History",
                false,
                t,
                |s, _tx| {
                    s.local.clipboard_confirm =
                        Some(crate::features::ClipboardConfirm::ClearHistory);
                },
            )));
            pane = pane
                .child(section_title(
                    "Clipboard",
                    "History capture, shortcuts, retention and exclusions.",
                    t,
                ))
                .child(card(cards, t));
            if let Some(message) = s
                .hotkeys
                .history_error
                .as_ref()
                .or(s.hotkeys.sequential_error.as_ref())
            {
                pane = pane.child(
                    text(message.clone())
                        .font(sans(12.0, 500.0))
                        .color(t.danger)
                        .wrap(),
                );
            }
        }
        2 => {
            pane = pane
                .child(section_title("Appearance", "Liquid Glass materials, theme and contrast.", t))
                .child(card(vec![
                    segmented(
                        "Theme",
                        "Light or dark palette across launcher and Settings.",
                        [
                            ("Light", s.light, |s, _tx| {
                                if !s.light {
                                    s.toggle_theme();
                                }
                            }),
                            ("Dark", !s.light, |s, _tx| {
                                if s.light {
                                    s.toggle_theme();
                                }
                            }),
                        ],
                        t,
                    ),
                    toggle_row(
                        "glass-toggle",
                        "Glass backdrop",
                        "Native Liquid Glass on macOS 26, Acrylic on Windows 11, compositor blur on Wayland.",
                        s.glass,
                        t,
                        |s, _tx| s.toggle_glass(),
                    ),
                ], t))
                .child(note(
                    "Material notes",
                    "On macOS, the launcher and Settings use native Liquid Glass when available, with frosted popups and floating controls. On Windows 11 the launcher requests Acrylic; on Linux Wayland it uses compositor blur where available.",
                    t,
                ));
        }
        3..=4 => {
            let (title, subtitle) = match s.settings.section {
                3 => (
                    "Home",
                    "Favorites, suggestions, commands and active runs on the home surface.",
                ),
                _ => (
                    "Behavior",
                    if cfg!(windows) {
                        "Usage learning, Windows key tap and reset policy."
                    } else {
                        "Usage learning and reset policy."
                    },
                ),
            };
            let mut rows = Vec::new();
            for control in section_controls(s) {
                let (label, value) = control.text(&s.home.preferences);
                if control == PreferenceControl::Compact || control == PreferenceControl::Expanded {
                    continue;
                }
                if matches!(
                    control,
                    PreferenceControl::ClearUsage | PreferenceControl::RemoveMissing
                ) {
                    rows.push(action_row("pref-action", label, value, t, move |s, _tx| {
                        s.apply_preference(control);
                    }));
                    continue;
                }
                let on = preference_on(control, &s.home.preferences);
                rows.push(toggle_row(
                    format!("pref-toggle-{control:?}"),
                    label,
                    "",
                    on,
                    t,
                    move |s, _tx| {
                        s.apply_preference(control);
                    },
                ));
                let _ = value;
            }
            pane = pane
                .child(section_title(title, subtitle, t))
                .child(card(rows, t));
        }
        5 => {
            pane = pane
                .child(section_title(
                    "Integration",
                    "Global shortcuts and local system adapters.",
                    t,
                ))
                .child(card(
                    vec![
                        status_line(
                            "Launcher shortcut",
                            &shortcut_status_label(s, ShortcutKind::Summon),
                            t,
                        ),
                        status_line(
                            "Clipboard history",
                            &shortcut_status_label(s, ShortcutKind::ClipboardHistory),
                            t,
                        ),
                        status_line(
                            "Sequential paste",
                            &shortcut_status_label(s, ShortcutKind::ClipboardSequential),
                            t,
                        ),
                        status_line("Backend", &format!("{:?}", HostBackend::current()), t),
                        status_line("Vault", &s.settings_summary().vault, t),
                    ],
                    t,
                ));
            if let Some(notice) = s.hotkeys.notice() {
                pane = pane.child(
                    text(notice.to_owned())
                        .font(sans(12.0, 500.0))
                        .color(t.danger)
                        .wrap(),
                );
            }
            if let Some(warning) = &s.local.warning {
                pane = pane.child(
                    text(warning.clone())
                        .font(sans(12.0, 450.0))
                        .color(t.danger)
                        .wrap(),
                );
            }
        }
        6 => {
            pane = pane.child(crate::views::ai_settings::ai_settings_view(s, t));
        }
        7 => {
            pane = pane.child(crate::views::ai_settings::quick_actions_settings_view(s, t));
        }
        10 => {
            let mut rows = vec![];
            for ext in s.extensions.extensions() {
                let id = ext.id.clone();
                let enabled = ext.enabled;
                let permissions = ext
                    .permissions
                    .iter()
                    .map(|p| p.label())
                    .collect::<Vec<_>>()
                    .join(", ");
                rows.push(toggle_row(
                    format!("permissions-{id}"),
                    &ext.name,
                    if permissions.is_empty() {
                        "No permissions requested"
                    } else {
                        &permissions
                    },
                    enabled,
                    t,
                    move |s, _| s.set_extension_enabled(&id, !enabled),
                ));
            }
            if rows.is_empty() {
                rows.push(
                    text("No extensions installed")
                        .font(sans(13.0, 450.0))
                        .color(t.muted_text),
                );
            }
            pane = pane
                .child(section_title(
                    "Permissions",
                    "Review requested permissions and enable or disable each extension.",
                    t,
                ))
                .child(card(rows, t));
        }
        11 | 12 => {
            use crate::features::FeatureKind;
            let (name, detail, kind) = if s.settings.section == 11 {
                (
                    "Snippets",
                    "Create and edit reusable text and expansion keywords.",
                    FeatureKind::Snippets,
                )
            } else {
                (
                    "Scripts",
                    "Manage local scripts that run with your account’s privileges.",
                    FeatureKind::Scripts,
                )
            };
            pane = pane.child(section_title(name, detail, t)).child(card(
                vec![action_row(
                    "manage-feature",
                    &format!("Manage {}", name.to_lowercase()),
                    "Open in launcher",
                    t,
                    move |s, tx| {
                        s.enter_feature_state(kind, "");
                        tx.close_window();
                    },
                )],
                t,
            ));
        }
        super::files::SECTION => {
            pane = pane.child(super::files::settings_content(s, t));
        }
        crate::settings::DICTATION_SECTION_INDEX => {
            pane = pane.child(super::dictation::settings_content(s, t));
        }
        crate::settings::MODELS_SECTION_INDEX => {
            pane = pane.child(super::dictation::models_settings_content(s, t));
        }
        _ => {
            pane = pane
                .child(section_title(
                    "Maintenance",
                    "Rebuild catalogs and clear learned state.",
                    t,
                ))
                .child(card(
                    vec![
                        action_row(
                            "maintenance-clear",
                            "Clear learned rankings",
                            "Clear",
                            t,
                            |s, _tx| {
                                s.apply_preference(PreferenceControl::ClearUsage);
                            },
                        ),
                        action_row(
                            "maintenance-missing",
                            "Remove unavailable favorites",
                            "Remove",
                            t,
                            |s, _tx| {
                                s.apply_preference(PreferenceControl::RemoveMissing);
                            },
                        ),
                        action_row(
                            "maintenance-refresh",
                            "Refresh application catalog",
                            "Rescan",
                            t,
                            |s, _tx| {
                                s.refresh_catalog_sync();
                            },
                        ),
                        action_row(
                            "maintenance-setup",
                            "Reset setup",
                            "Open setup",
                            t,
                            |s, tx| s.open_setup_from_settings(true, tx),
                        ),
                    ],
                    t,
                ));
        }
    }
    let _ = (width, height);
    pane
}

fn preference_on(control: PreferenceControl, prefs: &LauncherPreferences) -> bool {
    match control {
        PreferenceControl::Compact => prefs.window_mode == ansa_storage::WindowMode::Compact,
        PreferenceControl::Expanded => prefs.window_mode == ansa_storage::WindowMode::Expanded,
        PreferenceControl::Strip => prefs.compact_favorites,
        PreferenceControl::Navigation => prefs.expand_on_navigation,
        PreferenceControl::Favorites => prefs.show_favorites,
        PreferenceControl::Suggestions => prefs.show_suggestions,
        PreferenceControl::Commands => prefs.show_commands,
        PreferenceControl::Runs => prefs.show_active_runs,
        PreferenceControl::Usage => prefs.learn_usage,
        PreferenceControl::WindowsKey => prefs.bare_win,
        _ => false,
    }
}

fn status_line(label: &'static str, value: &str, t: &Theme) -> El {
    row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(
            text(label)
                .font(sans(12.5, 500.0).lh(18.0))
                .color(t.muted_text)
                .w(150.0),
        )
        .child(
            text(value.to_owned())
                .font(mono(11.0, 450.0).lh(18.0))
                .color(t.text)
                .align(Align::End)
                .truncate()
                .grow(1.0),
        )
}

pub(super) fn action_button_local<F>(
    key: impl rune::IntoMemoKey,
    label: &str,
    primary: bool,
    t: &Theme,
    f: F,
) -> El
where
    F: Fn(&mut Launcher, &mut Tx) + 'static,
{
    let button = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .hit()
        .h(30.0)
        .px(12.0)
        .center()
        .radius(9.0)
        .fill(if primary { t.accent_fill() } else { t.tile })
        .hover(if primary { t.accent_strong } else { t.hover })
        .cursor(Cursor::Pointer);
    t.raised(button, primary)
        .on_press(move |s: &mut Launcher, tx: &mut Tx| f(s, tx))
        .child(
            text(label.to_owned())
                .font(sans(12.0, 600.0))
                .color(if primary { t.on_accent } else { t.text }),
        )
}

const HOTKEY_POPOVER_WIDTH: f32 = 320.0;
const HOTKEY_POPOVER_TOP_HEIGHT: f32 = 128.0;
const HOTKEY_POPOVER_FOOTER_HEIGHT: f32 = 40.0;
const HOTKEY_POPOVER_GAP: f32 = 8.0;
const HOTKEY_POPOVER_KEY: &str = "settings-hotkey-popover";

fn shortcut_slug(kind: ShortcutKind) -> &'static str {
    match kind {
        ShortcutKind::Summon => "launcher",
        ShortcutKind::ClipboardHistory => "clipboard-history",
        ShortcutKind::ClipboardSequential => "clipboard-sequential",
        ShortcutKind::DictationHold => "dictation-hold",
        ShortcutKind::DictationToggle => "dictation-toggle",
        ShortcutKind::DictationCancel => "dictation-cancel",
    }
}

fn shortcut_setting_title(kind: ShortcutKind) -> &'static str {
    match kind {
        ShortcutKind::Summon => "Launcher shortcut",
        ShortcutKind::ClipboardHistory => "Clipboard history shortcut",
        ShortcutKind::ClipboardSequential => "Sequential paste shortcut",
        ShortcutKind::DictationHold => "Hold-to-talk shortcut",
        ShortcutKind::DictationToggle => "Toggle dictation shortcut",
        ShortcutKind::DictationCancel => "Cancel recording shortcut",
    }
}

fn shortcut_controls_key(kind: ShortcutKind) -> String {
    format!("settings-shortcut-controls-{}", shortcut_slug(kind))
}

fn hotkey_tokens(label: &str) -> Vec<String> {
    label
        .split('+')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect()
}

fn hotkey_modifier_family(token: &str) -> Option<&'static str> {
    match token {
        "Ctrl" | "Control" => Some("ctrl"),
        "Alt" | "Option" => Some("alt"),
        "Shift" => Some("shift"),
        "Super" | "Win" | "Command" => Some("super"),
        _ => None,
    }
}

/// Splits a native modifier token into its base label and optional physical side.
/// Windows/macOS spell sides as `L Ctrl` / `R Command`; Linux uses `LCtrl` / `RAlt`.
fn modifier_side_and_base(token: &str) -> (&str, Option<&'static str>) {
    for side in ["L", "R"] {
        if let Some(base) = token.strip_prefix(side).map(str::trim_start)
            && hotkey_modifier_family(base).is_some()
        {
            return (base, Some(side));
        }
    }
    (token, None)
}

fn keycap_side_badge(side: &'static str, width: f32, height: f32, font_size: f32, t: &Theme) -> El {
    let badge_blur = BackdropBlur::new(2.5);
    let badge_blur = if t.dark {
        badge_blur.contrast(0.90)
    } else {
        badge_blur.brightness(0.94)
    };
    let tint = t.text.alpha(if t.dark { 0.06 } else { 0.05 });
    let glyph = t.text;
    el().pin(Some(-2.0), None, None, Some(-2.0))
        .size(width, height)
        .radius((height * 0.30).clamp(2.5, 3.5))
        .backdrop_blur(badge_blur)
        .fill(tint)
        .shape_with(move |[w, h], _scale| {
            let glyph_h = (h * 0.50).clamp(4.0, 6.5);
            let stroke = (font_size * 0.15).clamp(1.0, 1.25);
            let radius = stroke * 0.5;
            let cx = w * 0.5;
            let cy = h * 0.5;
            let top = cy - glyph_h * 0.5 + radius;
            let bottom = cy + glyph_h * 0.5 - radius;
            let ink_w = glyph_h * if side == "L" { 0.58 } else { 0.72 };
            let x0 = cx - ink_w * 0.5 + radius;
            let x1 = cx + ink_w * 0.5 - radius;
            let mut shape = rune::Shape::new();
            if side == "L" {
                shape = shape.stroke(vec![[x0, top], [x0, bottom], [x1, bottom]], stroke, glyph);
            } else {
                let mid = top + (bottom - top) * 0.46;
                shape = shape
                    .stroke(vec![[x0, top], [x0, bottom]], stroke, glyph)
                    .stroke(
                        vec![[x0, top], [x1, top], [x1, mid], [x0, mid]],
                        stroke,
                        glyph,
                    )
                    .stroke(
                        vec![[x0 + (x1 - x0) * 0.42, mid], [x1, bottom]],
                        stroke,
                        glyph,
                    );
            }
            shape
        })
}

fn field_keycap(label: &str, side: Option<&'static str>, error: bool, t: &Theme) -> El {
    let mut cap = row()
        .fill(if error {
            t.danger.alpha(0.16)
        } else {
            t.surface_raised
        })
        .h(26.0)
        .min_w(38.0)
        .px(8.0)
        .center()
        .radius(KEYCAP_RADIUS)
        .child(text(label.to_owned()).font(mono(10.5, 600.0)).color(t.text));
    if let Some(side) = side {
        cap = cap.child(keycap_side_badge(side, 11.5, 10.0, 7.0, t));
    }
    cap
}

fn popover_keycap(label: &str, side: Option<&'static str>, t: &Theme) -> El {
    let mut cap = row()
        .fill(t.surface_raised)
        .h(32.0)
        .min_w(42.0)
        .px(12.0)
        .center()
        .radius(KEYCAP_RADIUS)
        .child(text(label.to_owned()).font(mono(12.0, 600.0)).color(t.text));
    if let Some(side) = side {
        cap = cap.child(keycap_side_badge(side, 15.0, 12.0, 8.0, t));
    }
    cap
}

fn popover_modifier_keycap(
    cap: El,
    token: &str,
    family: &'static str,
    target: ShortcutKind,
    t: &Theme,
) -> El {
    cap.role("button")
        .label(format!("Cycle {token} side"))
        .description("Cycle this modifier between any side, left, and right.")
        .focusable(true)
        .hit()
        .hover(t.hover)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut Launcher, _tx: &mut Tx| {
            s.cycle_hotkey_side(target, family);
        })
}

/// Row-anchored shortcut recorder field used in General and Clipboard settings.
pub(super) fn shortcut_setting_row(s: &Launcher, kind: ShortcutKind, t: &Theme) -> El {
    let active = s
        .settings
        .hotkey
        .as_ref()
        .filter(|editor| editor.target == kind);
    let message = active.and_then(|editor| editor.message.clone());
    let has_error = message.is_some();
    let raw_label = s.hotkeys.label(kind);
    let status_label = shortcut_status_label(s, kind);
    let tokens = hotkey_tokens(&raw_label);
    let title = shortcut_setting_title(kind);
    let slug = shortcut_slug(kind);
    let field_key = format!("settings-shortcut-field-{slug}");
    let focus_key = field_key.clone();
    let reset_key = format!("settings-shortcut-reset-{slug}");
    let field_fill = if has_error {
        t.danger.alpha(0.10)
    } else if active.is_some() {
        t.hover
    } else {
        CLEAR
    };
    let description = match &message {
        Some(message) => message.clone(),
        None if active.is_some() => {
            format!("Recording a new {title}. Press a shortcut; Escape or Enter closes.")
        }
        None => format!("{status_label}. Click to record a new shortcut."),
    };
    let help_text = match &message {
        Some(message) => message.clone(),
        None if active.is_some() => "Recording — click to close".to_owned(),
        None => format!("{status_label} — click to change"),
    };
    let mut field_content = row().gap(4.0).items_center().justify_end();
    for (index, token) in tokens.iter().enumerate() {
        let (label, side) = modifier_side_and_base(token);
        field_content = field_content.child(
            field_keycap(label, side, has_error, t)
                .key(format!("settings-shortcut-keycap-{slug}-{index}")),
        );
    }
    let mut field = row()
        .key(field_key)
        .role("button")
        .label(title.to_owned())
        .description(description)
        .has_popup(HasPopup::Dialog)
        .expanded(active.is_some())
        .focusable(true)
        .hit()
        .h(32.0)
        .px(4.0)
        .items_center()
        .justify_center()
        .radius(CONTROL_RADIUS)
        .fill(field_fill)
        .hover(t.hover)
        .cursor(Cursor::Pointer)
        .help(help_text)
        .on_press(move |s: &mut Launcher, tx: &mut Tx| {
            let recording = s
                .settings
                .hotkey
                .as_ref()
                .is_some_and(|editor| editor.target == kind && editor.recording);
            if recording {
                s.close_hotkey_editor();
                return;
            }
            // Starts a new session, or retries the same field when the recorder failed.
            s.open_hotkey_editor(kind);
            tx.focus(focus_key.clone(), false);
        })
        .child(field_content);
    if has_error {
        field = field.invalid(true);
    }
    if active.is_some() {
        field = field.controls(HOTKEY_POPOVER_KEY);
    }
    let reset_label = format!("Reset {title} to default");
    let reset = row()
        .key(reset_key)
        .role("button")
        .label(reset_label.clone())
        .help(reset_label)
        .focusable(true)
        .hit()
        .size(32.0, 32.0)
        .center()
        .radius(CONTROL_RADIUS)
        .fill(t.field)
        .hover(t.hover)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut Launcher, _tx: &mut Tx| s.reset_hotkey(kind))
        .child(icon(Icon::Refresh.rune(), 15.0).color(t.text));
    let controls = row()
        .key(shortcut_controls_key(kind))
        .gap(8.0)
        .items_center()
        .on_any_press(move |s: &mut Launcher, _button, p, tx| {
            let Some(editor) = s.settings.hotkey.as_ref() else {
                return;
            };
            if editor.target != kind {
                return;
            }
            if p.x >= 0.0 && p.y >= 0.0 && p.x <= p.w && p.y <= p.h {
                return;
            }
            tx.element_at_in(
                HOTKEY_POPOVER_KEY,
                p.window_x,
                p.window_y,
                move |s: &mut Launcher, hit, tx| {
                    if hit.is_none()
                        && s.settings
                            .hotkey
                            .as_ref()
                            .is_some_and(|editor| editor.target == kind)
                    {
                        s.close_hotkey_editor();
                    } else {
                        tx.live_only();
                    }
                },
            );
        })
        .child(field)
        .child(reset);
    row()
        .key(format!("settings-shortcut-row-{slug}"))
        .w_full()
        .gap(10.0)
        .items_center()
        .child(
            col().grow(1.0).min_w(0.0).child(
                text(title.to_owned())
                    .font(sans(13.0, 500.0).lh(18.0))
                    .color(t.text)
                    .truncate(),
            ),
        )
        .child(controls)
}

fn hotkey_popover(s: &Launcher, editor: &HotkeyEditor, t: &Theme) -> El {
    let kind = editor.target;
    let preview_mask = editor.modifier_preview & 0x0f;
    let show_preview = editor.recording && preview_mask != 0;
    let current_label = s.hotkeys.label(kind);
    let tokens = hotkey_tokens(&current_label);
    let mut keycaps = row()
        .flex_wrap()
        .justify_center()
        .items_center()
        .gap(6.0)
        .max_w(HOTKEY_POPOVER_WIDTH - 32.0);
    if show_preview {
        for (bit, family) in [(1u8, "Ctrl"), (2, "Alt"), (4, "Shift"), (8, "Super")] {
            if preview_mask & bit != 0 {
                keycaps = keycaps.child(popover_keycap(
                    &platform_ui::hotkey_token_label(family),
                    None,
                    t,
                ));
            }
        }
        keycaps = keycaps.child(popover_keycap("…", None, t).opacity(0.55));
    } else {
        for (index, token) in tokens.iter().enumerate() {
            let (label, side) = modifier_side_and_base(token);
            let cap = popover_keycap(label, side, t).key(format!("hotkey-popover-keycap-{index}"));
            let cap = match hotkey_modifier_family(label) {
                Some(family) => popover_modifier_keycap(cap, token, family, kind, t),
                None => cap,
            };
            keycaps = keycaps.child(cap);
        }
    }
    let feedback = if let Some(message) = &editor.message {
        col()
            .key("hotkey-popover-error")
            .role("alert")
            .w_full()
            .items_center()
            .child(
                text(message.clone())
                    .font(sans(11.5, 500.0).lh(16.0))
                    .color(t.danger)
                    .align(Align::Center)
                    .wrap(),
            )
    } else {
        row()
            .items_center()
            .justify_center()
            .gap(5.0)
            .child(
                text("Click keys to edit further")
                    .font(sans(11.5, 450.0))
                    .color(t.muted_text),
            )
            .child(
                icon(Icon::Info.rune(), 14.0)
                    .color(t.faint)
                    .help("L: left side only. R: right side only. No badge: both sides."),
            )
    };
    let top = col()
        .key("hotkey-popover-top")
        .w_full()
        .h(HOTKEY_POPOVER_TOP_HEIGHT)
        .center()
        .gap(10.0)
        .px(16.0)
        .corners([CARD_RADIUS, CARD_RADIUS, 0.0, 0.0])
        .fill(if editor.recording { t.field } else { CLEAR })
        .child(keycaps)
        .child(feedback);
    let footer = row()
        .key("hotkey-popover-footer")
        .w_full()
        .h(HOTKEY_POPOVER_FOOTER_HEIGHT - 1.5)
        .px(12.0)
        .gap(6.0)
        .items_center()
        .child(text("ansa").font(sans(12.0, 600.0)).color(t.text))
        .child(el().grow(1.0))
        .child(
            row()
                .key("hotkey-popover-close")
                .role("button")
                .label("Close shortcut editor")
                .description("Close the shortcut editor. Escape or Enter also closes it.")
                .focusable(true)
                .hit()
                .h(28.0)
                .px(8.0)
                .gap(5.0)
                .items_center()
                .radius(CHIP_RADIUS)
                .fill(CLEAR)
                .hover(t.hover)
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut Launcher, _tx: &mut Tx| s.close_hotkey_editor())
                .child(text("Close").font(sans(11.0, 450.0)).color(t.muted_text))
                .child(keycap("Esc", t))
                .child(text("or").font(sans(11.0, 450.0)).color(t.muted_text))
                .child(keycap(platform_ui::enter_key(), t)),
        );
    t.popup(col(), 18.0)
        .key(HOTKEY_POPOVER_KEY)
        .role("dialog")
        .label(format!("Edit {}", shortcut_setting_title(kind)))
        .description(
            "Press a shortcut to record it. Click modifier keycaps to change sides. Escape or Enter closes.",
        )
        .anchored(
            shortcut_controls_key(kind),
            Side::Top,
            Align::End,
            HOTKEY_POPOVER_GAP,
        )
        .w(HOTKEY_POPOVER_WIDTH)
        .radius(CARD_RADIUS)
        .continuous_corners()
        .on_press(|_: &mut Launcher, _: &mut Tx| {})
        .child(top)
        .child(divider(t,false))
        .child(footer)
}
