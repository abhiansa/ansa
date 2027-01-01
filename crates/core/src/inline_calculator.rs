//! Bounded, stateless calculations for the interactive launcher.

mod conversion;
mod dates;
mod phrases;
mod science;
mod text;

pub use conversion::Conversion;
pub use dates::{TimeComparison, TimeFace};

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use fend_core::{Context, CustomUnitAttribute, SpanKind};
use regex::Regex;

use crate::calculator::{self, CalcError, MAX_EXPRESSION_CHARS, format_result};

#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub display: String,
    pub copy: String,
    pub label: &'static str,
    pub chain: Option<String>,
    pub color: Option<[u8; 4]>,
    pub formats: Vec<(&'static str, String)>,
    pub conversion: Option<Box<Conversion>>,
}

impl Answer {
    fn new(value: String, label: &'static str, chainable: bool) -> Self {
        Self {
            chain: chainable.then(|| value.clone()),
            copy: value.clone(),
            display: value,
            label,
            color: None,
            formats: Vec::new(),
            conversion: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ResultCard {
    Answer(Answer),
    RatesNeeded,
    CurrencyTargetNeeded,
    Error(String),
}

/// Quotes are US dollars per unit. A missing snapshot can request a fetch;
/// a missing quote in a loaded snapshot is an ordinary calculator error.
pub type Rates = Arc<HashMap<String, f64>>;

#[derive(Default)]
pub struct Options {
    pub disable_colors: bool,
    pub rates: Option<Rates>,
    pub decimal_comma: bool,
}

struct Deadline(Instant);

impl fend_core::Interrupt for Deadline {
    fn should_interrupt(&self) -> bool {
        Instant::now() >= self.0
    }
}

pub fn evaluate(query: &str, options: &Options) -> Option<ResultCard> {
    let query = query.trim();
    let explicit = query.starts_with('=');
    let input = query.strip_prefix('=').unwrap_or(query).trim();
    if input.chars().take(MAX_EXPRESSION_CHARS + 1).count() > MAX_EXPRESSION_CHARS {
        return explicit.then(|| ResultCard::Error("Expression is too long".into()));
    }
    let mut depth = 0;
    for ch in input.chars() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            _ => {}
        }
        if !(-16..=16).contains(&depth) {
            return None;
        }
    }
    let lower = input.to_lowercase();
    if let Some(answer) = color(input) {
        return (!options.disable_colors).then_some(ResultCard::Answer(answer));
    }
    if let Some(answer) =
        text::evaluate(input).or_else(|| dates::evaluate(&lower, &jiff::Zoned::now()))
    {
        return Some(ResultCard::Answer(answer));
    }
    // Don't interpret unit names, constants or short app names as calculations.
    if !explicit
        && !input.chars().any(|ch| ch.is_ascii_digit())
        && ![" to ", " in ", "->"].iter().any(|op| lower.contains(op))
        && !lower.starts_with("density of ")
        && !science::recognizes(input)
    {
        return None;
    }
    // fend also has a scripting language. The launcher accepts expressions only.
    if input.contains(['=', '{', '}', '\\', '@', '`', '\n', '\r']) && !comparison_only(input) {
        return None;
    }
    let engine = Engine {
        options,
        math_budget: Cell::new(Duration::from_millis(24)),
    };
    let result = engine.run(input);
    match result {
        Ok(mut answer) => {
            if let Some(conversion) = &mut answer.conversion {
                if options.decimal_comma {
                    conversion.source = localize_decimal(&conversion.source);
                    for rate in conversion.rates.iter_mut().flatten() {
                        *rate = localize_decimal(rate);
                    }
                }
                conversion.source = group_integer_part(&conversion.source, options.decimal_comma);
            }
            if options.decimal_comma && (answer.chain.is_some() || answer.display.ends_with('%')) {
                answer.display = localize_decimal(&answer.display);
                answer.copy = localize_decimal(&answer.copy);
                answer.chain = answer.chain.map(|text| localize_decimal(&text));
            }
            if answer.chain.is_some() {
                answer.display = group_integer_part(&answer.display, options.decimal_comma);
            }
            Some(ResultCard::Answer(answer))
        }
        Err(error) if error.contains("exchange rates needed") => Some(ResultCard::RatesNeeded),
        Err(error) if error.contains("No exchange rate for") => Some(ResultCard::Error(error)),
        Err(error) if error.contains("incompatible") => Some(ResultCard::Error(
            "These units can’t be combined or converted.".into(),
        )),
        Err(error) if error.contains("division by zero") => {
            Some(ResultCard::Error("Can’t divide by zero.".into()))
        }
        Err(error) if error == "Finish entering the target currency." => {
            Some(ResultCard::CurrencyTargetNeeded)
        }
        Err(_) if explicit => Some(ResultCard::Error(
            "Check the expression and try again.".into(),
        )),
        Err(_) => None,
    }
}

fn localize_decimal(text: &str) -> String {
    static DECIMAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d)\.(\d)").unwrap());
    DECIMAL.replace_all(text, "$1,$2").into_owned()
}

