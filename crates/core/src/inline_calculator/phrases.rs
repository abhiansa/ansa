use super::*;
use regex::Captures;

macro_rules! pattern {
    ($expression:literal) => {{
        static PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new($expression).unwrap());
        &*PATTERN
    }};
}

pub(super) fn normalize(
    input: &str,
    decimal_comma: bool,
) -> Result<(String, &'static str), String> {
    let input = input.trim().trim_end_matches('?').trim_end();
    let mut text = pattern!(r"(?i)^(?:calculate|compute|evaluate|what is|what's|how much is|convert|exchange rate for|take)\s+")
        .replace(input, "")
        .into_owned();
    text = text
        .replace(['×', '·'], "*")
        .replace('÷', "/")
        .replace('−', "-")
        .replace(['’', '′'], "'")
        .replace(['”', '″'], "\"");
    if decimal_comma {
        text = canonical_decimal_comma(&text)?;
    } else if !text.contains('(') && !text.contains(" of ") {
        text = pattern!(r"(\d),(\d{3})(?:,(\d{3}))?(?:,(\d{3}))?(?:,(\d{3}))?\b")
            .replace_all(&text, "$1$2$3$4$5")
            .into_owned();
    }
    text = pattern!(r"(?i)\bfl\s+oz\b")
        .replace_all(&text, "floz")
        .into_owned();
    text = pattern!(r"(?i)\bmetric cups?\b")
        .replace_all(&text, "metriccup")
        .into_owned();
    text = pattern!(r"(?i)\bimperial (gallons?|quarts?|pints?|fluid ounces?|tablespoons?)\b")
        .replace_all(&text, |m: &Captures<'_>| {
            match m[1].to_ascii_lowercase().as_str() {
                "gallon" | "gallons" => "ukgal",
                "quart" | "quarts" => "ukqt",
                "pint" | "pints" => "ukpint",
                "tablespoon" | "tablespoons" => "(5 ukfloz / 8)",
                _ => "ukfloz",
            }
        })
        .into_owned();
    for (rule, token) in WORD_RULES.iter() {
        text = rule.replace_all(&text, *token).into_owned();
    }
    text = pattern!(r"(?i)\b(thousand|million|billion|trillion|quadrillion)\b")
        .replace_all(&text, |m: &Captures<'_>| {
            match m[1].to_ascii_lowercase().as_str() {
                "thousand" => "* 1e3",
                "million" => "* 1e6",
                "billion" => "* 1e9",
                "trillion" => "* 1e12",
                _ => "* 1e15",
            }
        })
        .into_owned();
    text = pattern!(r"(?i)^how many (.+?) (?:are )?in (?:an? )?(.+)$")
        .replace(&text, "$2 to $1")
        .into_owned();
    text = pattern!(r"^([a-zA-Z]+) in ((?:[+-]?\d|an? ).+)$")
        .replace(&text, "$2 to $1")
        .into_owned();
    text = pattern!(r"\bin an? ")
        .replace_all(&text, " in 1 ")
        .into_owned();
    text = pattern!(r#"(\d+(?:\.\d+)?)\s*'\s*(\d+(?:\.\d+)?)\s*""#)
        .replace_all(&text, "($1 feet + $2 inches)")
        .into_owned();
    text = pattern!(r#"(\d+(?:\.\d+)?)\s*""#)
        .replace_all(&text, "$1 inches")
        .into_owned();
    text = pattern!(r"(\d+) +(\d+)/(\d+)\s*([a-zA-Z]+)")
        .replace_all(&text, "($1+$2/$3) $4")
        .into_owned();
    text = pattern!(r"(\d+)/(\d+)\s+([a-zA-Z]+)\b")
        .replace_all(&text, "($1/$2) $3")
        .into_owned();
    text = pattern!(r"(\d+)\s*[xX]\s*(\d+)")
        .replace_all(&text, "$1 * $2")
        .into_owned();
    text = pattern!(r"\b(\d+(?:\.\d+)?)[kK]\b")
        .replace_all(&text, "($1 * 1000)")
        .into_owned();
    text = pattern!(r"(?i)(\d+)\s*(°?[CF])\b")
        .replace_all(&text, |m: &Captures<'_>| {
            format!(
                "{} °{}",
                &m[1],
                m[2].trim_start_matches('°').to_ascii_uppercase()
            )
        })
        .into_owned();
    text = pattern!(r"(?i)\b(to|in|as) (C|F)$")
        .replace(&text, |m: &Captures<'_>| {
            format!("{} °{}", &m[1], m[2].to_ascii_uppercase())
        })
        .into_owned();
    text = pattern!(r"(?i)\b(mm|cm|km|m|in|ft|yd|mi)(?:([23])\b|([²³]))")
        .replace_all(&text, |m: &Captures<'_>| {
            format!(
                "{}^{}",
                &m[1],
                if m.get(2)
                    .or_else(|| m.get(3))
                    .is_some_and(|part| matches!(part.as_str(), "2" | "²"))
                {
                    2
                } else {
                    3
                }
            )
        })
        .into_owned();
    text = pattern!(
        r"(?i)\b(sq\.?|square|cubic) (mm|cm|km|m|in|ft|yd|mi|meters?|feet|inches|yards?|miles?)\b"
    )
    .replace_all(&text, |m: &Captures<'_>| {
        format!(
            "{}^{}",
            &m[2],
            if m[1].eq_ignore_ascii_case("cubic") {
                3
            } else {
                2
            }
        )
    })
    .into_owned();
    text = pattern!(r"(?i)\b(\d+(?:\.\d+)?)([a-z]+)\s+(\d+(?:\.\d+)?)([a-z]+)\b|\b(\d+(?:\.\d+)?)\s+([a-z]+)\s+(\d+(?:\.\d+)?)\s+([a-z]+)\b")
        .replace_all(&text, |m: &Captures<'_>| {
            let start = if m.get(1).is_some() { 1 } else { 5 };
            if unit_family(&m[start + 1]) != 0 && unit_family(&m[start + 1]) == unit_family(&m[start + 3]) {
                format!("(({} {} + {} {}) to {})", &m[start], &m[start + 1], &m[start + 2], &m[start + 3], &m[start + 1])
            } else {
                m[0].to_owned()
            }
        }).into_owned();
    text = normalize_money(&text);
    if let Some(parts) = pattern!(r"^([+-]?[\d.]+)\s*([A-Z]{3,5})\s+([A-Z]{3,5})$").captures(&text)
        && is_currency_code(&parts[2])
        && is_currency_code(&parts[3])
    {
        text = format!("{} {} to {}", &parts[1], &parts[2], &parts[3]);
    }
    text = pattern!(r"(?i)(\s/\s+)(\d+(?:\.\d+)?\s*([a-z]+))\b")
        .replace_all(&text, |m: &Captures<'_>| {
            if matches!(&m[3], "people" | "friends") {
                m[0].to_owned()
            } else {
                format!("{}({})", &m[1], &m[2])
            }
        })
        .into_owned();
    text = pattern!(r"(?i)^(-?0(?:x[0-9a-f]+|b[01]+|o[0-7]+))$")
        .replace(&text, "$1 to decimal")
        .into_owned();
    text = pattern!(r"(?i)\b(as|in)\s+(hex(?:adecimal)?|binary|oct(?:al)?|decimal|base\s+\d+)\b")
        .replace_all(&text, "to $2")
        .into_owned();
    text = pattern!(r"(?i)\s+(?:to|in|as)\s*$|(?:[+\-*/^]|\bmod)\s*$")
        .replace(&text, "")
        .trim()
        .to_owned();
    let label = if text.contains(" to ") || text.contains(" in ") {
        "Conversion"
    } else {
        "Result"
    };
    Ok((text, label))
}

