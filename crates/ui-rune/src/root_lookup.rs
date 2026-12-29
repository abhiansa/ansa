//! Explicit root-search lookups. Providers receive only the parsed identifier
//! or place, never the raw launcher query.
mod providers;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ansa_alpha::deeplink::SearchProvider;
use rune::{SecretInput, SecretString, Tx};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::Launcher;

#[derive(Clone, Copy)]
pub(crate) enum Feature {
    Color,
    Flight,
    Weather,
    Stocks,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Provider {
    Aviationstack,
    Finnhub,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Self::Aviationstack => "Aviationstack",
            Self::Finnhub => "Finnhub",
        }
    }

    fn alias(self) -> &'static str {
        match self {
            Self::Aviationstack => "root-search-aviationstack",
            Self::Finnhub => "root-search-finnhub",
        }
    }

    fn env(self) -> &'static str {
        match self {
            Self::Aviationstack => "ANSA_AVIATIONSTACK_API_KEY",
            Self::Finnhub => "ANSA_FINNHUB_API_KEY",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Aviationstack => 0,
            Self::Finnhub => 1,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub color: bool,
    pub flight: bool,
    pub weather: bool,
    pub stocks: bool,
    pub stock_provider: StockProvider,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StockProvider {
    #[default]
    Yahoo,
    Finnhub,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            color: true,
            flight: true,
            weather: true,
            stocks: true,
            stock_provider: StockProvider::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Query {
    Weather {
        place: String,
        fahrenheit: bool,
        tomorrow: bool,
    },
    Flight(String),
    Stock(String),
}

impl Query {
    fn parse(input: &str, preferences: &Preferences) -> Option<Self> {
        let input = input.trim();
        if input.len() > 160 {
            return None;
        }
        let lower = input.to_ascii_lowercase();
        if preferences.weather
            && let Some(prefix) = ["weather in ", "forecast for ", "weather ", "forecast "]
                .into_iter()
                .find(|prefix| lower.starts_with(prefix))
        {
            let raw = &input[prefix.len()..];
            let (raw, fahrenheit) = [" in fahrenheit", " in °f", " in f"]
                .into_iter()
                .find(|suffix| lower.ends_with(suffix))
                .map_or((raw, false), |suffix| {
                    (&raw[..raw.len() - suffix.len()], true)
                });
            let tomorrow = raw.to_ascii_lowercase().ends_with(" tomorrow");
            let place = if tomorrow {
                &raw[..raw.len() - " tomorrow".len()]
            } else {
                raw
            }
            .trim();
            if place.chars().count() >= 3 && place.chars().any(char::is_alphanumeric) {
                return Some(Self::Weather {
                    place: place.into(),
                    fahrenheit,
                    tomorrow,
                });
            }
        }
        if preferences.stocks
            && let Some(symbol) = lower
                .strip_prefix('$')
                .or_else(|| lower.strip_prefix("stock "))
            && (1..=24).contains(&symbol.len())
            && symbol.bytes().any(|b| b.is_ascii_alphabetic())
            && (symbol.as_bytes()[0].is_ascii_alphabetic()
                || symbol.split_once('.').is_some_and(|(ticker, exchange)| {
                    ticker.bytes().all(|b| b.is_ascii_digit())
                        && exchange.bytes().all(|b| b.is_ascii_alphabetic())
                }))
            && symbol
                .split(['.', '-'])
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            return Some(Self::Stock(symbol.to_ascii_uppercase()));
        }
        if preferences.flight {
            let candidate = lower.strip_prefix("flight ").unwrap_or(&lower);
            let (airline, number) = candidate.split_at_checked(2)?;
            let number = number.trim_start();
            if (1..=4).contains(&number.len())
                && airline.bytes().all(|b| b.is_ascii_alphanumeric())
                && airline.bytes().any(|b| b.is_ascii_alphabetic())
                && number.bytes().all(|b| b.is_ascii_digit())
                && (lower.starts_with("flight ")
                    || !matches!(airline.as_bytes(), [b'0'..=b'9', b'h' | b'm' | b's']))
            {
                return Some(Self::Flight(format!(
                    "{}{number}",
                    airline.to_ascii_uppercase()
                )));
            }
        }
        None
    }

    pub fn title(&self) -> &str {
        match self {
            Self::Weather { place, .. } => place,
            Self::Flight(number) | Self::Stock(number) => number,
        }
    }

    pub fn category(&self) -> &'static str {
        match self {
            Self::Weather { .. } => "Weather",
            Self::Flight(_) => "Flight tracker",
            Self::Stock(_) => "Stock quote",
        }
    }

    fn details(&self) -> Url {
        let (base, parameter) = match self {
            Self::Weather { .. } => ("https://www.google.com/search", Some("q")),
            Self::Flight(_) => ("https://www.flightaware.com/live/flight/", None),
            Self::Stock(_) => ("https://finance.yahoo.com/quote/", None),
        };
        let mut url = Url::parse(base).expect("fixed lookup URL");
        if let Some(parameter) = parameter {
            url.query_pairs_mut()
                .append_pair(parameter, &format!("weather {}", self.title()));
        } else {
            let identifier = match self {
                Self::Stock(symbol) => yahoo_symbol(symbol),
                _ => self.title(),
            };
            url.path_segments_mut()
                .expect("hierarchical lookup URL")
                .pop_if_empty()
                .push(identifier);
        }
        url
    }

    fn ttl(&self) -> Duration {
        Duration::from_secs(match self {
            Self::Weather { .. } => 600,
            Self::Stock(_) => 60,
            Self::Flight(_) => 120,
        })
    }

    fn credential_provider(&self, stock_provider: StockProvider) -> Option<Provider> {
        match self {
            Self::Flight(_) => Some(Provider::Aviationstack),
            Self::Stock(_) if stock_provider == StockProvider::Finnhub => Some(Provider::Finnhub),
            Self::Stock(_) | Self::Weather { .. } => None,
        }
    }
}