fn group_integer_part(text: &str, decimal_comma: bool) -> String {
    let digits = text.trim_start_matches('-');
    let length = digits.bytes().take_while(u8::is_ascii_digit).count();
    let suffix = &digits[length..];
    let (decimal, grouping) = if decimal_comma {
        (',', '.')
    } else {
        ('.', ',')
    };
    if length < 4 || !(suffix.is_empty() || suffix.starts_with([' ', decimal])) {
        return text.to_owned();
    }
    let mut formatted = String::with_capacity(text.len() + length / 3);
    formatted.push_str(&text[..text.len() - digits.len()]);
    for (index, digit) in digits[..length].chars().enumerate() {
        if index != 0 && (length - index).is_multiple_of(3) {
            formatted.push(grouping);
        }
        formatted.push(digit);
    }
    formatted.push_str(suffix);
    formatted
}

fn comparison_only(input: &str) -> bool {
    if input.contains(['{', '}', '\\', '@', '`', '\n', '\r']) {
        return false;
    }
    let bytes = input.as_bytes();
    bytes.iter().enumerate().all(|(index, byte)| {
        *byte != b'='
            || index
                .checked_sub(1)
                .is_some_and(|previous| matches!(bytes[previous], b'<' | b'>' | b'=' | b'!'))
            || bytes.get(index + 1) == Some(&b'=')
    })
}

struct Engine<'a> {
    options: &'a Options,
    math_budget: Cell<Duration>,
}