fn canonical_decimal_comma(text: &str) -> Result<String, String> {
    let mut normalized = String::with_capacity(text.len());
    let mut offset = 0;
    for token in pattern!(r"\d+(?:[.,]\d+)*").find_iter(text) {
        normalized.push_str(&text[offset..token.start()]);
        let literal = token.as_str();
        let (integer, fraction) = literal.split_once(',').unwrap_or((literal, ""));
        let mut groups = integer.split('.');
        let first = groups.next().unwrap_or_default();
        if (!fraction.is_empty() && !fraction.bytes().all(|digit| digit.is_ascii_digit()))
            || (integer.contains('.') && (first.len() > 3 || groups.any(|group| group.len() != 3)))
        {
            return Err("Ambiguous number separators".into());
        }
        normalized.extend(integer.chars().filter(|digit| *digit != '.'));
        if !fraction.is_empty() {
            normalized.push('.');
            normalized.push_str(fraction);
        }
        offset = token.end();
    }
    normalized.push_str(&text[offset..]);
    Ok(normalized.replace(';', ","))
}

static WORD_RULES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        ("per cent|percentage|percent", "%"),
        ("multiplied by|times", "*"),
        ("divided by|per", "/"),
        ("plus", "+"),
        ("minus", "-"),
        ("to the power of|raised to|exponent|to the", "^"),
        ("squared", "^2"),
        ("cubed", "^3"),
        ("into|is what in|is how many", "to"),
    ]
    .into_iter()
    .map(|(rule, token)| (Regex::new(&format!(r"(?i)\b(?:{rule})\b")).unwrap(), token))
    .collect()
});

fn unit_family(unit: &str) -> u8 {
    match unit {
        "h" | "hr" | "hrs" | "hour" | "hours" | "min" | "mins" | "minutes" | "s" | "sec"
        | "seconds" => 1,
        "ft" | "feet" | "foot" | "in" | "inch" | "inches" | "m" | "cm" | "mm" => 2,
        "kg" | "g" | "oz" | "lb" | "lbs" => 3,
        _ => 0,
    }
}

fn normalize_money(input: &str) -> String {
    static CURRENCY_NAMES: LazyLock<Regex> = LazyLock::new(|| {
        let names = currency_names()
            .iter()
            .map(|(_, name)| regex::escape(name))
            .collect::<Vec<_>>()
            .join("|");
        Regex::new(&format!(r"(?i)\b({names})s?\b")).unwrap()
    });
    let input = if input.contains(' ') {
        CURRENCY_NAMES.replace_all(input, |parts: &Captures<'_>| {
            currency_names()
                .iter()
                .find(|(_, name)| name.eq_ignore_ascii_case(&parts[1]))
                .map_or_else(|| parts[0].to_owned(), |(code, _)| (*code).to_owned())
        })
    } else {
        std::borrow::Cow::Borrowed(input)
    };
    let text = pattern!(r"([$€£₹¥])\s*(\d+(?:\.\d+)?)(M|bn|T|k)?|\b(\d+(?:\.\d+)?)\s*([$€£₹¥])")
        .replace_all(input.as_ref(), |m: &Captures<'_>| {
            let (sign, value) = if let Some(sign) = m.get(1) {
                (sign.as_str(), &m[2])
            } else {
                (&m[5], &m[4])
            };
            let code = match sign {
                "$" => "USD",
                "€" => "EUR",
                "£" => "GBP",
                "₹" => "INR",
                _ => "JPY",
            };
            match m.get(3).map(|part| part.as_str()) {
                Some("M") => format!("{value}e6 {code}"),
                Some("bn") => format!("{value}e9 {code}"),
                Some("T") => format!("{value}e12 {code}"),
                Some("k") => format!("{value}e3 {code}"),
                _ => format!("{value} {code}"),
            }
        });
    pattern!(r"(?i)\b[a-z]+\b")
        .replace_all(&text, |m: &Captures<'_>| {
            let word = &m[0];
            let upper = word.to_ascii_uppercase();
            let lower = word.to_ascii_lowercase();
            match lower.as_str() {
                "dollar" | "dollars" => "USD".into(),
                "euro" | "euros" => "EUR".into(),
                "rupee" | "rupees" => "INR".into(),
                "yen" => "JPY".into(),
                "yuan" | "renminbi" | "rmb" => "CNY".into(),
                "franc" | "francs" => "CHF".into(),
                "peso" | "pesos" => "MXN".into(),
                "bitcoin" => "BTC".into(),
                "satoshi" | "satoshis" => "SATS".into(),
                "cup" | "cop" | "gel" | "all" | "try" | "pen" | "mad" if word != upper => {
                    word.into()
                }
                _ if is_currency_code(&upper) => upper,
                _ => word.into(),
            }
        })
        .into_owned()
}

