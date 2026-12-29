use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ansa_alpha::{DailyDriver, FeatureRecordKind};
use ansa_core::action_panel::{ActionEntry, ActionId};
use ansa_core::inline_calculator::{self, Options, ResultCard, TimeComparison};
use rune::{TextEdit, Tx};
use serde::{Deserialize, Serialize};

use crate::Launcher;

const HISTORY: &str = "calculator history";
pub(crate) const HISTORY_COMMAND: &str = "calculator:history";
const FRESH_FOR: u64 = 24 * 60 * 60;
const RATES_ENDPOINT: &str =
    "https://cdn.jsdelivr.net/npm/@fawazahmed0/currency-api@latest/v1/currencies/usd.min.json";

pub(crate) fn history_command() -> ansa_domain::Command {
    use ansa_domain::{Command, CommandId, CommandKind};
    Command::new(
        CommandId::new(HISTORY_COMMAND).expect("static command ID"),
        "Calculator History",
        CommandKind::Feature {
            namespace: "calculator".into(),
        },
    )
    .with_subtitle("Search and reuse past calculations")
    .with_keywords(["calculator", "conversion", "math", "history"])
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Entry {
    pub expression: String,
    pub answer: String,
}

#[derive(Deserialize, Serialize)]
struct Quotes {
    date: String,
    fetched_at: u64,
    usd: HashMap<String, f64>,
}

#[derive(Default)]
pub(crate) struct Calculator {
    query: String,
    pub card: Option<ResultCard>,
    pub selected: bool,
    pub time: Option<TimeComparison>,
    pub drag_start: Option<TimeComparison>,
    history: Vec<Entry>,
    history_loaded: bool,
    pub history_index: usize,
    quotes: Option<Quotes>,
    rates_loaded: bool,
    uses_rates: bool,
    loading: bool,
    retry_after: Option<Instant>,
    rate_failed: bool,
    pub english_numbers: bool,
}

impl Calculator {
    pub fn is_history(&self, query: &str) -> bool {
        self.query == query && history_filter(query).is_some()
    }

    pub fn card_visible(&self, query: &str) -> bool {
        self.query == query && (self.card.is_some() || self.time.is_some())
    }

    pub fn history_rows(&self, query: &str) -> impl Iterator<Item = (usize, &Entry)> {
        let filter = history_filter(query).unwrap_or_default().to_lowercase();
        self.history.iter().enumerate().filter(move |(_, entry)| {
            entry.expression.to_lowercase().contains(&filter)
                || entry.answer.to_lowercase().contains(&filter)
        })
    }

    pub fn history_entry_selected(&self, query: &str) -> bool {
        self.is_history(query) && !(self.selected && self.card_visible(query))
    }

    pub fn rates_note(&self) -> Option<String> {
        if !self.uses_rates {
            return None;
        }
        if self.loading {
            return Some("Updating exchange rates…".into());
        }
        if let Some(quotes) = &self.quotes {
            return Some(format!("Rates · {}", quotes.date));
        }
        self.rate_failed
            .then(|| "Exchange rates unavailable · retry in Actions".into())
    }

    pub fn actions(&self, query: &str) -> Vec<ActionEntry> {
        let mut actions = Vec::new();
        if self.history_entry_selected(query) {
            if self.history_rows(query).next().is_some() {
                actions.push(ActionEntry::new(ActionId::Primary, "Copy Answer"));
                actions.push(
                    ActionEntry::new(ActionId::CalculatorCopyExpression, "Copy Expression")
                        .with_shortcut("Ctrl+Enter"),
                );
                actions.push(
                    ActionEntry::new(ActionId::CalculatorDeleteEntry, "Delete Entry")
                        .with_shortcut("Ctrl+X"),
                );
            }
            if !self.history.is_empty() {
                actions.push(
                    ActionEntry::new(ActionId::CalculatorClearHistory, "Delete All Entries")
                        .with_shortcut("Ctrl+Shift+X"),
                );
            }
            return actions;
        }
        if self.time.is_some() || matches!(self.card, Some(ResultCard::Answer(_))) {
            actions.push(ActionEntry::new(ActionId::Primary, "Copy Answer"));
            if let Some(ResultCard::Answer(answer)) = &self.card {
                if answer.chain.is_some() {
                    actions.push(
                        ActionEntry::new(ActionId::CalculatorUseAnswer, "Put Answer in Search Bar")
                            .with_shortcut("Ctrl+Enter"),
                    );
                }
                for (index, (label, _)) in answer.formats.iter().enumerate() {
                    actions.push(ActionEntry::new(
                        ActionId::CalculatorCopyColor(index),
                        format!("Copy as {label}"),
                    ));
                }
            }
            actions.push(
                ActionEntry::new(ActionId::CalculatorCopyCalculation, "Copy Calculation")
                    .with_shortcut("Ctrl+Shift+Enter"),
            );
        }
        if self.uses_rates {
            actions.push(ActionEntry::new(
                ActionId::CalculatorRefreshRates,
                "Refresh Exchange Rates",
            ));
        }
        if !self.is_history(query) {
            actions.push(ActionEntry::new(
                ActionId::CalculatorHistory,
                "Calculator History",
            ));
        }
        actions
    }
}

impl Launcher {
    pub(crate) fn refresh_calculator(&mut self) {
        let query = if self.deeplink_search_active {
            String::new()
        } else {
            self.query.text.clone()
        };
        let state = &mut self.calculator;
        state.query.clone_from(&query);
        state.selected = true;
        state.history_index = 0;
        state.drag_start = None;
        let input = history_filter(&query).unwrap_or(&query);
        state.time = if input.contains(' ') && input.len() <= 256 {
            TimeComparison::for_query(input)
        } else {
            None
        };
        state.card = None;
        state.uses_rates = false;
        if state.is_history(&query) {
            self.load_calculator_history();
        }
        if self.calculator.time.is_some() || input.trim().is_empty() {
            return;
        }
        self.evaluate_calculator();
        if self.calculator.uses_rates {
            self.request_calculator_rates(false);
        }
    }

    fn evaluate_calculator(&mut self) {
        let state = &mut self.calculator;
        let input = history_filter(&state.query).unwrap_or(&state.query);
        let mut options = locale_options(state.english_numbers);
        options.disable_colors = !self.root_lookup.preferences.color;
        let result = inline_calculator::evaluate(input, &options);
        state.uses_rates = matches!(result, Some(ResultCard::RatesNeeded));
        state.card = if state.uses_rates {
            if !state.rates_loaded
                && let Some(driver) = self.driver.as_ref()
            {
                state.quotes = read_record(driver, "rates");
                state.rates_loaded = true;
            }
            if let Some(quotes) = &state.quotes {
                options.rates = Some(Arc::new(quotes.usd.clone()));
                inline_calculator::evaluate(input, &options)
            } else {
                result
            }
        } else {
            result
        };
    }

    fn request_calculator_rates(&mut self, force: bool) {
        let fixture = self.fixture_run();
        let state = &mut self.calculator;
        if fixture
            || state.loading
            || (!force
                && (state
                    .retry_after
                    .is_some_and(|until| Instant::now() < until)
                    || state.quotes.as_ref().is_some_and(|quotes| {
                        clock().saturating_sub(quotes.fetched_at) < FRESH_FOR
                    })))
        {
            return;
        }
        state.loading = true;
        let handle = self.handle.clone();
        std::thread::spawn(move || {
            let result = fetch_quotes();
            handle.update(move |s, tx| {
                s.calculator.loading = false;
                match result {
                    Ok(quotes) => {
                        if let Some(driver) = s.driver.as_ref() {
                            let _ = write_record(driver, "rates", &quotes);
                        }
                        s.calculator.quotes = Some(quotes);
                        s.calculator.retry_after = None;
                        s.calculator.rate_failed = false;
                    }
                    Err(offline) => {
                        let delay = if offline { 60 } else { 1800 };
                        s.calculator.retry_after =
                            Some(Instant::now() + Duration::from_secs(delay));
                        s.calculator.rate_failed = true;
                    }
                }
                if s.calculator.uses_rates && s.calculator.query == s.query.text {
                    s.evaluate_calculator();
                    if s.visible {
                        s.sync_window_height(tx);
                    }
                }
            });
        });
    }

    fn load_calculator_history(&mut self) {
        if !self.calculator.history_loaded
            && let Some(driver) = self.driver.as_ref()
        {
            self.calculator.history = read_record(driver, "history").unwrap_or_default();
            self.calculator.history_loaded = true;
        }
    }

    fn save_calculator_history(&mut self) {
        if let Some(driver) = self.driver.as_ref()
            && let Err(error) = write_record(driver, "history", &self.calculator.history)
        {
            self.status = format!("Couldn't save Calculator History: {error}");
        }
    }

    pub(crate) fn load_calculator_preferences(&mut self) {
        if let Some(driver) = &self.driver {
            self.calculator.english_numbers =
                read_record(driver, "english-numbers").unwrap_or(false);
        }
    }

    pub(crate) fn set_calculator_number_format(&mut self, english: bool) {
        self.calculator.english_numbers = english;
        if let Some(driver) = &self.driver
            && let Err(error) = write_record(driver, "english-numbers", &english)
        {
            self.status = format!("Couldn't save calculator preferences: {error}");
        }
        if self.calculator.card.is_some() && self.calculator.query == self.query.text {
            self.evaluate_calculator();
        }
    }

    pub(crate) fn calculator_action(&mut self, action: ActionId, tx: &mut Tx) {
        let query = self.query.text.clone();
        if action == ActionId::CalculatorHistory {
            self.query = TextEdit::new("Calculator History");
            self.on_query_changed(tx);
            tx.focus("search", false);
            return;
        }
        if action == ActionId::CalculatorRefreshRates {
            self.request_calculator_rates(true);
            return;
        }
        if self.calculator.history_entry_selected(&query)
            || (self.calculator.is_history(&query) && action == ActionId::CalculatorClearHistory)
        {
            let entry = self
                .calculator
                .history_rows(&query)
                .nth(self.calculator.history_index)
                .map(|(index, entry)| (index, entry.clone()));
            match (action, entry) {
                (ActionId::CalculatorClearHistory, _) => {
                    self.calculator.history.clear();
                    self.calculator.history_index = 0;
                    self.save_calculator_history();
                }
                (ActionId::CalculatorDeleteEntry, Some((index, _))) => {
                    self.calculator.history.remove(index);
                    let count = self.calculator.history_rows(&query).count();
                    self.calculator.history_index =
                        self.calculator.history_index.min(count.saturating_sub(1));
                    self.save_calculator_history();
                }
                (ActionId::Primary | ActionId::CopyTarget, Some((_, entry))) => {
                    self.copy_calculator_value(&entry.answer);
                }
                (ActionId::CalculatorCopyExpression, Some((_, entry))) => {
                    self.copy_calculator_value(&entry.expression);
                }
                _ => {}
            }
            return;
        }
        if !self.calculator.card_visible(&query) {
            return;
        }
        let (answer, chain) = if let Some(time) = &self.calculator.time {
            (time.copy_text(), None)
        } else if let Some(ResultCard::Answer(answer)) = &self.calculator.card {
            if let ActionId::CalculatorCopyColor(index) = action {
                if let Some((_, value)) = answer.formats.get(index).cloned() {
                    self.copy_calculator_value(&value);
                }
                return;
            }
            (answer.copy.clone(), answer.chain.clone())
        } else {
            return;
        };
        let expression = calculator_expression(&query).to_owned();
        match action {
            ActionId::CalculatorUseAnswer => {
                let Some(value) = chain else {
                    return;
                };
                let next_query = if self.calculator.is_history(&query) {
                    format!("Calculator History {value}")
                } else {
                    value
                };
                self.query = TextEdit::new(&next_query);
                self.on_query_changed(tx);
                tx.focus("search", false);
            }
            ActionId::CalculatorCopyCalculation => {
                self.copy_calculator_value(&format!("{expression} = {answer}"));
                return;
            }
            ActionId::Primary | ActionId::CopyTarget => {
                if !self.copy_calculator_value(&answer) {
                    return;
                }
            }
            _ => return,
        }
        self.load_calculator_history();
        self.calculator
            .history
            .retain(|entry| entry.expression != expression || entry.answer != answer);
        self.calculator
            .history
            .insert(0, Entry { expression, answer });
        self.calculator.history.truncate(100);
        self.save_calculator_history();
    }

    fn copy_calculator_value(&mut self, value: &str) -> bool {
        match self.copy_text(value) {
            Ok(()) => {
                self.status = format!("Copied {value}");
                true
            }
            Err(error) => {
                self.status = format!("Copy failed: {error}");
                false
            }
        }
    }
}

pub(crate) fn calculator_expression(query: &str) -> &str {
    history_filter(query)
        .unwrap_or(query)
        .trim()
        .trim_start_matches('=')
        .trim()
}

fn history_filter(query: &str) -> Option<&str> {
    let query = query.trim();
    let (prefix, suffix) = query.split_at_checked(HISTORY.len())?;
    (prefix.eq_ignore_ascii_case(HISTORY) && (suffix.is_empty() || suffix.starts_with(' ')))
        .then(|| suffix.trim())
}

pub(crate) fn read_record<T: serde::de::DeserializeOwned>(
    driver: &DailyDriver,
    id: &str,
) -> Option<T> {
    let record = driver
        .get_feature_record(FeatureRecordKind::Calculator, id)
        .ok()??;
    serde_json::from_str(&record.payload_json).ok()
}

pub(crate) fn write_record<T: Serialize>(
    driver: &DailyDriver,
    id: &str,
    value: &T,
) -> Result<(), String> {
    let kind = FeatureRecordKind::Calculator;
    let payload = serde_json::to_string(value).map_err(|error| error.to_string())?;
    let existing = driver
        .get_feature_record(kind, id)
        .map_err(|error| error.to_string())?;
    if let Some(record) = existing {
        driver.update_feature_record(kind, id, &payload, record.revision)
    } else {
        driver.create_feature_record(kind, id, &payload)
    }
    .map(|_| ())
    .map_err(|error| error.to_string())
}

fn clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn fetch_quotes() -> Result<Quotes, bool> {
    #[derive(Deserialize)]
    struct Feed {
        date: String,
        usd: HashMap<String, f64>,
    }
    let client = zed_reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|_| false)?;
    let response = client
        .get(RATES_ENDPOINT)
        .send()
        .map_err(|error| error.is_connect() || error.is_timeout())?
        .error_for_status()
        .map_err(|_| false)?;
    let feed: Feed =
        serde_json::from_reader(std::io::Read::take(response, 1024 * 1024)).map_err(|_| false)?;
    if feed.usd.get("usd") != Some(&1.0) || feed.usd.len() < 100 {
        return Err(false);
    }
    let usd = feed
        .usd
        .into_iter()
        .filter_map(|(code, quote)| {
            let inverse = 1.0 / quote;
            (inverse.is_finite() && inverse > 0.0).then(|| (code.to_ascii_uppercase(), inverse))
        })
        .collect();
    Ok(Quotes {
        date: feed.date,
        fetched_at: clock(),
        usd,
    })
}

fn locale_options(english: bool) -> Options {
    let numeric = ["LC_ALL", "LC_NUMERIC"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .or_else(sys_locale::get_locale)
        .unwrap_or_default();
    let language = numeric.split(['_', '-']).next().unwrap_or("");
    Options {
        decimal_comma: !english
            && matches!(
                language,
                "de" | "fr" | "es" | "it" | "pt" | "pl" | "ru" | "sv" | "da" | "nl" | "fi"
            ),
        ..Options::default()
    }
}