impl Engine<'_> {
    fn run(&self, input: &str) -> Result<Answer, String> {
        if let Some(result) = science::evaluate(self, input) {
            return result;
        }
        let (expression, label) = phrases::normalize(input, self.options.decimal_comma)?;
        let tail = input.trim_end();
        if tail.to_ascii_lowercase().ends_with(" to")
            && expression
                .split(|ch: char| !ch.is_ascii_alphabetic())
                .any(is_currency_code)
        {
            return Err("Finish entering the target currency.".into());
        }
        let complete =
            !tail.ends_with(['+', '-', '*', '/', '^', '×', '÷', '−']) && !tail.ends_with(" mod");
        let result = self.calculate(&expression, label, complete);
        if result.is_ok() || !expression.contains('(') {
            return result.map(|answer| self.describe_conversion(&expression, answer));
        }
        static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(([^()]+)\)").unwrap());
        let now = jiff::Zoned::now();
        let expanded = BRACKETS.replace_all(&expression, |parts: &regex::Captures<'_>| {
            let inner = &parts[1];
            let answer = dates::evaluate(&inner.to_lowercase(), &now)
                .or_else(|| phrases::evaluate(self, inner).and_then(Result::ok));
            answer
                .and_then(|answer| answer.chain)
                .map_or_else(|| parts[0].to_owned(), |quantity| format!("({quantity})"))
        });
        if expanded != expression && expanded.len() <= MAX_EXPRESSION_CHARS * 4 {
            return self
                .calculate(&expanded, label, complete)
                .map(|answer| self.describe_conversion(&expanded, answer));
        }
        result
    }

    fn calculate(
        &self,
        expression: &str,
        label: &'static str,
        complete: bool,
    ) -> Result<Answer, String> {
        if let Some(result) = phrases::evaluate(self, expression) {
            return result;
        }
        if complete && let Some(answer) = self.bare_conversion(expression)? {
            return Ok(answer);
        }
        self.math(expression, label)
    }

    fn math(&self, expression: &str, label: &'static str) -> Result<Answer, String> {
        self.math_inner(expression, label, true)
    }

    fn math_inner(
        &self,
        expression: &str,
        label: &'static str,
        round_currency: bool,
    ) -> Result<Answer, String> {
        let mut context = Context::new();
        context.disable_rng();
        let mut currencies: Vec<_> = expression
            .split(|ch: char| !ch.is_ascii_alphabetic())
            .filter(|word| is_currency_code(word))
            .collect();
        currencies.sort_unstable();
        currencies.dedup();
        for &code in &currencies {
            let quote = if code == "USD" || currencies.len() == 1 {
                1.0
            } else {
                let rates = self.options.rates.as_ref().ok_or("exchange rates needed")?;
                let lookup = if code == "SATS" { "BTC" } else { code };
                let quote = rates
                    .get(lookup)
                    .copied()
                    .filter(|rate| rate.is_finite() && *rate > 0.0)
                    .ok_or_else(|| format!("No exchange rate for {code}"))?;
                if code == "SATS" {
                    quote / 100_000_000.0
                } else {
                    quote
                }
            };
            context.define_custom_unit_v1(
                code,
                code,
                &format!("{quote:e} BASE_CURRENCY"),
                &CustomUnitAttribute::None,
            );
        }
        for (symbol, definition) in [
            ("px", "!"),
            ("rem", "16 px"),
            ("em", "16 px"),
            ("ppi", "px / inch"),
            ("workday", "8 hours"),
            ("workdays", "8 hours"),
            ("yr", "365.2425 days"),
            ("year", "365.2425 days"),
            ("month", "30.436875 days"),
            ("mo", "30.436875 days"),
            ("kWh", "1000 watt hours"),
            ("mAh", "0.001 ampere hours"),
            ("Ah", "ampere hours"),
            ("mbps", "1000000 bit / second"),
            ("Mbps", "1000000 bit / second"),
            ("MBps", "1000000 byte / second"),
            ("KBps", "1000 byte / second"),
            ("GBps", "1000000000 byte / second"),
            ("TBps", "1000000000000 byte / second"),
            ("kbps", "1000 bit / second"),
            ("Kbps", "1000 bit / second"),
            ("gbps", "1000000000 bit / second"),
            ("Gbps", "1000000000 bit / second"),
            ("Tbps", "1000000000000 bit / second"),
            ("floz", "0.0295735295625 liter"),
            ("ukgal", "4.54609 liter"),
            ("ukqt", "1.1365225 liter"),
            ("ukpint", "0.56826125 liter"),
            ("ukfloz", "0.0284130625 liter"),
            ("metriccup", "0.25 liter"),
            ("mpg", "mile / gallon"),
            ("Nm", "newton meter"),
            ("lbft", "poundforce foot"),
            ("phi", "(1 + sqrt(5)) / 2"),
            ("tau", "2 pi"),
        ] {
            context.define_custom_unit_v1(symbol, symbol, definition, &CustomUnitAttribute::None);
        }
        let budget = self.math_budget.get();
        if budget.is_zero() {
            return Err("Calculation took too long".into());
        }
        let started = Instant::now();
        let deadline = Deadline(started + budget);
        let result = fend_core::evaluate_with_interrupt(expression, &mut context, &deadline)
            .map_err(|error| error.to_string());
        self.math_budget
            .set(budget.saturating_sub(started.elapsed()));
        if let Err(error) = &result {
            // Keep the existing meaning of Ansa's unambiguous short units and
            // retain their typed diagnostics where fend doesn't recognize one.
            match calculator::evaluate_extended(expression) {
                Ok(value) => return Ok(Answer::new(value.format(), label, true)),
                Err(CalcError::UnitMismatch { .. }) => {
                    return Err("These units are incompatible".into());
                }
                Err(_) => {}
            }
            return Err(error.clone());
        }
        let result = result?;
        let display = result
            .get_main_result()
            .trim()
            .trim_start_matches("approximately ")
            .trim_start_matches("approx. ");
        let first = result
            .get_main_result_spans()
            .next()
            .map(|span| span.kind());
        if display.is_empty()
            || matches!(first, Some(SpanKind::BuiltInFunction | SpanKind::Keyword))
        {
            return Err("Enter a calculation".into());
        }
        let mut answer = Answer::new(
            display.to_owned(),
            label,
            !matches!(
                first,
                Some(SpanKind::Date | SpanKind::Boolean | SpanKind::String)
            ),
        );
        if let Some((magnitude, unit)) = display.split_once(' ') {
            if ["px", "em", "rem"].contains(&unit) {
                answer.copy = format!("{magnitude}{unit}");
            } else if round_currency
                && is_currency_code(unit)
                && let Ok(value) = magnitude.replace(',', "").parse::<f64>()
            {
                let places = if value != 0.0 && value.abs() < 0.01 {
                    (3 - value.abs().log10().floor() as i32).clamp(2, 30) as usize
                } else {
                    2
                };
                answer.display = format!("{value:.places$} {unit}");
                answer.copy.clone_from(&answer.display);
                answer.chain = Some(answer.copy.clone());
            }
        }
        Ok(answer)
    }

    fn bare_conversion(&self, expression: &str) -> Result<Option<Answer>, String> {
        static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"^([+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)\s*([a-zA-Z°µ]+)(/[a-zA-Z]+)?$",
            )
            .unwrap()
        });
        let Some(parts) = AMOUNT.captures(expression) else {
            return Ok(None);
        };
        let unit = &parts[2];
        let denominator = parts.get(3).map_or("", |part| part.as_str());
        let target = match unit {
            "m" => {
                return phrases::mixed_units(self, expression, "feet", "inches").map(Some);
            }
            "km" => "mi",
            "mi" => "km",
            "kg" => "lb",
            "lb" => "kg",
            "cm" => "inch",
            "inch" => "cm",
            "h" | "hr" | "hour" | "hours" => "minutes",
            "min" => "seconds",
            "day" | "days" => "hours",
            "px" => "rem",
            "rem" | "em" => "px",
            "°F" => "°C",
            "°C" => "°F",
            _ => return Ok(None),
        };
        let target = format!("{target}{denominator}");
        self.math(&format!("{expression} to {target}"), "Conversion")
            .map(|answer| Some(self.describe_pair(expression, &target, answer)))
    }
}