pub(super) fn evaluate(engine: &Engine<'_>, text: &str) -> Option<Result<Answer, String>> {
    macro_rules! capture {
        ($pattern:literal, $name:ident => $action:expr) => {
            if let Some($name) = pattern!($pattern).captures(text) {
                let evaluate_phrase = || -> Result<Answer, String> { $action };
                return Some(evaluate_phrase());
            }
        };
    }
    if let Some(result) = cooking(engine, text)
        .or_else(|| statistics(engine, text))
        .or_else(|| finance(engine, text))
    {
        return Some(result);
    }
    capture!(r"(?i)^(.+?)\s+(?:to|as)\s+base (\d+)$", m => {
        let radix = m[2].parse::<u32>().map_err(|_| "Expected a base from 2 to 36")?;
        let value = number(engine, &m[1])?;
        if !(2..=36).contains(&radix) || value.fract() != 0.0 || value.abs() > 9_007_199_254_740_992.0 {
            return Err("Base conversion requires a whole number and a base from 2 to 36".into());
        }
        let mut rest = value.abs() as u64;
        let mut digits = Vec::new();
        loop {
            digits.push(char::from_digit((rest % u64::from(radix)) as u32, radix).unwrap());
            rest /= u64::from(radix);
            if rest == 0 { break; }
        }
        if value < 0.0 { digits.push('-'); }
        Ok(Answer::new(digits.into_iter().rev().collect(), "Base Conversion", false))
    });
    capture!(r"(?i)^is (\d+) (?:a )?prime(?: number)?$", m => {
        let value = m[1].parse::<u64>().map_err(|_| "Expected a whole number")?;
        Ok(Answer::new(is_prime(value).to_string(), "Prime", false))
    });
    capture!(r"(?i)^remainder of (.+?) / (.+)$", m => {
        let divisor = number(engine, &m[2])?;
        if divisor == 0.0 { return Err("division by zero".into()); }
        Ok(Answer::new(format_result(number(engine, &m[1])? % divisor), "Remainder", true))
    });
    capture!(r"(?i)^(.+?) (?:mod|remainder) (.+)$", m => {
        let divisor = number(engine, &m[2])?;
        if divisor == 0.0 { return Err("division by zero".into()); }
        Ok(Answer::new(format_result(number(engine, &m[1])? % divisor), "Remainder", true))
    });
    capture!(r"(?i)^clamp (.+?) between (.+?) and (.+)$", m => {
        let value = number(engine, &m[1])?;
        let low = number(engine, &m[2])?;
        let high = number(engine, &m[3])?;
        if low > high { return Err("Minimum must be less than maximum".into()); }
        Ok(Answer::new(format_result(value.clamp(low, high)), "Clamped", true))
    });
    capture!(r"(?i)^(.+?) is to (.+?) as (.+?) is to (.+)$", m => {
        if &m[4] == "what" {
            engine.math(&format!("({}) / ({}) * ({})", &m[3], &m[1], &m[2]), "Proportion")
        } else if &m[3] == "what" {
            engine.math(&format!("({}) / ({}) * ({})", &m[1], &m[2], &m[4]), "Proportion")
        } else { Err("Specify which term is unknown with ‘what’".into()) }
    });
    capture!(r"(?i)^(.+?) is (.+?) \^ what$", m => {
        engine.math(&format!("ln({}) / ln({})", &m[1], &m[2]), "Logarithm")
    });
    capture!(r"(?i)^(.+?) (?:to (.+?) as multiplier|as multiplier of (.+?))$", m => {
        let expression = if let Some(part) = m.get(2) { format!("({}) / ({})", part.as_str(), &m[1]) }
            else { format!("({}) / ({})", &m[1], &m[3]) };
        Ok(Answer::new(format!("{}x", format_result(number(engine, &expression)?)), "Multiplier", false))
    });
    capture!(r"(?i)^(.+?) (?:is what /|is what per) (.+)$", m => {
        let currency = m[1].split(|ch: char| !ch.is_ascii_alphabetic()).find(|word| is_currency_code(word))
            .ok_or("Expected a currency rate")?;
        engine.math(&format!("({}) to {currency}/{}", &m[1], &m[2]), "Rate")
    });
    capture!(r"(?i)^(.+?/.+?) for (\d.+)$", m => {
        engine.math(&format!("({}) * ({})", &m[1], &m[2]), "Total")
    });
    capture!(r"(?i)^(.+?) is what % (with|off) (.+)$", m => {
        let expression = if &m[2] == "with" { format!("({0}) / (({0}) + ({1}))", &m[1], &m[3]) }
            else { format!("1 - ({}) / ({})", &m[1], &m[3]) };
        percent(engine, &expression, "Percentage")
    });
    capture!(r"(?i)^what % is (.+?) of (.+)$", m => {
        percent(engine, &format!("({}) / ({})", &m[1], &m[2]), "Percentage")
    });
    capture!(r"(?i)^(.+?) to (.+?) is what %$", m => {
        percent(engine, &format!("({}) / ({}) - 1", &m[2], &m[1]), "Percent Change")
    });
    capture!(r"(?i)^(.+?) as % after adding (.+)$", m => {
        percent(engine, &format!("({}) / (({}) - ({})) - 1", &m[1], &m[1], &m[2]), "Percent Change")
    });
    capture!(r"(?i)^if (.+?) is (.+?)%\s*,?\s*what is (.+?)(%)?$", m => {
        if m.get(4).is_some() {
            engine.math(&format!("({}) * ({}) / ({})", &m[1], &m[3], &m[2]), "Percentage")
        } else {
            percent(engine, &format!("({}) / ({}) * ({}) / 100", &m[3], &m[1], &m[2]), "Percentage")
        }
    });
    capture!(r"(?i)^(.+?) permutation (.+)$", m => {
        engine.math(&format!("({}) nPr ({})", &m[1], &m[2]), "Permutation")
    });
    capture!(r"(?i)^(pow|log|root|round|hypot|atan2)\((.+),(.+)\)$", m => {
        let a = m[2].trim();
        let b = m[3].trim();
        let expression = match &m[1] {
            "pow" => format!("({a})^({b})"),
            "log" => format!("ln({a}) / ln({b})"),
            "root" => format!("({a})^(1/({b}))"),
            "round" => format!("({a}) to {b} dp"),
            "hypot" => format!("sqrt(({a})^2 + ({b})^2)"),
            _ => {
                let y = number(engine, a)?;
                let x = number(engine, b)?;
                return Ok(Answer::new(format_result(y.atan2(x)), "Angle", true));
            }
        };
        engine.math(&expression, "Result")
    });
    capture!(r"(?i)^(?:split )?(.+?) (?:split|between|among|/)\s*(\d+)(?: people| friends)?$", m => {
        if m[0].contains('/') && !m[0].ends_with(" people") { return engine.math(text, "Result"); }
        engine.math(&format!("({}) / {}", &m[1], &m[2]), "Per Person")
    });
    capture!(r"(?i)^(?:(?:lo|down|up)ad |download |upload |transfer |send )(.+?) at (.+)$", m => {
        duration(engine, &format!("({}) / ({})", &m[1], &m[2]), "Duration")
    });
    capture!(r"(?i)^(time saved )?(.+?) at (\d+(?:\.\d+)?)\s*(?:x|\*)(?: speed)?$", m => {
        let factor = m[3].parse::<f64>().map_err(|error| error.to_string())?;
        let factor = if m.get(1).is_some() { 1.0 - 1.0 / factor } else { 1.0 / factor };
        engine.math(&format!("({}) * {factor}", &m[2]), "Playback")
    });
    capture!(r"(?i)^(.+?) (?:to|in|as) (?:duration|timespan|hms|laptime)$", m => {
        duration(engine, &m[1], m[0].split_whitespace().last().unwrap_or("Duration"))
    });
    capture!(r"(?i)^(.+?) (?:to|in|as) (?:sci|scientific notation|fraction|dms|multiplier)$", m => {
        let value = if m[0].ends_with("dms") {
            number(engine, &format!("({}) to degrees", &m[1]))?
        } else { number(engine, &m[1])? };
        if m[0].ends_with("fraction") {
            let (num, den) = (1..=10_000).find_map(|den| {
                let num = (value * f64::from(den)).round();
                ((num / f64::from(den) - value).abs() < 1e-12).then_some((num, den))
            }).ok_or("No simple fraction")?;
            Ok(Answer::new(format!("{num}/{den}"), "Fraction", true))
        } else if m[0].ends_with("dms") {
            let abs = value.abs();
            Ok(Answer::new(format!("{}{}° {}′ {}″", if value < 0.0 { "−" } else { "" }, abs.trunc(), ((abs.fract()) * 60.0).trunc(), format_result((abs * 60.0).fract() * 60.0)), "Angle", false))
        } else if m[0].ends_with("multiplier") {
            Ok(Answer::new(format!("{}x", format_result(value)), "Multiplier", false))
        } else {
            Ok(Answer::new(format!("{value:e}"), "Scientific Notation", true))
        }
    });
    capture!(r"(?i)^(.+?) (?:as (?:a )?% of|is what % of|out of) (.+)$", m => {
        percent(engine, &format!("({}) / ({})", &m[1], &m[2]), "Percentage")
    });
    capture!(r"(?i)^% (?:change|increase|decrease) from (.+?) to (.+)$", m => {
        percent(engine, &format!("(({}) / ({}) - 1)", &m[2], &m[1]), "Percent Change")
    });
    capture!(r"(?i)^(.+?) as (?:a )?%$", m => percent(engine, &m[1], "Percentage"));
    capture!(r"(?i)^(.+?)%\s*(tip|discount|tax|sales tax|vat|gst)?\s*(off|on|of|in) (.+)$", m => {
        let named = m.get(2).map_or("", |value| value.as_str());
        let (factor, label) = match (&m[3], named) {
            ("off", _) => (format!("1 - ({}) / 100", &m[1]), "Discounted"),
            ("on", "tip") => (format!("({}) / 100", &m[1]), "Tip"),
            ("on", _) => (format!("1 + ({}) / 100", &m[1]), "Total"),
            ("in", "tax" | "sales tax" | "vat" | "gst") => (format!("({0}) / (100 + ({0}))", &m[1]), "Tax"),
            _ => (format!("({}) / 100", &m[1]), "Result"),
        };
        engine.math(&format!("({}) * ({factor})", &m[4]), label)
    });
    capture!(r"(?i)^(.+?)\s*([+-])\s*(\d+(?:\.\d+)?)%\s*(?:tax|tip|vat|gst)?$", m => {
        engine.math(&format!("({}) * (1 {} {} / 100)", &m[1], &m[2], &m[3]), "Result")
    });
    capture!(r"(?i)^(.+?) is (\d+(?:\.\d+)?)%\s*(of|off) what$", m => {
        let denominator = if &m[3] == "off" { format!("1 - {} / 100", &m[2]) } else { format!("{} / 100", &m[2]) };
        engine.math(&format!("({}) / ({denominator})", &m[1]), "Result")
    });
    capture!(r"(?i)^(\d+(?:\.\d+)?)%\s*of what is (.+)$", m => {
        engine.math(&format!("({}) / ({} / 100)", &m[2], &m[1]), "Result")
    });
    capture!(r"(?i)^half of (.+)$", m => engine.math(&format!("({}) / 2", &m[1]), "Result"));
    capture!(r"(?i)^ratio of (.+?) to (.+)$", m => {
        let ratio = number(engine, &format!("({}) / ({})", &m[1], &m[2]))?;
        let (a, b) = (1..=10_000).find_map(|b| {
            let a = (ratio * f64::from(b)).round();
            ((a / f64::from(b) - ratio).abs() < 1e-8).then_some((a, b))
        }).ok_or("No simple ratio")?;
        Ok(Answer::new(format!("{a} : {b}"), "Ratio", false))
    });
    capture!(r"(?i)^(square root of|cube root of|(?:root \d+|\d+ root) of) (.+)$", m => {
        let degree = match &m[1] { "square root of" => "2", "cube root of" => "3", rest => rest.split_whitespace().find(|part| part.as_bytes()[0].is_ascii_digit()).unwrap_or("2") };
        if degree == "3" && let Some(positive) = m[2].strip_prefix('-') {
            return engine.math(&format!("-(({positive})^(1/3))"), "Root");
        }
        engine.math(&format!("({})^(1/{degree})", &m[2]), "Root")
    });
    capture!(r"(?i)^log(?:arithm)? (.+?) base (.+)$", m => {
        engine.math(&format!("ln({}) / ln({})", &m[1], &m[2]), "Logarithm")
    });
    capture!(r"(?i)^(.+?) (?:to|as) (\d+) (?:dp|decimal places?|digits?)$", m => {
        engine.math(&format!("({}) to {} dp", &m[1], &m[2]), "Rounded")
    });
    capture!(r"(?i)^(?:round )?(.+?) (?:rounded(?: (up|down))?(?: to)?|to|(?:up|down) to) (?:the )?(nearest|next|last) (.+)$", m => {
        let unit = match &m[4] { "quarter" => "0.25", "half" => "0.5", "ten" => "10", "hundred" => "100", other => other };
        let direction = match (m.get(2).map(|part| part.as_str()), &m[3]) {
            (Some("up"), _) | (_, "next") => "ceil", (Some("down"), _) | (_, "last") => "floor", _ => "round",
        };
        round_step(engine, &m[1], unit, direction)
    });
    capture!(r"(?i)^round (.+?) (up|down) to (.+)$", m => {
        round_step(engine, &m[1], &m[3], if &m[2] == "up" { "ceil" } else { "floor" })
    });
    capture!(r"(?i)^(?:round (.+?) (up|down)|(.+?) rounded(?: (up|down))?)$", m => {
        let value = m.get(1).or_else(|| m.get(3)).unwrap().as_str();
        let function = match m.get(2).or_else(|| m.get(4)).map(|part| part.as_str()) {
            Some("up") => "ceil", Some("down") => "floor", _ => "round",
        };
        engine.math(&format!("{function}({value})"), "Rounded")
    });
    capture!(r"(?i)^(.+?) (?:to|in) (.+?) at (.+?ppi)$", m => {
        let op = if m[2].eq_ignore_ascii_case("px") { '*' } else { '/' };
        engine.math(&format!("(({}) {op} ({})) to {}", &m[1], &m[3], &m[2]), "Conversion")
    });
    capture!(r"(?i)^ppi of (.+?) display at (\d+) \* (\d+)$", m => {
        engine.math(&format!("sqrt({}^2 + {}^2) px / ({}) to ppi", &m[2], &m[3], &m[1]), "Pixel Density")
    });
    if let Some(parts) =
        pattern!(r"(?i)^(.+?) (?:to|in|as) ([a-z]+)(?: and | ?& ?| )([a-z]+)$").captures(text)
        && let Ok(answer) = mixed_units(engine, &parts[1], &parts[2], &parts[3])
    {
        return Some(Ok(answer));
    }
    capture!(r"(?i)^(.+?) (?:to|in) (?:pitch|note)$", m => {
        let hz = number(engine, &format!("({}) to Hz", &m[1]))?;
        if hz <= 0.0 { return Err("Pitch requires a positive frequency".into()); }
        let note = (69.0 + 12.0 * (hz / 440.0).log2()).round() as i32;
        let names = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"];
        Ok(Answer::new(format!("{}{}", names[note.rem_euclid(12) as usize], note.div_euclid(12) - 1), "Pitch", false))
    });
    capture!(r"(?i)^([a-g])([#b]?)(-?\d{1,2}) (?:to|in) hz$", m => {
        let step = match m[1].to_ascii_lowercase().as_str() { "c" => 0, "d" => 2, "e" => 4, "f" => 5, "g" => 7, "a" => 9, _ => 11 };
        let accidental = match &m[2] { "#" => 1, "b" => -1, _ => 0 };
        let octave = m[3].parse::<i32>().map_err(|error| error.to_string())?;
        let hz = 440.0 * 2f64.powf(f64::from(12 * (octave + 1) + step + accidental - 69) / 12.0);
        Ok(Answer::new(format!("{} Hz", format_result(hz)), "Frequency", true))
    });
    capture!(r"(?i)^(.+?)\s+(?:to|in|as)\s+(.+)$", m => {
        if m[1].split(|ch: char| !ch.is_ascii_alphabetic()).any(is_currency_code)
            && is_incomplete_currency(&m[2])
        {
            return Err("Finish entering the target currency.".into());
        }
        if matches!((&m[1], &m[2]), ("BTC", "SATS")) {
            return Ok(Answer::new("100000000 SATS".into(), "Conversion", true));
        }
        if matches!((&m[1], &m[2]), ("SATS", "BTC")) {
            return Ok(Answer::new("0.00000001 BTC".into(), "Conversion", true));
        }
        if matches!(&m[2], "BTC" | "SATS") {
            if let Some(amount) = m[1].strip_suffix(" BTC").filter(|_| &m[2] == "SATS") {
                return engine.math(&format!("({amount}) * 1e8"), "Conversion").map(|mut answer| {
                    answer.display.push_str(" SATS"); answer.copy.clone_from(&answer.display); answer.chain = Some(answer.copy.clone()); answer
                });
            }
            if let Some(amount) = m[1].strip_suffix(" SATS").filter(|_| &m[2] == "BTC") {
                return engine.math(&format!("({amount}) / 1e8"), "Conversion").map(|mut answer| {
                    answer.display.push_str(" BTC"); answer.copy.clone_from(&answer.display); answer.chain = Some(answer.copy.clone()); answer
                });
            }
        }
        if (&m[2] == "l/100km" || m[1].ends_with("l/100km") || &m[2] == "min/km" || m[1].ends_with("min/km"))
            && let Ok(answer) = reciprocal(engine, &m[1], &m[2]) {
            return Ok(engine.describe_reciprocal(&m[1], &m[2], answer));
        }
        let rewritten = if is_currency_code(&m[2]) {
            let source = pattern!(r"(?i)\bpounds?\b").replace_all(&m[1], "GBP");
            format!("{source} to {}", &m[2])
        } else if pattern!(r"(?i)^pounds?$").is_match(&m[2])
            && m[1].split_ascii_whitespace().any(is_currency_code) {
            format!("{} to GBP", &m[1])
        } else {
            text.replacen(&format!(" {} ", if text.contains(" as ") { "as" } else if text.contains(" to ") { "to" } else { "in" }), " to ", 1)
        };
        engine.math(&rewritten, "Conversion")
    });
    capture!(r"^([+-]?\d+(?:\.\d+)?)(?:\s*([a-zA-Z°µ]+))?\s*([+-])\s*(\d+(?:\.\d+)?)(?:\s*([a-zA-Z°µ]+))?$", m => {
        let a = m.get(2).map(|unit| unit.as_str());
        let b = m.get(5).map(|unit| unit.as_str());
        if let Some(unit) = b.or(a) {
            if a != b && a.is_some_and(|u| u.starts_with('°')) && b.is_some_and(|u| u.starts_with('°')) {
                return Err("Temperature scales are incompatible for addition or subtraction".into());
            }
            let left = a.unwrap_or(unit);
            let right = b.unwrap_or(unit);
            if left == right && left.starts_with('°') {
                let mut answer = engine.math(&format!("{} {} {}", &m[1], &m[3], &m[4]), "Temperature")?;
                answer.display.push_str(&format!(" {unit}"));
                answer.copy.clone_from(&answer.display);
                answer.chain = Some(answer.copy.clone());
                return Ok(answer);
            }
            return engine.math(&format!("({} {left} {} {} {right}) to {unit}", &m[1], &m[3], &m[4]), "Result");
        }
        engine.math(text, "Result")
    });
    None
}