fn yahoo_symbol(symbol: &str) -> &str {
    match symbol {
        "BRK.A" => "BRK-A",
        "BRK.B" => "BRK-B",
        "BF.A" => "BF-A",
        "BF.B" => "BF-B",
        _ => symbol,
    }
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    pub title: String,
    pub headline: String,
    pub subtitle: String,
    pub facts: Vec<(String, String)>,
    pub source: &'static str,
}

type Outcome = Result<Snapshot, &'static str>;

pub(crate) struct RootLookup {
    pub preferences: Preferences,
    pub query: Option<Query>,
    pub result: Option<Outcome>,
    due: Option<Instant>,
    active: Option<Query>,
    cache: VecDeque<(Query, Instant, Outcome)>,
    keys: [SecretInput; 2],
    pub key_notice: String,
    credential_revision: u64,
}

impl Default for RootLookup {
    fn default() -> Self {
        Self {
            preferences: Preferences::default(),
            query: None,
            result: None,
            due: None,
            active: None,
            cache: VecDeque::new(),
            keys: std::array::from_fn(|_| SecretInput::empty()),
            key_notice: String::new(),
            credential_revision: 0,
        }
    }
}

impl RootLookup {
    pub(crate) fn deeplink_provider(&self, filter: SearchProvider) -> &'static str {
        match filter {
            SearchProvider::Weather => "Open-Meteo",
            SearchProvider::Flight => Provider::Aviationstack.label(),
            SearchProvider::Stock => match self.preferences.stock_provider {
                StockProvider::Yahoo => "Yahoo Finance",
                StockProvider::Finnhub => Provider::Finnhub.label(),
            },
        }
    }

    pub(crate) fn deeplink_query(&self, provider: SearchProvider, value: &str) -> Option<String> {
        let input = format!("{}{value}", provider.prefix());
        Query::parse(&input, &self.preferences)?;
        Some(input)
    }

    fn invalidate(&mut self, affected: impl Fn(&Query) -> bool) {
        self.cache.retain(|(query, _, _)| !affected(query));
        if self.query.as_ref().is_some_and(affected) {
            self.result = None;
            self.due = Some(Instant::now());
        }
    }

    pub fn key_edit(&self, provider: Provider) -> &SecretInput {
        &self.keys[provider.index()]
    }

    pub fn key_edit_mut(&mut self, provider: Provider) -> &mut SecretInput {
        &mut self.keys[provider.index()]
    }

    pub fn wake_delay(&self) -> Option<Duration> {
        self.due.filter(|_| self.active.is_none()).map(|due| {
            due.saturating_duration_since(Instant::now())
                .max(Duration::from_millis(30))
        })
    }

    pub fn matching(&self, input: &str, fixture: bool) -> Option<&Query> {
        let query = self.query.as_ref()?;
        (!fixture && Query::parse(input, &self.preferences).as_ref() == Some(query))
            .then_some(query)
    }

    pub fn update(&mut self, input: &str, fixture: bool) {
        let query = if fixture {
            None
        } else {
            Query::parse(input, &self.preferences)
        };
        if self.query == query {
            return;
        }
        self.result = query.as_ref().and_then(|query| {
            self.cache
                .iter()
                .find(|(key, expires, _)| key == query && Instant::now() < *expires)
                .map(|(_, _, result)| result.clone())
        });
        self.due = (query.is_some() && self.result.is_none())
            .then(|| Instant::now() + Duration::from_millis(400));
        self.query = query;
    }
}