fn is_currency_code(word: &str) -> bool {
    ISO_CODES.split_ascii_whitespace().any(|code| code == word)
        || word == "SATS"
        || CRYPTO.iter().any(|(code, _)| *code == word)
}

fn is_incomplete_currency(word: &str) -> bool {
    let upper = word.to_ascii_uppercase();
    !upper.is_empty()
        && !is_currency_code(&upper)
        && (upper.len() == 1 || calculator::units::Unit::from_symbol(word).is_none())
        && ISO_CODES
            .split_ascii_whitespace()
            .chain(CRYPTO.iter().map(|(code, _)| *code))
            .chain(["SATS"])
            .any(|code| code.starts_with(&upper))
}

fn currency_names() -> &'static [(&'static str, String)] {
    static NAMES: LazyLock<Vec<(&str, String)>> = LazyLock::new(|| {
        let mut names: Vec<_> = ISO_CODES
            .split_ascii_whitespace()
            .filter_map(|code| {
                let currency = iso_currency::Currency::from_code(code)?;
                let name = currency.name().to_ascii_lowercase();
                (name.contains(' ') && !name.contains(['(', ')'])).then_some((code, name))
            })
            .collect();
        names.sort_by_key(|(_, name)| std::cmp::Reverse(name.len()));
        names
    });
    &NAMES
}

const ISO_CODES: &str = "AED AFN ALL AMD ANG AOA ARS AUD AWG AZN BAM BBD BDT BGN BHD BIF BMD BND BOB BRL BSD BTN BWP BYN BZD CAD CDF CHF CLP CNY COP CRC CUP CVE CZK DJF DKK DOP DZD EGP ERN ETB EUR FJD FKP GBP GEL GHS GIP GMD GNF GTQ GYD HKD HNL HTG HUF IDR ILS INR IQD IRR ISK JMD JOD JPY KES KGS KHR KMF KPW KRW KWD KYD KZT LAK LBP LKR LRD LSL LYD MAD MDL MGA MKD MMK MNT MOP MRU MUR MVR MWK MXN MYR MZN NAD NGN NIO NOK NPR NZD OMR PAB PEN PGK PHP PKR PLN PYG QAR RON RSD RUB RWF SAR SBD SCR SDG SEK SGD SHP SLE SOS SRD SSP STN SVC SYP SZL THB TJS TMT TND TOP TRY TTD TWD TZS UAH UGX USD UYU UZS VES VND VUV WST XAF XCD XCG XOF XPF YER ZAR ZMW ZWG";

const CRYPTO: &[(&str, &str)] = &[
    ("BTC", "bitcoin"),
    ("ETH", "ethereum"),
    ("SOL", "solana"),
    ("BNB", "binancecoin"),
    ("XRP", "ripple"),
    ("ADA", "cardano"),
    ("DOGE", "dogecoin"),
    ("LTC", "litecoin"),
    ("BCH", "bitcoin-cash"),
    ("DOT", "polkadot"),
    ("AVAX", "avalanche-2"),
    ("XMR", "monero"),
    ("XNO", "nano"),
    ("LINK", "chainlink"),
    ("USDT", "tether"),
    ("USDC", "usd-coin"),
];

fn color(input: &str) -> Option<Answer> {
    if !input.starts_with('#') && !input.contains('(') {
        return None;
    }
    let parsed = csscolorparser::parse(input).ok()?;
    let [r, g, b, a] = parsed.to_rgba8();
    let hex = if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    };
    let [h, s, l, alpha] = parsed.to_hsla();
    let [lightness, chroma, hue, _] = parsed.to_oklcha();
    let mut answer = Answer::new(hex.clone(), "Color", false);
    answer.color = Some([r, g, b, a]);
    answer.formats = vec![
        ("Hex", hex),
        ("RGBA", format!("rgba({r}, {g}, {b}, {alpha:.3})")),
        (
            "HSL",
            format!(
                "hsl({h:.2} {:.2}% {:.2}% / {alpha:.3})",
                s * 100.0,
                l * 100.0
            ),
        ),
        (
            "OKLCH",
            format!("oklch({lightness:.4} {chroma:.4} {hue:.2} / {alpha:.3})"),
        ),
    ];
    Some(answer)
}