fn is_prime(n: u64) -> bool {
    // Deterministic Miller–Rabin bases for unsigned 64-bit integers.
    if n < 2 || n.is_multiple_of(2) {
        return n == 2;
    }
    let mut odd = n - 1;
    let shifts = odd.trailing_zeros();
    odd >>= shifts;
    let modulus = u128::from(n);
    [2_u64, 325, 9375, 28178, 450775, 9780504, 1795265022]
        .into_iter()
        .all(|base| {
            let mut current = u128::from(base % n);
            if current == 0 {
                return true;
            }
            let mut power = odd;
            let mut residue = 1;
            while power != 0 {
                if power & 1 != 0 {
                    residue = residue * current % modulus;
                }
                current = current * current % modulus;
                power >>= 1;
            }
            if residue == 1 {
                return true;
            }
            for _ in 0..shifts {
                if residue == modulus - 1 {
                    return true;
                }
                residue = residue * residue % modulus;
            }
            false
        })
}

fn cooking(engine: &Engine<'_>, input: &str) -> Option<Result<Answer, String>> {
    // US cup weights in grams, following USDA household-measure weights.
    const GRAMS_PER_CUP: &[(&str, f64)] = &[
        ("all purpose flour", 125.0),
        ("all-purpose flour", 125.0),
        ("flour", 125.0),
        ("bread flour", 127.0),
        ("whole wheat flour", 120.0),
        ("cake flour", 114.0),
        ("almond flour", 96.0),
        ("cornstarch", 128.0),
        ("sugar", 200.0),
        ("granulated sugar", 200.0),
        ("brown sugar", 220.0),
        ("powdered sugar", 120.0),
        ("confectioners sugar", 120.0),
        ("butter", 227.0),
        ("ghee", 205.0),
        ("olive oil", 216.0),
        ("vegetable oil", 218.0),
        ("coconut oil", 218.0),
        ("honey", 339.0),
        ("maple syrup", 315.0),
        ("molasses", 337.0),
        ("milk", 244.0),
        ("water", 236.5882365),
        ("heavy cream", 238.0),
        ("yogurt", 245.0),
        ("sour cream", 230.0),
        ("buttermilk", 245.0),
        ("white rice", 185.0),
        ("brown rice", 190.0),
        ("rice", 185.0),
        ("oats", 81.0),
        ("rolled oats", 81.0),
        ("salt", 292.0),
        ("cocoa powder", 86.0),
        ("cocoa", 86.0),
        ("baking powder", 230.4),
        ("baking soda", 220.8),
        ("peanut butter", 258.0),
        ("chocolate chips", 168.0),
        ("breadcrumbs", 108.0),
        ("quinoa", 170.0),
        ("raisins", 145.0),
    ];
    let input = input.to_ascii_lowercase();
    if let Some(name) = input.strip_prefix("density of ") {
        let weight = GRAMS_PER_CUP
            .iter()
            .find(|(ingredient, _)| name == *ingredient)?
            .1;
        return Some(Ok(Answer::new(
            format!("{} g/cm³", format_result(weight / 236.5882365)),
            "Density",
            true,
        )));
    }
    let parts = pattern!(r"^(.+?) (?:to|in|as) (.+)$").captures(&input)?;
    let (amount, target) = (&parts[1], &parts[2]);
    let (amount, weight) = GRAMS_PER_CUP
        .iter()
        .filter_map(|(name, weight)| {
            let amount = amount.strip_suffix(name)?.strip_suffix(' ')?;
            Some((amount.trim_end_matches(" of"), weight, name.len()))
        })
        .max_by_key(|(_, _, length)| *length)
        .map(|(amount, weight, _)| (amount, weight))?;
    Some((|| {
        let (result, base, output_base, density) =
            if let Ok(cups) = magnitude(engine, &format!("({amount}) to cup")) {
                (cups * weight, "cup", "g", *weight)
            } else {
                let grams = magnitude(engine, &format!("({amount}) to g"))?;
                (grams / weight, "g", "cup", 1.0 / weight)
            };
        let answer = engine.math(&format!("{result} {output_base} to {target}"), "Cooking")?;
        let mut answer = engine.describe_pair(amount, target, answer);
        if let Some(conversion) = &mut answer.conversion
            && let Ok(source_factor) =
                magnitude(engine, &format!("1 ({}) to {base}", conversion.source_unit))
            && let Ok(target_factor) = magnitude(engine, &format!("1 {output_base} to {target}"))
        {
            conversion.rates = super::conversion::linear_rates(
                &conversion.source_unit,
                &conversion.target_unit,
                source_factor * density * target_factor,
            );
        }
        Ok(answer)
    })())
}