impl Launcher {
    pub(crate) fn current_root_lookup(&self) -> Option<&Query> {
        if self.local.mode.is_some()
            || self.emoji.is_some()
            || self.local.form.is_some()
            || self.detail.is_some()
            || self.setup.is_some()
            || self.ai.quick.launcher_mode.shows_frame()
        {
            return None;
        }
        self.root_lookup
            .matching(&self.query.text, self.demo || self.fixture_run())
    }

    pub(crate) fn clear_root_lookup_key_inputs(&mut self) {
        for key in &mut self.root_lookup.keys {
            key.clear_and_hide();
        }
        self.root_lookup.key_notice.clear();
    }

    pub(crate) fn load_root_lookup_preferences(&mut self) {
        if let Some(driver) = &self.driver {
            self.root_lookup.preferences =
                crate::calculator::read_record(driver, "root-search").unwrap_or_default();
        }
    }

    pub(crate) fn save_root_lookup_key(&mut self, provider: Provider, remove: bool) {
        let edit = self.root_lookup.key_edit(provider);
        let Some(vault) = self.driver.as_ref().and_then(|driver| driver.vault()) else {
            self.root_lookup.key_notice = "The Ansa vault is unavailable.".into();
            return;
        };
        let result = if remove {
            vault.delete_secret(provider.alias()).map(|_| ())
        } else {
            let result = edit.expose_secret(|input| {
                let input = input.trim();
                (!input.is_empty()
                    && input.len() <= 512
                    && input.bytes().all(|ch| ch.is_ascii_graphic()))
                .then(|| {
                    vault
                        .put_secret(provider.alias(), input.as_bytes())
                        .map(|_| ())
                })
            });
            let Some(result) = result else {
                self.root_lookup.key_notice = "Enter a valid API key.".into();
                return;
            };
            result
        };
        if result.is_err() {
            self.root_lookup.key_notice = format!(
                "Couldn't update the {} key in the Ansa vault.",
                provider.label()
            );
            return;
        }
        let state = &mut self.root_lookup;
        state.key_edit_mut(provider).clear_and_hide();
        state.key_notice = format!(
            "{} key {}.",
            provider.label(),
            if remove { "removed" } else { "saved" }
        );
        state.credential_revision = state.credential_revision.wrapping_add(1);
        if self.deeplink_search_active {
            state.update("", false);
        }
        let stock_provider = state.preferences.stock_provider;
        state.invalidate(|query| query.credential_provider(stock_provider) == Some(provider));
    }

    pub(crate) fn set_stock_provider(&mut self, provider: StockProvider) {
        let state = &mut self.root_lookup;
        if state.preferences.stock_provider == provider {
            return;
        }
        state.preferences.stock_provider = provider;
        if self.deeplink_search_active {
            state.update("", false);
        }
        state.invalidate(|query| matches!(query, Query::Stock(_)));
        state.key_notice.clear();
        if let Some(driver) = &self.driver
            && let Err(error) =
                crate::calculator::write_record(driver, "root-search", &state.preferences)
        {
            state.key_notice = format!("Couldn't save the stock provider: {error}");
        }
    }

    pub(crate) fn toggle_root_lookup(&mut self, feature: Feature, tx: &mut Tx) {
        let prefs = &mut self.root_lookup.preferences;
        let enabled = match feature {
            Feature::Color => &mut prefs.color,
            Feature::Flight => &mut prefs.flight,
            Feature::Weather => &mut prefs.weather,
            Feature::Stocks => &mut prefs.stocks,
        };
        *enabled = !*enabled;
        if let Some(driver) = &self.driver
            && let Err(error) = crate::calculator::write_record(driver, "root-search", prefs)
        {
            self.status = format!("Couldn't save Root Search preferences: {error}");
        }
        if self.deeplink_search_active {
            self.root_lookup.update("", false);
        } else {
            let fixture = self.demo || self.fixture_run();
            self.root_lookup.update(&self.query.text, fixture);
            self.refresh_calculator();
        }
        self.sync_window_height(tx);
    }

