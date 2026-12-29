use super::{Answer, Engine, format_result};
use mendeleev::Element;

const CONSTANTS: &[(&str, &str)] = &[
    ("speed of light", "299792458 m/s"),
    ("speed of sound", "343 m/s"),
    ("standard gravity", "9.80665 m/s^2"),
    ("gravitational constant", "6.67430e-11 m^3/(kg s^2)"),
    ("planck constant", "6.62607015e-34 J s"),
    ("boltzmann constant", "1.380649e-23 J/K"),
    ("avogadro constant", "6.02214076e23 / mol"),
    ("elementary charge", "1.602176634e-19 ampere second"),
    ("electron mass", "9.1093837139e-31 kg"),
    ("proton mass", "1.67262192595e-27 kg"),
    ("neutron mass", "1.67492750056e-27 kg"),
    ("astronomical unit", "149597870700 m"),
];

pub(super) fn recognizes(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    text.starts_with("molar mass") || CONSTANTS.iter().any(|(name, _)| text.starts_with(name))
}

pub(super) fn evaluate(engine: &Engine<'_>, query: &str) -> Option<Result<Answer, String>> {
    let input = query.trim_end_matches('?');
    let lower = input.to_ascii_lowercase();
    let skip = ["what is ", "calculate ", "compute "]
        .into_iter()
        .find(|prefix| lower.starts_with(prefix))
        .map_or(0, str::len);
    let input = &input[skip..];
    let lower = &lower[skip..];
    for (name, expression) in CONSTANTS {
        let Some(target) = lower.strip_prefix(name) else {
            continue;
        };
        if target.is_empty() {
            return Some(Ok(Answer::new((*expression).into(), "Constant", true)));
        }
        if let Some(unit) = target
            .strip_prefix(" in ")
            .or_else(|| target.strip_prefix(" to "))
        {
            return Some(
                engine
                    .math(&format!("({expression}) to {unit}"), "Conversion")
                    .map(|answer| engine.describe_pair(expression, unit, answer)),
            );
        }
    }
    let formula = if let Some(prefix) = ["molar mass of ", "molar mass "]
        .into_iter()
        .find(|prefix| lower.starts_with(prefix))
    {
        &input[prefix.len()..]
    } else if input.bytes().any(|ch| ch.is_ascii_digit())
        && input.starts_with(|ch: char| ch.is_ascii_uppercase())
    {
        input
    } else {
        return None;
    };
    let mut atoms = formula.as_bytes();
    let mass = group_mass(&mut atoms, false, 0)?;
    if !atoms.is_empty() || mass <= 0.0 {
        return None;
    }
    Some(Ok(Answer::new(
        format!("{} g/mol", format_result(mass)),
        "Molar Mass",
        true,
    )))
}

fn group_mass(input: &mut &[u8], group: bool, depth: u8) -> Option<f64> {
    if depth > 8 {
        return None;
    }
    let mut mass = 0.0;
    while let Some((&head, rest)) = input.split_first() {
        *input = rest;
        let part = match head {
            b')' if group && mass > 0.0 => return Some(mass),
            b'(' => group_mass(input, true, depth + 1)?,
            b'A'..=b'Z' => {
                let mut bytes = [head, 0];
                let mut len = 1;
                if let Some((&low @ b'a'..=b'z', rest)) = input.split_first() {
                    bytes[1] = low;
                    len += 1;
                    *input = rest;
                }
                let symbol = std::str::from_utf8(&bytes[..len]).ok()?;
                let element = Element::iter().find(|element| element.symbol() == symbol)?;
                f64::from(element.atomic_weight())
            }
            _ => return None,
        };
        let length = input.iter().take_while(|ch| ch.is_ascii_digit()).count();
        if length > 5 {
            return None;
        }
        let (digits, rest) = input.split_at(length);
        *input = rest;
        let count: u32 = if length == 0 {
            1
        } else {
            std::str::from_utf8(digits).ok()?.parse().ok()?
        };
        if count == 0 {
            return None;
        }
        mass += part * f64::from(count);
    }
    (!group).then_some(mass)
}