pub(super) fn reciprocal(engine: &Engine<'_>, input: &str, target: &str) -> Result<Answer, String> {
    let (amount, suffix) = match target {
        "l/100km" => (
            100.0 / magnitude(engine, &format!("({input}) to km/l"))?,
            "L/100km",
        ),
        "min/km" => (
            1.0 / magnitude(engine, &format!("({input}) to km/min"))?,
            "min/km",
        ),
        _ if input.ends_with("l/100km") => {
            let amount = input.trim_end_matches("l/100km").trim();
            return engine.math(
                &format!("(100 / ({amount})) km/l to {target}"),
                "Conversion",
            );
        }
        _ if input.ends_with("min/km") => {
            return engine.math(&format!("(1 / ({input})) to {target}"), "Conversion");
        }
        _ => return Err("Incompatible reciprocal units".into()),
    };
    if !amount.is_finite() {
        return Err("division by zero".into());
    }
    Ok(Answer::new(
        format!("{} {suffix}", format_result(amount)),
        "Conversion",
        true,
    ))
}

fn magnitude(engine: &Engine<'_>, expression: &str) -> Result<f64, String> {
    let answer = engine.math(&format!("({expression}) to 16 sf"), "Result")?;
    let text = answer
        .display
        .split_whitespace()
        .next()
        .unwrap_or("")
        .replace(',', "");
    text.parse().map_err(|_| "Expected a numeric result".into())
}