    pub(crate) fn poll_root_lookup(&mut self) {
        if !self.visible
            || self.settings_open
            || self.deeplink_confirm.is_some()
            || self.active_feature_kind().is_some()
            || self.ai.quick.launcher_mode.shows_frame()
            || self.setup.is_some()
            || self.root_lookup.active.is_some()
            || self.root_lookup.due.is_none_or(|due| Instant::now() < due)
        {
            return;
        }
        let Some(query) = self.current_root_lookup().cloned() else {
            return;
        };
        self.root_lookup.active = Some(query.clone());
        self.root_lookup.due = None;
        let revision = self.root_lookup.credential_revision;
        let stock_provider = self.root_lookup.preferences.stock_provider;
        let credential_provider = query.credential_provider(stock_provider);
        let key = credential_provider.and_then(|provider| {
            self.driver
                .as_ref()
                .and_then(|driver| driver.vault())
                .and_then(|vault| vault.get_secret_zeroizing(provider.alias()).ok())
                .and_then(|secret| std::str::from_utf8(&secret).ok().map(SecretString::new))
                .or_else(|| std::env::var(provider.env()).ok().map(SecretString::new))
        });
        let handle = self.handle.clone();
        std::thread::spawn(move || {
            let result = match key {
                Some(key) => {
                    key.expose_secret(|key| providers::fetch(&query, stock_provider, Some(key)))
                }
                None => providers::fetch(&query, stock_provider, None),
            };
            handle.update(move |s, tx| {
                let state = &mut s.root_lookup;
                state.active = None;
                if (matches!(query, Query::Stock(_))
                    && state.preferences.stock_provider != stock_provider)
                    || (state.credential_revision != revision && credential_provider.is_some())
                {
                    if state.query.as_ref() == Some(&query) {
                        state.due = Some(Instant::now());
                    }
                    return;
                }
                let ttl = if result.is_ok() {
                    query.ttl()
                } else {
                    Duration::from_secs(30)
                };
                state
                    .cache
                    .retain(|(key, expires, _)| key != &query && Instant::now() < *expires);
                state
                    .cache
                    .push_front((query.clone(), Instant::now() + ttl, result.clone()));
                state.cache.truncate(32);
                if state.query.as_ref() == Some(&query) {
                    state.due = None;
                    state.result = Some(result);
                    if s.visible && !s.settings_open {
                        s.sync_window_height(tx);
                    }
                }
            });
        });
    }

    pub(crate) fn open_root_lookup_details(&mut self) {
        if let Some(query) = self.current_root_lookup()
            && ansa_platform_api::open_url(query.details().as_str()).is_err()
        {
            self.status = "Couldn't open lookup details.".into();
        }
    }

    pub(crate) fn copy_root_lookup(&mut self) {
        if self.current_root_lookup().is_some()
            && let Some(Ok(result)) = &self.root_lookup.result
        {
            let summary = format!(
                "{} — {} · {}",
                result.title, result.headline, result.subtitle
            );
            self.status = match self.copy_text(&summary) {
                Ok(()) => "Copied lookup summary".into(),
                Err(error) => format!("Copy failed: {error}"),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_syntax_respects_toggles_and_does_not_capture_currency_or_durations() {
        let prefs = Preferences::default();
        assert_eq!(
            Query::parse("weather São Paulo tomorrow in F", &prefs),
            Some(Query::Weather {
                place: "São Paulo".into(),
                fahrenheit: true,
                tomorrow: true
            })
        );
        assert_eq!(
            Query::parse("flight aa 100", &prefs),
            Some(Query::Flight("AA100".into()))
        );
        assert_eq!(
            Query::parse("6E123", &prefs),
            Some(Query::Flight("6E123".into()))
        );
        assert_eq!(
            Query::parse("$BRK.B", &prefs),
            Some(Query::Stock("BRK.B".into()))
        );
        assert_eq!(
            Query::parse("stock 7203.T", &prefs),
            Some(Query::Stock("7203.T".into()))
        );
        for query in [
            "$10",
            "$10USD",
            "$10.50USD",
            "$AAPL + 1",
            "1h30",
            "Project 42",
            "weather",
        ] {
            assert!(Query::parse(query, &prefs).is_none(), "{query}");
        }
        let disabled = Preferences {
            weather: false,
            stocks: false,
            flight: false,
            ..prefs
        };
        for query in ["weather Tokyo", "$AAPL", "AA100"] {
            assert!(Query::parse(query, &disabled).is_none(), "{query}");
        }
    }
}
