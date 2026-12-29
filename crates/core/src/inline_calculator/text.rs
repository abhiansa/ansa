use super::{Answer, LazyLock, Regex};
use unicode_segmentation::UnicodeSegmentation;

pub(super) fn evaluate(input: &str) -> Option<Answer> {
    if !input.contains('"') {
        return None;
    }
    static TRANSFORM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)^"([^"]*)" (?:in|to|as) (uppercase|lowercase|title case|sentence case|reversed|trimmed)$"#).unwrap()
    });
    static MEASURE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)^(length|word count|line count|reverse|trim|uppercase|lowercase) of "([^"]*)"$"#,
        )
        .unwrap()
    });
    static SLICE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)^(first|last) (\d+) (characters?|words?) of "([^"]*)"$"#).unwrap()
    });
    let input = input.trim_end_matches('?');
    if let Some(parts) = TRANSFORM.captures(input) {
        return transform(&parts[2], &parts[1]);
    }
    if let Some(parts) = MEASURE.captures(input) {
        let value = &parts[2];
        let (count, label) = match parts[1].to_ascii_lowercase().as_str() {
            "length" => (value.graphemes(true).count(), "Characters"),
            "word count" => (value.unicode_words().count(), "Words"),
            "line count" => (
                if value.is_empty() {
                    0
                } else {
                    value.lines().count()
                },
                "Lines",
            ),
            other => return transform(other, value),
        };
        return Some(Answer::new(count.to_string(), label, true));
    }
    let parts = SLICE.captures(input)?;
    let count = parts[2].parse::<usize>().ok()?;
    let words = parts[3].starts_with("word");
    let value = &parts[4];
    let units: Vec<_> = if words {
        value.unicode_words().collect()
    } else {
        value.graphemes(true).collect()
    };
    let count = count.min(units.len());
    let selected = if parts[1].eq_ignore_ascii_case("first") {
        &units[..count]
    } else {
        &units[units.len() - count..]
    };
    Some(Answer::new(
        selected.join(if words { " " } else { "" }),
        "Text",
        false,
    ))
}

fn transform(operation: &str, text: &str) -> Option<Answer> {
    let output = match operation.to_ascii_lowercase().as_str() {
        "uppercase" => text.to_uppercase(),
        "lowercase" => text.to_lowercase(),
        "reverse" | "reversed" => text.graphemes(true).rev().collect(),
        "trim" | "trimmed" => text.trim().to_owned(),
        "sentence case" => uppercase_initial(&text.to_lowercase()),
        "title case" => text
            .split_word_bounds()
            .map(|part| uppercase_initial(&part.to_lowercase()))
            .collect(),
        _ => return None,
    };
    Some(Answer::new(output, "Text", false))
}

fn uppercase_initial(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(ch) => ch.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}