fn round_step(
    engine: &Engine<'_>,
    expression: &str,
    step: &str,
    direction: &str,
) -> Result<Answer, String> {
    let value = engine.math(expression, "Rounded")?;
    let (number, unit) = value
        .display
        .split_once(' ')
        .unwrap_or((&value.display, ""));
    let increment = magnitude(engine, step)?;
    if increment <= 0.0 {
        return Err("Rounding increment must be positive".into());
    }
    let value: f64 = number.parse().map_err(|_| "Expected a number to round")?;
    let steps = value / increment;
    let count = match direction {
        "ceil" => steps.ceil(),
        "floor" => steps.floor(),
        _ => steps.round(),
    };
    engine.math(&format!("{} {unit}", count * increment), "Rounded")
}

fn number(engine: &Engine<'_>, expression: &str) -> Result<f64, String> {
    magnitude(engine, expression)
}

fn percent(engine: &Engine<'_>, expression: &str, label: &'static str) -> Result<Answer, String> {
    let value = number(engine, expression)? * 100.0;
    Ok(Answer::new(
        format!("{}%", format_result(value)),
        label,
        false,
    ))
}

pub(super) fn mixed_units(
    engine: &Engine<'_>,
    input: &str,
    a: &str,
    b: &str,
) -> Result<Answer, String> {
    let ratio = magnitude(engine, &format!("1 {a} to {b}"))?;
    if !ratio.is_finite() || ratio == 0.0 {
        return Err("Incompatible units".into());
    }
    let (large, small) = if ratio.abs() >= 1.0 { (a, b) } else { (b, a) };
    let amount = magnitude(engine, &format!("({input}) to {large}"))?;
    let whole = amount.trunc();
    let remainder = magnitude(engine, &format!("{} {large} to {small}", amount - whole))?;
    let a = engine
        .math(&format!("{whole} {large}"), "Conversion")?
        .display;
    let b = engine
        .math(&format!("{remainder} {small}"), "Conversion")?
        .display;
    let answer = Answer::new(format!("{a} {b}"), "Conversion", true);
    let mut answer = engine.describe_pair(input, large, answer);
    if let Some(conversion) = &mut answer.conversion {
        conversion.target_unit = format!("{large} + {small}");
    }
    Ok(answer)
}

