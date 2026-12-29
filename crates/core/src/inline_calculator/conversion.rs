use super::{Answer, Engine, LazyLock, Regex, format_result, phrases};

/// Presentation data for comparing a conversion's two sides. The relationship
/// is evaluated separately so it never depends on the rounded answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Conversion {
    pub source: String,
    pub source_unit: String,
    pub target_unit: String,
    pub rates: [Option<String>; 2],
}

impl Engine<'_> {
    pub(super) fn describe_conversion(&self, expression: &str, answer: Answer) -> Answer {
        if answer.conversion.is_some()
            || !matches!(
                answer.label,
                "Conversion"
                    | "Cooking"
                    | "Pitch"
                    | "Frequency"
                    | "Duration"
                    | "Angle"
                    | "Scientific Notation"
                    | "Fraction"
                    | "Multiplier"
                    | "Base Conversion"
            )
        {
            return answer;
        }
        // The last connector also covers expressions such as `5 in in cm`.
        static CONNECTOR: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)\s+(?:to|in|as|->)").unwrap());
        let Some(connector) = CONNECTOR
            .find_iter(expression)
            .filter(|part| {
                expression[part.end()..].starts_with(char::is_whitespace)
                    && !expression[..part.start()]
                        .chars()
                        .fold(0_i32, |depth, ch| match ch {
                            '(' => depth + 1,
                            ')' => depth - 1,
                            _ => depth,
                        })
                        .is_positive()
            })
            .last()
        else {
            return answer;
        };
        self.describe_pair(
            expression[..connector.start()].trim(),
            expression[connector.end()..].trim(),
            answer,
        )
    }

    pub(super) fn describe_pair(&self, source: &str, target: &str, mut answer: Answer) -> Answer {
        let evaluated = self
            .math_inner(source, "Source", false)
            .ok()
            .map(|value| value.display);
        let source_value = evaluated
            .as_deref()
            .filter(|value| quantity_parts(value).is_some())
            .unwrap_or(source);
        let source_unit = quantity_parts(source_value)
            .map(|(_, unit)| unit)
            .filter(|unit| !unit.is_empty())
            .unwrap_or("Input");
        let output_unit = quantity_parts(&answer.display)
            .map(|(_, unit)| unit)
            .filter(|unit| {
                !unit.is_empty()
                    && !unit
                        .split_whitespace()
                        .any(|part| part.parse::<f64>().is_ok())
            })
            .unwrap_or(target);
        let rates = match answer.label {
            "Conversion" if source_unit != "Input" && !output_unit.is_empty() => self
                .conversion_relation(source_unit, target, output_unit)
                .unwrap_or_default(),
            "Pitch" | "Frequency" => [Some("A4 = 440 Hz".into()), Some("440 Hz = A4".into())],
            "Angle" => [Some("1° = 60′".into()), Some("1′ = 60″".into())],
            "Duration" => [Some("1 hr = 60 min".into()), Some("1 min = 60 s".into())],
            _ => [None, None],
        };
        answer.conversion = Some(Box::new(Conversion {
            source: source_value.to_owned(),
            source_unit: source_unit.to_owned(),
            target_unit: if matches!(answer.label, "Conversion" | "Cooking") {
                output_unit.to_owned()
            } else {
                target.to_owned()
            },
            rates,
        }));
        answer
    }

    fn conversion_relation(
        &self,
        source: &str,
        target: &str,
        output: &str,
    ) -> Option<[Option<String>; 2]> {
        let target = target
            .split_once(" and ")
            .or_else(|| target.split_once(" & "))
            .map_or(target, |(unit, _)| unit.trim());
        let (target, density) = target
            .split_once(" at ")
            .map_or((target, None), |(unit, density)| {
                (unit.trim(), Some(density))
            });
        let known = match (source, target) {
            ("BTC", "SATS") => Some(100_000_000.0),
            ("SATS", "BTC") => Some(0.000_000_01),
            _ => None,
        };
        let probe = |value| {
            let amount = if let Some(density) = density {
                let operator = if target.eq_ignore_ascii_case("px") {
                    '*'
                } else {
                    '/'
                };
                format!("{value} ({source}) {operator} ({density})")
            } else {
                format!("{value} ({source})")
            };
            let expression = format!("(({amount}) to {target}) to 16 sf");
            let answer = self
                .math_inner(&expression, "Conversion factor", false)
                .ok()?;
            let (number, unit) = quantity_parts(&answer.display)?;
            Some((number, unit.to_owned()))
        };
        let (one, unit) = if let Some(value) = known {
            (value, output.to_owned())
        } else {
            probe(1)?
        };
        if is_temperature(source)
            && is_temperature(target)
            && let Some((zero, _)) = probe(0)
            && zero.abs() > 1e-9
        {
            let scale = one - zero;
            return Some([
                Some(affine(&unit, source, scale, zero)),
                Some(affine(source, &unit, 1.0 / scale, -zero / scale)),
            ]);
        }
        Some(linear_rates(source, &unit, one))
    }

    pub(super) fn describe_reciprocal(&self, source: &str, target: &str, answer: Answer) -> Answer {
        let normalized = |unit: &str| unit.replace(" / ", "/").to_ascii_lowercase();
        let mut answer = self.describe_pair(source, target, answer);
        if let Some(conversion) = &mut answer.conversion {
            if source.ends_with("l/100km") {
                conversion.source = source.to_owned();
                conversion.source_unit = "L/100km".into();
            }
            conversion.rates = [None, None];
            let source = normalized(&conversion.source_unit);
            let target = normalized(&conversion.target_unit);
            if let Ok(result) = phrases::reciprocal(self, &format!("1 {source}"), &target) {
                conversion.rates[0] = Some(format!("1 {source} = {}", result.display));
            }
            if let Ok(result) = phrases::reciprocal(self, &format!("1 {target}"), &source) {
                conversion.rates[1] = Some(format!("1 {target} = {}", result.display));
            }
        }
        answer
    }
}

pub(super) fn linear_rates(source: &str, target: &str, factor: f64) -> [Option<String>; 2] {
    if !factor.is_finite() || factor == 0.0 {
        return [None, None];
    }
    [
        Some(format!("1 {source} = {} {target}", rate_number(factor))),
        Some(format!(
            "1 {target} = {} {source}",
            rate_number(1.0 / factor)
        )),
    ]
}

fn affine(output: &str, input: &str, scale: f64, offset: f64) -> String {
    let sign = if offset < 0.0 { "−" } else { "+" };
    format!(
        "{output} = {input} × {} {sign} {}",
        rate_number(scale),
        rate_number(offset.abs())
    )
}

fn quantity_parts(text: &str) -> Option<(f64, &str)> {
    let (number, unit) = text.split_once(' ').unwrap_or((text, ""));
    let number = number.replace(',', "").parse::<f64>().ok()?;
    number.is_finite().then_some((number, unit))
}

fn is_temperature(unit: &str) -> bool {
    matches!(
        unit.to_ascii_lowercase().as_str(),
        "c" | "f" | "k" | "°c" | "°f" | "celsius" | "fahrenheit" | "kelvin"
    )
}

fn rate_number(value: f64) -> String {
    format_result(format!("{value:.6e}").parse().unwrap_or(value))
}