fn duration(engine: &Engine<'_>, expression: &str, style: &str) -> Result<Answer, String> {
    let value = magnitude(engine, &format!("({expression}) to seconds"))?;
    let sign = if value < 0.0 { "-" } else { "" };
    let mut rest = value.abs();
    if matches!(style, "hms" | "laptime") {
        let hours = (rest / 3600.0).floor() as u64;
        let minutes = (rest / 60.0).floor() as u64 % 60;
        let seconds = format_result(rest % 60.0);
        let result = if style == "hms" {
            format!("{sign}{hours}h {minutes}m {seconds}s")
        } else {
            format!(
                "{sign}{hours:02}:{minutes:02}:{}{seconds}",
                if rest % 60.0 < 10.0 { "0" } else { "" }
            )
        };
        return Ok(Answer::new(result, "Duration", false));
    }
    let mut parts = Vec::new();
    for (scale, unit) in [
        (604800.0, "week"),
        (86400.0, "day"),
        (3600.0, "hr"),
        (60.0, "min"),
    ] {
        let whole = (rest / scale).floor();
        if whole > 0.0 {
            parts.push(format!("{whole} {unit}"));
            rest -= whole * scale;
        }
    }
    if rest > 1e-8 || parts.is_empty() {
        parts.push(format!("{} s", format_result(rest)));
    }
    Ok(Answer::new(
        format!("{sign}{}", parts.join(" ")),
        "Duration",
        true,
    ))
}

fn statistics(engine: &Engine<'_>, text: &str) -> Option<Result<Answer, String>> {
    let m = pattern!(r"(?i)^(sum|avg|mean|average|median|min|max|smaller|larger|count|standard deviation|stddev|midpoint|gcd|gcf|lcm|lowest common multiple)(?: of | between |\()(.*?)(?:\))?$").captures(text)?;
    let operation = m[1].to_ascii_lowercase();
    let list: Vec<_> = pattern!(r"(?i),|;| and ")
        .split(&m[2])
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .collect();
    Some((|| {
        if list.is_empty() {
            return Err("Enter at least one value".into());
        }
        let label = match operation.as_str() {
            "sum" => "Sum",
            "median" => "Median",
            "count" => "Count",
            "standard deviation" | "stddev" => "Standard Deviation",
            "gcd" | "gcf" => "Greatest Common Divisor",
            "lcm" | "lowest common multiple" => "Least Common Multiple",
            "max" | "larger" => "Maximum",
            "min" | "smaller" => "Minimum",
            _ => "Average",
        };
        if operation == "count" {
            return Ok(Answer::new(list.len().to_string(), label, true));
        }
        let first = engine.math(list[0], label)?;
        let unit = first.display.split_once(' ').map_or("", |(_, unit)| unit);
        let mut values = list
            .iter()
            .map(|item| {
                if unit.is_empty() {
                    number(engine, item)
                } else {
                    magnitude(engine, &format!("({item}) to {unit}"))
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        values.sort_by(f64::total_cmp);
        let count = values.len();
        let sum = values.iter().sum::<f64>();
        let mean = sum / count as f64;
        let result = match operation.as_str() {
            "sum" => sum,
            "max" | "larger" => values[count - 1],
            "min" | "smaller" => values[0],
            "median" => (values[(count - 1) / 2] + values[count / 2]) / 2.0,
            "standard deviation" | "stddev" if count > 1 => (values
                .iter()
                .map(|value| (value - mean).powi(2))
                .sum::<f64>()
                / (count - 1) as f64)
                .sqrt(),
            "standard deviation" | "stddev" => {
                return Err("Standard deviation needs two values".into());
            }
            "gcd" | "gcf" | "lcm" | "lowest common multiple" => {
                if values.iter().any(|v| v.fract() != 0.0 || v.abs() > 9e15) {
                    return Err("Expected whole numbers".into());
                }
                let gcd = |mut a: u64, mut b: u64| {
                    while b != 0 {
                        (a, b) = (b, a % b);
                    }
                    a
                };
                let mut result = values[0].abs() as u64;
                for value in &values[1..] {
                    let value = value.abs() as u64;
                    let divisor = gcd(result, value);
                    result = if matches!(operation.as_str(), "gcd" | "gcf") {
                        divisor
                    } else {
                        result
                            .checked_div(divisor)
                            .unwrap_or(0)
                            .checked_mul(value)
                            .ok_or("Result is too large")?
                    };
                }
                result as f64
            }
            _ => mean,
        };
        Ok(Answer::new(
            format!("{} {unit}", format_result(result))
                .trim_end()
                .into(),
            label,
            true,
        ))
    })())
}

fn finance(engine: &Engine<'_>, text: &str) -> Option<Result<Answer, String>> {
    if let Some(m) = pattern!(
        r"(?i)^(annual return on )?(.+?) invested (.+?) returned(?: after ([\d.]+) years?)?$"
    )
    .captures(text)
    {
        return Some((|| {
            let factor = number(engine, &format!("({}) / ({})", &m[3], &m[2]))?;
            let exponent = if m.get(1).is_some() {
                1.0 / m
                    .get(4)
                    .ok_or("Enter the number of years")?
                    .as_str()
                    .parse::<f64>()
                    .map_err(|_| "Invalid duration")?
            } else {
                1.0
            };
            finite_answer(100.0 * (factor.powf(exponent) - 1.0), "%", "Return", false)
        })());
    }
    if let Some(m) =
        pattern!(r"(?i)^investment required for (.+?)/\s*years? at ([\d.]+)%$").captures(text)
    {
        return Some(engine.math(
            &format!("({}) / ({} / 100)", &m[1], &m[2]),
            "Required Investment",
        ));
    }
    if let Some(m) = pattern!(r"(?i)^(.+?) after (.+?) at ([\d.]+)(%)?\s*(decay )?every ([a-z]+)$")
        .captures(text)
    {
        return Some((|| {
            let periods = magnitude(engine, &format!("({}) to {}", &m[2], &m[6]))?;
            let rate = m[3].parse::<f64>().map_err(|_| "Invalid growth rate")?;
            let rate = if m.get(5).is_some() { -rate } else { rate };
            if m.get(4).is_some() {
                let factor = (1.0 + rate / 100.0).powf(periods);
                return engine.math(&format!("({}) * {factor}", &m[1]), "Growth");
            }
            engine.math(&format!("({}) + ({})", &m[1], rate * periods), "Growth")
        })());
    }
    if let Some(m) =
        pattern!(r"(?i)^time from (.+?) to (.+?) at ([\d.]+)(%)?\s*(decay )?every ([a-z]+)$")
            .captures(text)
    {
        return Some((|| {
            let start = number(engine, &m[1])?;
            let end = number(engine, &m[2])?;
            let rate = m[3].parse::<f64>().map_err(|_| "Invalid growth rate")?;
            let rate = if m.get(5).is_some() { -rate } else { rate };
            let periods = if m.get(4).is_some() {
                (end / start).ln() / (rate / 100.0).ln_1p()
            } else {
                (end - start) / rate
            };
            finite_answer(periods, &format!(" {}", &m[6]), "Elapsed Time", true)
        })());
    }
    if let Some(m) =
        pattern!(r"(?i)^growth every ([a-z]+) from (.+?) to (.+?) over (.+)$").captures(text)
    {
        return Some((|| {
            let periods = magnitude(engine, &format!("({}) to {}", &m[4], &m[1]))?;
            let ratio = number(engine, &format!("({}) / ({})", &m[3], &m[2]))?;
            finite_answer(
                (ratio.powf(1.0 / periods) - 1.0) * 100.0,
                "%",
                "Growth Rate",
                false,
            )
        })());
    }
    let m = pattern!(r"(?i)^(?:(interest on|present value of|monthly payment on|annual payment on|total payment on|total interest on|monthly interest on) )?(.+?) (?:after|for|over) ([\d.]+) years? at ([\d.]+)%\s*(?:compounding (monthly|quarterly|daily))?$").captures(text)
        .or_else(|| pattern!(r"(?i)^(?:(interest on|present value of|monthly payment on|annual payment on|total payment on|total interest on|monthly interest on) )?(.+?) at ([\d.]+)%\s*for ([\d.]+) years?(?: compounding (monthly|quarterly|daily))?$").captures(text))?;
    Some((|| {
        let mode = m.get(1).map_or("", |part| part.as_str());
        let (years, rate) = if text.contains(" years at ") || text.contains(" year at ") {
            (&m[3], &m[4])
        } else {
            (&m[4], &m[3])
        };
        let years: f64 = years.parse().map_err(|_| "Expected a duration")?;
        let rate: f64 = rate.parse::<f64>().map_err(|_| "Expected a rate")? / 100.0;
        let periods = match m.get(5).map(|part| part.as_str()) {
            Some("monthly") => 12.0,
            Some("quarterly") => 4.0,
            Some("daily") => 365.0,
            _ => 1.0,
        };
        let growth = (1.0 + rate / periods).powf(years * periods);
        let months = 12.0 * years;
        let monthly = rate / 12.0;
        let installment = if monthly == 0.0 {
            1.0 / months
        } else {
            monthly / (1.0 - (1.0 + monthly).powf(-months))
        };
        let (factor, label) = match mode {
            "interest on" => (growth - 1.0, "Interest"),
            "present value of" => (1.0 / growth, "Present Value"),
            "monthly payment on" => (installment, "Monthly Payment"),
            "annual payment on" => (installment * 12.0, "Annual Payment"),
            "total payment on" => (installment * months, "Total Payment"),
            "total interest on" => (installment * months - 1.0, "Total Interest"),
            "monthly interest on" => (installment - 1.0 / months, "Monthly Interest"),
            _ => (growth, "Future Value"),
        };
        engine.math(&format!("({}) * {factor}", &m[2]), label)
    })())
}

fn finite_answer(
    value: f64,
    suffix: &str,
    label: &'static str,
    chainable: bool,
) -> Result<Answer, String> {
    if !value.is_finite() {
        return Err("This expression has no finite result".into());
    }
    Ok(Answer::new(
        format!("{}{suffix}", format_result(value)),
        label,
        chainable,
    ))
}
