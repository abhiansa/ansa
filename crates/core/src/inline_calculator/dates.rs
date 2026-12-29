use super::{Answer, LazyLock, Regex, format_result};
use icu_calendar::{
    Date as CalendarDate,
    cal::{Hijri, Iso},
    types::Month,
};
use jiff::civil::{Date, Time, Weekday};
use jiff::tz::{Offset, TimeZone};
use jiff::{SignedDuration, Span, Timestamp, Zoned};

macro_rules! pattern {
    ($value:literal) => {{
        static PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new($value).unwrap());
        &*PATTERN
    }};
}

/// Both faces project the same instant; a drag changes only that instant.
#[derive(Debug, Clone)]
pub struct TimeComparison {
    instant: Timestamp,
    zones: [TimeZone; 2],
}

pub struct TimeFace {
    pub city: String,
    pub abbreviation: String,
    pub date: String,
    pub time: String,
    pub period: String,
    pub minute: u16,
}

impl TimeComparison {
    pub fn for_query(query: &str) -> Option<Self> {
        Self::parse(query, &Zoned::now())
    }

    fn parse(query: &str, now: &Zoned) -> Option<Self> {
        let text = query
            .trim()
            .trim_start_matches('=')
            .trim()
            .trim_end_matches('?')
            .to_lowercase();
        let text = text.strip_prefix("what is the ").unwrap_or(&text);
        let text = text
            .strip_prefix("what time is it in ")
            .or_else(|| text.strip_prefix("local time in "))
            .map_or_else(|| text.to_owned(), |city| format!("time in {city}"));
        let pair = |instant, source, target| {
            Some(Self {
                instant,
                zones: [source, target],
            })
        };
        if let Some(m) = pattern!(r"^(.+?) time (?:to|in) (.+)$").captures(&text) {
            return pair(now.timestamp(), zone(&m[1])?, zone(&m[2])?);
        }
        if let Some(rest) = text.strip_prefix("time in ") {
            if let Some(m) = pattern!(r"^(.+?) when it's (.+?) in (.+)$").captures(rest) {
                let source = zone(&m[3])?;
                let (at, _) = point(&m[2], &now.with_time_zone(source.clone()))?;
                return pair(at.timestamp(), source, zone(&m[1])?);
            }
            if let Some(target) = zone(rest) {
                return pair(now.timestamp(), now.time_zone().clone(), target);
            }
            if let Some((city, extra)) = rest.rsplit_once(" + ") {
                let at = shift(now, extra, 1, true)?;
                return pair(at.timestamp(), now.time_zone().clone(), zone(city)?);
            }
            if let Some((extra, city)) = rest.split_once(" in ") {
                let at = shift(now, extra, 1, true)?;
                return pair(at.timestamp(), now.time_zone().clone(), zone(city)?);
            }
        }
        let (source, target) = text
            .split_once(" in ")
            .or_else(|| text.split_once(" to "))?;
        let (target, extra) = target
            .rsplit_once(" + ")
            .map_or((target, None), |(city, extra)| (city, Some(extra)));
        let target = zone(target)?;
        if let Some(source) = zone(source) {
            return pair(now.timestamp(), source, target);
        }
        let (local, at) = zoned_point(source, now)?;
        let at = if let Some(extra) = extra {
            shift(&at, extra, 1, true)?
        } else {
            at
        };
        pair(at.timestamp(), local.time_zone().clone(), target)
    }

    pub fn face(&self, index: usize) -> TimeFace {
        let tz = &self.zones[index];
        let at = self.instant.to_zoned(tz.clone());
        let city = tz
            .iana_name()
            .and_then(|name| name.rsplit('/').next())
            .map(|name| name.replace('_', " "))
            .unwrap_or_else(|| at.strftime("UTC%:z").to_string());
        TimeFace {
            city,
            abbreviation: at.strftime("%Z").to_string(),
            date: at.strftime("%-d %b").to_string().to_uppercase(),
            time: at.strftime("%-I:%M").to_string(),
            period: at.strftime("%p").to_string(),
            minute: at.hour() as u16 * 60 + at.minute() as u16,
        }
    }

    pub fn set_minute(&mut self, index: usize, minute: u16) {
        let tz = &self.zones[index];
        let current = self.instant.to_zoned(tz.clone());
        let minute = minute.min(1439);
        let Ok(time) = Time::new((minute / 60) as i8, (minute % 60) as i8, 0, 0) else {
            return;
        };
        if let Ok(at) = current.date().to_datetime(time).to_zoned(tz.clone()) {
            self.instant = at.timestamp();
        }
    }

    pub fn copy_text(&self) -> String {
        let to = self.instant.to_zoned(self.zones[1].clone());
        to.strftime("%-I:%M %p %Z · %-d %b %Y").to_string()
    }

    pub fn offset_label(&self, index: usize) -> String {
        let [source, target] = self
            .zones
            .each_ref()
            .map(|zone| self.instant.to_zoned(zone.clone()).offset().seconds());
        let delta = if index == 0 {
            target - source
        } else {
            source - target
        };
        let minutes = delta.unsigned_abs() / 60;
        let sign = if delta < 0 {
            "−"
        } else if delta > 0 {
            "+"
        } else {
            ""
        };
        match (minutes / 60, minutes % 60) {
            (hours, 0) => format!("{sign}{hours} hr"),
            (0, minutes) => format!("{sign}{minutes} min"),
            (hours, minutes) => format!("{sign}{hours} hr {minutes} min"),
        }
    }
}

pub(super) fn evaluate(input: &str, now: &Zoned) -> Option<Answer> {
    let input = input.trim_end_matches('?');
    let input = input.strip_prefix("what is the ").unwrap_or(input);
    let rewritten = input
        .strip_prefix("what time is it in ")
        .or_else(|| input.strip_prefix("local time in "))
        .map(|city| format!("time in {city}"));
    let text = rewritten.as_deref().unwrap_or(input);
    let mut answer = evaluate_expression(text, now)?;
    if ["ramadan", "eid al-", "eid ul-", "eid-ul-"]
        .iter()
        .any(|word| text.contains(word))
    {
        answer.display.push_str(" (±1 day)");
    }
    Some(answer)
}

fn evaluate_expression(text: &str, now: &Zoned) -> Option<Answer> {
    // A short dotted date may appear after "until"; plain decimal arithmetic
    // remains arithmetic even when both operands could be day/month pairs.
    if pattern!(r"^[+-]?\d+(?:\.\d+)?(?:\s*[+-]\s*\d+(?:\.\d+)?)+$").is_match(text) {
        return None;
    }
    if matches!(
        text,
        "current timestamp" | "new timestamp" | "now to unix" | "now to unix ms"
    ) {
        let time = now.timestamp();
        let value = if text.ends_with(" ms") {
            time.as_millisecond()
        } else {
            time.as_second()
        };
        return Some(Answer::new(value.to_string(), "Unix Timestamp", true));
    }
    if text == "now to iso" {
        return Some(Answer::new(
            now.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
            "ISO 8601",
            false,
        ));
    }
    if let Some(m) = pattern!(r"^(?:unix )?(-?\d+) (unix(?: ms)?|to date)$")
        .captures(text)
        .or_else(|| pattern!(r"^unix (-?\d+) (ms|to date)$").captures(text))
        && (text.contains("unix") || m[1].len() >= 9)
    {
        let raw = m[1].parse().ok()?;
        let stamp = if m[2].ends_with("ms") || m[1].trim_start_matches('-').len() == 13 {
            Timestamp::from_millisecond(raw)
        } else {
            Timestamp::from_second(raw)
        }
        .ok()?;
        return Some(moment(&stamp.to_zoned(now.time_zone().clone()), true, true));
    }
    if let Some(m) = pattern!(r"^(time|date) in (.+?)(?: when it's (.+?) in (.+))?$").captures(text)
    {
        if let Some(tz) = zone(&m[2]) {
            let at = if let (Some(clock), Some(source)) = (m.get(3), m.get(4)) {
                let source = zone(source.as_str())?;
                let local = now.with_time_zone(source.clone());
                point(clock.as_str(), &local)?.0.with_time_zone(tz)
            } else {
                now.with_time_zone(tz)
            };
            return Some(moment(&at, &m[1] == "date", &m[1] == "time"));
        }
        if let Some((city, extra)) = m[2].rsplit_once(" + ") {
            let local = now.with_time_zone(zone(city)?);
            return Some(moment(&shift(&local, extra, 1, true)?, false, true));
        }
        if let Some((extra, city)) = m[2].split_once(" in ") {
            let local = now.with_time_zone(zone(city)?);
            return Some(moment(&shift(&local, extra, 1, true)?, false, true));
        }
    }
    if let Some(m) =
        pattern!(r"^(?:diff |time difference between )(.+?)(?: (?:&|and) (.+))?$").captures(text)
    {
        let first = now.with_time_zone(zone(&m[1])?);
        let second = if let Some(city) = m.get(2) {
            now.with_time_zone(zone(city.as_str())?)
        } else {
            now.clone()
        };
        let hours = f64::from(first.offset().seconds() - second.offset().seconds()) / 3600.0;
        return Some(Answer::new(
            format!("{} hr", format_result(hours)),
            "Time Difference",
            true,
        ));
    }
    if let Some((source, destinations)) = text.split_once(" in ")
        && !source.ends_with("days")
        && !source.ends_with("hours")
        && let Some(zones) = destinations
            .split(',')
            .map(|name| zone(name.trim()).map(|tz| (name.trim(), tz)))
            .collect::<Option<Vec<_>>>()
    {
        if let Some(range) = zoned_range(source, now, &zones) {
            return Some(range);
        }
        let (source, shift_by) = source
            .split_once(" + ")
            .map_or((source, None), |(left, right)| (left, Some(right)));
        let (local, first) = zoned_point(source, now)?;
        let first = if let Some(by) = shift_by {
            shift(&first, by, 1, true)?
        } else {
            first
        };
        let multiple = zones.len() > 1;
        let mut values = Vec::new();
        for (name, tz) in zones {
            let converted = first.with_time_zone(tz);
            let suffix = match converted.date().cmp(&local.date()) {
                std::cmp::Ordering::Greater => " (tomorrow)",
                std::cmp::Ordering::Less => " (yesterday)",
                _ => "",
            };
            let prefix = if multiple {
                format!("{name}: ")
            } else {
                String::new()
            };
            values.push(format!("{prefix}{}{suffix}", clock(&converted)));
        }
        return Some(Answer::new(values.join(" · "), "Time Zone", false));
    }
    if let Some(m) = pattern!(r"^(.*?)\s*(till|until|since)\s+(.+)$").captures(text) {
        let since = &m[2] == "since";
        let unit = if m[1].trim().is_empty() {
            "days"
        } else {
            m[1].trim()
        };
        let (mut target, has_time) = point(&m[3], now)?;
        if has_time && time(&m[3]).is_some() {
            if since && target > *now {
                target = target.checked_sub(Span::new().days(1)).ok()?;
            }
            if !since && target < *now {
                target = target.checked_add(Span::new().days(1)).ok()?;
            }
        } else if let Some(date) = holiday(&m[3], now.year()) {
            let year = now.year()
                + if since && date > now.date() {
                    -1
                } else if !since && date < now.date() {
                    1
                } else {
                    0
                };
            target = holiday(&m[3], year)?
                .to_zoned(now.time_zone().clone())
                .ok()?;
        } else if recurring_date(&m[3]) {
            let days = civil_days(now.date(), target.date());
            if (since && days > 0) || (!since && days < 0) {
                target = target
                    .checked_add(Span::new().years(if since { -1 } else { 1 }))
                    .ok()?;
            }
        }
        return if since {
            difference(&target, now, unit, false)
        } else {
            difference(now, &target, unit, false)
        };
    }
    if let Some(m) =
        pattern!(r"^(?:(whole )?([a-z ]+?) between |(halfway) between )(.+?) and (.+)$")
            .captures(text)
    {
        let (start, _) = point(&m[4], now)?;
        let (end, _) = point(&m[5], now)?;
        if m.get(3).is_some() {
            let halfway = start
                .checked_add(end.timestamp().duration_since(start.timestamp()) / 2)
                .ok()?;
            return Some(moment(&halfway, true, halfway.time() != Time::MIN));
        }
        return difference(&start, &end, &m[2], m.get(1).is_some());
    }
    if let Some(m) = pattern!(r"^(?:from )?(.+?) (to|through|-) (.+?)(?: (?:in|to) (seconds?|minutes?|hours?|days?|workdays|weekdays|weeks?))?$").captures(text)
        .or_else(|| pattern!(r"^(\d{1,2}(?::\d{2})?\s*[ap]m)\s*(-)\s*(\d{1,2}(?::\d{2})?\s*[ap]m)$").captures(text))
        && let (Some((start, a)), Some((mut end, b))) = (point(&m[1], now), point(&m[3], now))
    {
        let subtract = &m[2] == "-" && text.contains(" - ");
        let unit = m.get(4).map_or(if a || b { "hours" } else { "days" }, |unit| unit.as_str());
        if !subtract && a && b && end < start && time(&m[1]).is_some() && time(&m[3]).is_some() {
            end = end.checked_add(Span::new().days(1)).ok()?;
        }
        if &m[2] == "through" { end = end.checked_add(Span::new().days(1)).ok()?; }
        return if subtract { difference(&end, &start, unit, false) } else { difference(&start, &end, unit, false) };
    }
    if let Some(m) =
        pattern!(r"^(weekday|week number|week of month|day of year|day of the month)(?: on (.+))?$")
            .captures(text)
    {
        let at = if let Some(target) = m.get(2) {
            point(target.as_str(), now)?.0
        } else {
            now.clone()
        };
        let value = match &m[1] {
            "weekday" => at.strftime("%A").to_string(),
            "week number" => at.date().iso_week_date().week().to_string(),
            "week of month" => ((at.day() - 1) / 7 + 1).to_string(),
            "day of the month" => at.day().to_string(),
            _ => at.day_of_year().to_string(),
        };
        return Some(Answer::new(value, "Calendar", false));
    }
    if let Some(m) =
        pattern!(r"^(days|weeks|hours|workdays|weekdays)( left)? in (.+)$").captures(text)
        && let Some((start, end)) = period(&m[3], now)
    {
        let start = if m.get(2).is_some() {
            if &m[1] == "hours" {
                now.clone()
            } else {
                now.tomorrow().ok()?.start_of_day().ok()?
            }
        } else {
            start
        };
        return difference(&start, &end, &m[1], false);
    }
    if let Some(date) = text.strip_prefix("age ") {
        let birth = point(date, now)?.0;
        let age = now.year()
            - birth.year()
            - i16::from((now.month(), now.day()) < (birth.month(), birth.day()));
        return (age >= 0).then(|| Answer::new(format!("{age} yr"), "Age", false));
    }
    if let Some(m) = pattern!(r"^(.+?) (from|after|before) (.+)$").captures(text) {
        let (start, timed) = point(&m[3], now)?;
        let result = shift(&start, &m[1], if &m[2] == "before" { -1 } else { 1 }, timed)?;
        return Some(moment(
            &result,
            !timed || result.date() != now.date(),
            timed || result.time() != Time::MIN,
        ));
    }
    if let Some(m) = pattern!(r"^(?:in (.+)|(.+) ago)$").captures(text) {
        let (part, sign) = if let Some(part) = m.get(1) {
            (part.as_str(), 1)
        } else {
            (&m[2], -1)
        };
        let timed = part
            .split(' ')
            .next_back()
            .is_some_and(|unit| matches!(unit, "h" | "hours" | "minutes" | "seconds" | "min"));
        return Some(moment(&shift(now, part, sign, timed)?, true, timed));
    }
    if let Some(m) = pattern!(r"^(.+?) ([+-]) (.+)$").captures(text) {
        let (mut result, timed) = point(&m[1], now)?;
        let shifts = pattern!(r"([+-])\s*([^+-]+)");
        let tail = format!("{} {}", &m[2], &m[3]);
        for part in shifts.captures_iter(&tail) {
            result = shift(
                &result,
                part[2].trim(),
                if &part[1] == "-" { -1 } else { 1 },
                timed,
            )?;
        }
        return Some(moment(
            &result,
            !timed || result.date() != now.date(),
            timed || result.time() != Time::MIN,
        ));
    }
    if matches!(text, "now" | "time") {
        return Some(moment(now, text == "now", true));
    }
    if pattern!(r"^[+-]?\d+\.\d+$").is_match(text) {
        return None;
    }
    if !text.contains(' ')
        && !text.contains(['.', '/', '-', ':'])
        && !matches!(text, "today" | "tomorrow" | "yesterday")
    {
        return None;
    }
    if let Some((date, timed)) = point(text, now) {
        return Some(moment(&date, !timed || time(text).is_none(), timed));
    }
    let (local, date) = zoned_point(text, now)?;
    Some(moment(
        &date.with_time_zone(now.time_zone().clone()),
        date.date() != local.date(),
        true,
    ))
}

fn point(text: &str, now: &Zoned) -> Option<(Zoned, bool)> {
    let text = text.trim();
    if text == "now" {
        return Some((now.clone(), true));
    }
    if let Ok(timestamp) = text.to_ascii_uppercase().parse::<Timestamp>() {
        return Some((timestamp.to_zoned(now.time_zone().clone()), true));
    }
    if let Some(clock) = time(text) {
        return Some((
            now.date()
                .to_datetime(clock)
                .to_zoned(now.time_zone().clone())
                .ok()?,
            true,
        ));
    }
    if let Some((date, clock)) = text.rsplit_once(" at ").or_else(|| text.rsplit_once(' '))
        && let Some(clock) = time(clock)
        && let Some(date) = date_at(date, now.date())
    {
        return Some((
            date.to_datetime(clock)
                .to_zoned(now.time_zone().clone())
                .ok()?,
            true,
        ));
    }
    Some((
        date_at(text, now.date())?
            .to_zoned(now.time_zone().clone())
            .ok()?,
        false,
    ))
}

fn zoned_point(text: &str, now: &Zoned) -> Option<(Zoned, Zoned)> {
    for (offset, _) in text.match_indices(' ') {
        if let Some(tz) = zone(text[offset + 1..].trim()) {
            let local = now.with_time_zone(tz);
            if let Some((at, true)) = point(&text[..offset], &local) {
                return Some((local, at));
            }
        }
    }
    let (at, true) = point(text, now)? else {
        return None;
    };
    Some((now.clone(), at))
}

fn zoned_range(source: &str, now: &Zoned, zones: &[(&str, TimeZone)]) -> Option<Answer> {
    let (first, end) = source.split_once('-')?;
    let (local, mut end) = zoned_point(end.trim(), now)?;
    let (start, true) = point(first.trim(), &local)? else {
        return None;
    };
    if end < start {
        end = end.checked_add(Span::new().days(1)).ok()?;
    }
    let values: Vec<_> = zones
        .iter()
        .map(|(name, tz)| {
            let a = start.with_time_zone(tz.clone());
            let b = end.with_time_zone(tz.clone());
            let rollover = if a.date() != b.date() {
                " (+1 day)"
            } else {
                ""
            };
            let prefix = if zones.len() > 1 {
                format!("{name}: ")
            } else {
                String::new()
            };
            format!("{prefix}{} – {}{rollover}", clock(&a), clock(&b))
        })
        .collect();
    Some(Answer::new(values.join(" · "), "Time Zone", false))
}

fn time(text: &str) -> Option<Time> {
    match text {
        "noon" | "midday" => return Time::new(12, 0, 0, 0).ok(),
        "midnight" => return Some(Time::MIN),
        _ => {}
    }
    let m = pattern!(r"^(\d{1,2})(?::(\d{2})(?::(\d{2}))?)?\s*([ap]\.?m\.?)?$").captures(text)?;
    let mut hour: i8 = m[1].parse().ok()?;
    let minutes = m.get(2).and_then(|m| m.as_str().parse().ok());
    if let Some(period) = m.get(4) {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour %= 12;
        if period.as_str().starts_with('p') {
            hour += 12;
        }
    } else if minutes.is_none() {
        return None;
    }
    Time::new(
        hour,
        minutes.unwrap_or(0),
        m.get(3).and_then(|m| m.as_str().parse().ok()).unwrap_or(0),
        0,
    )
    .ok()
}

fn date_at(text: &str, today: Date) -> Option<Date> {
    match text {
        "today" => return Some(today),
        "tomorrow" => return today.tomorrow().ok(),
        "yesterday" => return today.yesterday().ok(),
        _ => {}
    }
    if let Ok(date) = text.parse::<Date>() {
        return Some(date);
    }
    if let Some((mode, name)) = text.split_once(' ') {
        if let Some(day) = weekday(name) {
            let current = i64::from(today.weekday().to_monday_zero_offset());
            let relative = i64::from(day.to_monday_zero_offset()) - current;
            let days = match mode {
                "next" => relative
                    .rem_euclid(7)
                    .max(if relative == 0 { 7 } else { 1 }),
                "last" | "previous" => {
                    -((-relative)
                        .rem_euclid(7)
                        .max(if relative == 0 { 7 } else { 1 }))
                }
                "this" => relative,
                _ => return None,
            };
            return today.checked_add(Span::new().days(days)).ok();
        }
        if matches!(name, "week" | "month" | "year") {
            let n = match mode {
                "next" => 1,
                "last" | "previous" => -1,
                "this" => 0,
                _ => return None,
            };
            let span = match name {
                "week" => Span::new().weeks(n),
                "month" => Span::new().months(n),
                _ => Span::new().years(n),
            };
            return today.checked_add(span).ok();
        }
    }
    if let Some(m) = pattern!(r"^([a-z]+) in (\d+) weeks?$").captures(text) {
        let weeks = m[2].parse::<i64>().ok()?;
        let day = weekday(&m[1])?;
        let delta = i64::from(day.to_monday_zero_offset())
            - i64::from(today.weekday().to_monday_zero_offset());
        return today
            .checked_add(Span::new().days(weeks.checked_mul(7)?.checked_add(delta)?))
            .ok();
    }
    if let Some((kind, target)) = text.split_once(" of ")
        && matches!(kind, "start" | "end")
    {
        let local = today.to_zoned(TimeZone::UTC).ok()?;
        let (start, end) = period(target, &local)?;
        return if kind == "start" {
            Some(start.date())
        } else {
            end.date().yesterday().ok()
        };
    }
    let trailing_year = text
        .rsplit_once(' ')
        .and_then(|(name, year)| Some((name, year.parse::<i16>().ok()?)));
    if let Some((name, year)) = trailing_year
        && year >= 1000
        && let Some(date) = holiday(name, year)
    {
        return Some(date);
    }
    if let Some(date) = holiday(text, today.year()) {
        return Some(date);
    }
    if let Some(m) = pattern!(r"^(\d{1,2})([./])(\d{1,2})(?:[./](\d{2}|\d{4}))?\.?$").captures(text)
    {
        if &m[2] == "/" && m.get(4).is_none() {
            return None;
        }
        let a = m[1].parse().ok()?;
        let b = m[3].parse().ok()?;
        let (month, day) = if &m[2] == "/" { (a, b) } else { (b, a) };
        return calendar_date(
            today,
            month,
            day,
            m.get(4).and_then(|m| m.as_str().parse().ok()),
        );
    }
    let m = pattern!(r"^(?:(\d{1,2})(?:st|nd|rd|th|\.?)\s*(?:of )?([a-z]+)|([a-z]+) (\d{1,2})(?:st|nd|rd|th)?)(?:[ ,]+(\d{2}|\d{4}))?$").captures(text)?;
    let (month, day) = if let Some(day) = m.get(1) {
        (month(&m[2])?, day.as_str().parse().ok()?)
    } else {
        (month(&m[3])?, m[4].parse().ok()?)
    };
    calendar_date(
        today,
        month,
        day,
        m.get(5).and_then(|m| m.as_str().parse().ok()),
    )
}

fn calendar_date(today: Date, month: i8, day: i8, year: Option<i16>) -> Option<Date> {
    if let Some(year) = year {
        let year = if year <= 68 {
            2000 + year
        } else if year <= 99 {
            1900 + year
        } else {
            year
        };
        return Date::new(year, month, day).ok();
    }
    (-1..=1)
        .filter_map(|delta| Date::new(today.year().checked_add(delta)?, month, day).ok())
        .min_by_key(|date| (civil_days(today, *date)).abs())
}

fn recurring_date(text: &str) -> bool {
    pattern!(r"^\d{1,2}\.\d{1,2}\.?$").is_match(text)
        || pattern!(
            r"^(?:\d{1,2}(?:st|nd|rd|th|\.)?\s*(?:of )?([a-z]+)|([a-z]+) \d{1,2}(?:st|nd|rd|th)?)$"
        )
        .captures(text)
        .and_then(|parts| parts.get(1).or_else(|| parts.get(2)))
        .is_some_and(|name| month(name.as_str()).is_some())
}

fn month(name: &str) -> Option<i8> {
    [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ]
    .iter()
    .position(|value| {
        *value == name || &value[..3] == name || (*value == "september" && name == "sept")
    })
    .map(|index| index as i8 + 1)
}

fn weekday(name: &str) -> Option<Weekday> {
    match name {
        "monday" | "mon" => Some(Weekday::Monday),
        "tuesday" | "tue" => Some(Weekday::Tuesday),
        "wednesday" | "wed" => Some(Weekday::Wednesday),
        "thursday" | "thu" => Some(Weekday::Thursday),
        "friday" | "fri" => Some(Weekday::Friday),
        "saturday" | "sat" => Some(Weekday::Saturday),
        "sunday" | "sun" => Some(Weekday::Sunday),
        _ => None,
    }
}

fn period(text: &str, now: &Zoned) -> Option<(Zoned, Zoned)> {
    let text = text.strip_prefix("the ").unwrap_or(text);
    let (offset, name) = if let Some(name) = text.strip_prefix("next ") {
        (1, name)
    } else if let Some(name) = text.strip_prefix("last ") {
        (-1, name)
    } else {
        (0, text.strip_prefix("this ").unwrap_or(text))
    };
    let (start, span) =
        match name {
            "today" | "day" => (now.date(), Span::new().days(1)),
            "year" => (
                Date::new(now.year() + offset, 1, 1).ok()?,
                Span::new().years(1),
            ),
            "month" => (
                Date::new(now.year(), now.month(), 1)
                    .ok()?
                    .checked_add(Span::new().months(offset))
                    .ok()?,
                Span::new().months(1),
            ),
            "week" => (
                now.date()
                    .checked_add(Span::new().days(
                        i64::from(offset) * 7 - i64::from(now.weekday().to_monday_zero_offset()),
                    ))
                    .ok()?,
                Span::new().weeks(1),
            ),
            name if name.len() == 4 && name.bytes().all(|ch| ch.is_ascii_digit()) => (
                Date::new(name.parse().ok()?, 1, 1).ok()?,
                Span::new().years(1),
            ),
            other => {
                let (name, year) = other
                    .split_once(' ')
                    .map_or((other, None), |(name, year)| (name, year.parse().ok()));
                (
                    Date::new(year.unwrap_or(now.year()), month(name)?, 1).ok()?,
                    Span::new().months(1),
                )
            }
        };
    let tz = now.time_zone();
    let end = start.checked_add(span).ok()?.to_zoned(tz.clone()).ok()?;
    Some((start.to_zoned(tz.clone()).ok()?, end))
}

fn shift(start: &Zoned, input: &str, sign: i64, timed: bool) -> Option<Zoned> {
    let m = pattern!(r"^(\d+(?:\.\d+)?)\s*([a-z ]*)$").captures(input.trim())?;
    let amount = m[1].parse::<f64>().ok()? * sign as f64;
    if amount.abs() > 1e7 {
        return None;
    }
    let unit = if m[2].is_empty() {
        if timed { "hours" } else { "days" }
    } else {
        &m[2]
    };
    let units = match unit {
        "weekday" | "weekdays" | "business day" | "business days" | "working days" | "workdays"
        | "work days" => {
            if amount.fract() != 0.0 {
                return None;
            }
            let mut target = start.clone();
            let mut remaining = amount.abs() as i64;
            let direction = amount.signum() as i64;
            while remaining > 0 {
                target = target.checked_add(Span::new().days(direction)).ok()?;
                if !weekend(target.date()) {
                    remaining -= 1;
                }
                if remaining >= 5 && !weekend(target.date()) {
                    target = target
                        .checked_add(Span::new().weeks(direction * (remaining / 5)))
                        .ok()?;
                    remaining %= 5;
                }
            }
            return Some(target);
        }
        "day" | "days" | "d" if amount.fract() == 0.0 => {
            Span::new().try_days(amount as i64).ok()?
        }
        "week" | "weeks" if amount.fract() == 0.0 => Span::new().try_weeks(amount as i64).ok()?,
        "month" | "months" | "mo" if amount.fract() == 0.0 => {
            Span::new().try_months(amount as i64).ok()?
        }
        "year" | "years" | "yr" if amount.fract() == 0.0 => {
            Span::new().try_years(amount as i64).ok()?
        }
        unit => {
            return start
                .checked_add(SignedDuration::from_secs_f64(amount * seconds(unit)?))
                .ok();
        }
    };
    start.checked_add(units).ok()
}

fn seconds(unit: &str) -> Option<f64> {
    Some(match unit {
        "second" | "seconds" | "s" | "sec" => 1.0,
        "minute" | "minutes" | "min" | "mins" => 60.0,
        "hour" | "hours" | "hr" | "hrs" | "h" => 3600.0,
        "day" | "days" | "d" => 86400.0,
        "week" | "weeks" => 604800.0,
        _ => return None,
    })
}

fn weekend(date: Date) -> bool {
    matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday)
}

fn civil_days(start: Date, end: Date) -> i64 {
    i64::from(
        start
            .until(end)
            .expect("difference of two valid dates")
            .get_days(),
    )
}

fn difference(start: &Zoned, end: &Zoned, unit: &str, whole: bool) -> Option<Answer> {
    let dias = civil_days(start.date(), end.date());
    let value = match unit {
        "workdays" | "business days" | "weekdays" | "working days" | "work days" => {
            let (mut current, days) = if dias < 0 {
                (end.date(), -dias)
            } else {
                (start.date(), dias)
            };
            let mut count = days / 7 * 5;
            for _ in 0..days % 7 {
                if !weekend(current) {
                    count += 1;
                }
                current = current.tomorrow().ok()?;
            }
            (count * if dias < 0 { -1 } else { 1 }) as f64
        }
        "day" | "days" => dias as f64,
        "week" | "weeks" => dias as f64 / 7.0,
        other => {
            end.timestamp()
                .duration_since(start.timestamp())
                .as_secs_f64()
                / seconds(other)?
        }
    };
    Some(Answer::new(
        format!(
            "{} {unit}",
            format_result(if whole { value.trunc() } else { value })
        ),
        "Time Span",
        true,
    ))
}

fn holiday(name: &str, year: i16) -> Option<Date> {
    let (month, day) = match name {
        "chinese new year" | "lunar new year" => {
            let date = CalendarDate::try_new_chinese_traditional(i32::from(year), Month::new(1), 1)
                .ok()?;
            return iso_date(date.to_calendar(Iso));
        }
        "hanukkah" | "start of hanukkah" | "end of hanukkah" => {
            // Kislev 25 is the first candle, lit the previous civil evening.
            let first = iso_date(
                CalendarDate::try_new_hebrew_v2(i32::from(year) + 3761, Month::new(3), 25)
                    .ok()?
                    .to_calendar(Iso),
            )?;
            return first
                .checked_add(Span::new().days(if name.starts_with("end") { 7 } else { -1 }))
                .ok();
        }
        "ramadan" | "start of ramadan" | "end of ramadan" | "eid al-fitr" | "eid ul fitr"
        | "eid ul-fitr" | "eid al-adha" | "eid ul adha" | "eid-ul-azha" => {
            let calendar = Hijri::new_umm_al_qura();
            let first = CalendarDate::try_new_iso(i32::from(year), 1, 1)
                .ok()?
                .to_calendar(calendar)
                .year()
                .extended_year();
            let (month, day) = match name {
                "ramadan" | "start of ramadan" => (9, 1),
                "eid al-adha" | "eid ul adha" | "eid-ul-azha" => (12, 10),
                _ => (10, 1),
            };
            return (first..=first + 1).find_map(|candidate| {
                let date = iso_date(
                    CalendarDate::try_new_hijri_with_calendar(candidate, month, day, calendar)
                        .ok()?
                        .to_calendar(Iso),
                )?;
                let date = if name == "end of ramadan" {
                    date.yesterday().ok()?
                } else {
                    date
                };
                (date.year() == year).then_some(date)
            });
        }
        "christmas" | "xmas" => (12, 25),
        "christmas eve" => (12, 24),
        "boxing day" => (12, 26),
        "new year's day" | "new year" => (1, 1),
        "new year's eve" | "nye" => (12, 31),
        "halloween" => (10, 31),
        "valentine's day" => (2, 14),
        "orthodox christmas" => (1, 7),
        "easter" | "good friday" | "easter monday" => {
            let y = i32::from(year);
            let a = y.rem_euclid(19);
            let b = y / 100;
            let c = y % 100;
            let d = b / 4;
            let e = b % 4;
            let f = (b + 8) / 25;
            let g = (b - f + 1) / 3;
            let h = (19 * a + b - d - g + 15).rem_euclid(30);
            let l = (32 + 2 * e + 2 * (c / 4) - h - c % 4).rem_euclid(7);
            let m = (a + 11 * h + 22 * l) / 451;
            let key = h + l - 7 * m + 114;
            let easter = Date::new(year, (key / 31) as i8, (key % 31 + 1) as i8).ok()?;
            return easter
                .checked_add(Span::new().days(match name {
                    "good friday" => -2,
                    "easter monday" => 1,
                    _ => 0,
                }))
                .ok();
        }
        "orthodox easter" => {
            let y = i32::from(year);
            let d = (19 * (y % 19) + 15).rem_euclid(30);
            let e = (2 * (y % 4) + 4 * (y % 7) - d + 34).rem_euclid(7);
            let key = d + e + 114;
            let julian = Date::new(year, (key / 31) as i8, (1 + key % 31) as i8).ok()?;
            return julian
                .checked_add(Span::new().days(y / 100 - y / 400 - 2))
                .ok();
        }
        _ => return None,
    };
    Date::new(year, month, day).ok()
}

fn iso_date(date: CalendarDate<Iso>) -> Option<Date> {
    Date::new(
        date.year().extended_year().try_into().ok()?,
        date.month().number().try_into().ok()?,
        date.day_of_month().0.try_into().ok()?,
    )
    .ok()
}

fn zone(input: &str) -> Option<TimeZone> {
    let input = input.trim();
    let name = match input {
        "utc" | "gmt" => return Some(TimeZone::UTC),
        "ldn" | "lhr" | "uk" | "bst" => "Europe/London",
        "cet" | "cest" | "cdg" => "Europe/Paris",
        "est" | "edt" | "et" | "nyc" | "new york" | "jfk" => "America/New_York",
        "pst" | "pdt" | "pt" | "sf" | "sfo" | "lax" | "san francisco" => "America/Los_Angeles",
        "cst" | "cdt" | "ct" | "ord" => "America/Chicago",
        "mst" | "mdt" | "mt" | "den" => "America/Denver",
        "jst" | "nrt" | "hnd" => "Asia/Tokyo",
        "ist" | "del" | "mumbai" | "bangalore" | "bengaluru" => "Asia/Kolkata",
        "kst" | "icn" => "Asia/Seoul",
        "hkt" | "hkg" => "Asia/Hong_Kong",
        "sgt" | "sin" => "Asia/Singapore",
        "syd" => "Australia/Sydney",
        "aest" | "aedt" => "Australia/Sydney",
        "nzst" | "nzdt" => "Pacific/Auckland",
        "zürich" | "basel" => "Europe/Zurich",
        "salzburg" => "Europe/Vienna",
        "são paulo" => "America/Sao_Paulo",
        "delhi" => "Asia/Kolkata",
        _ => {
            if let Some(offset) = input
                .strip_prefix("utc")
                .or_else(|| input.strip_prefix("gmt"))
                && let Some(m) = pattern!(r"^([+-])(\d{1,2})(?::?(\d{2}))?$").captures(offset)
            {
                let hours = m[2].parse::<i32>().ok()?;
                let minutes = m
                    .get(3)
                    .and_then(|part| part.as_str().parse::<i32>().ok())
                    .unwrap_or(0);
                if hours > 23 || minutes > 59 {
                    return None;
                }
                let sign = if &m[1] == "-" { -1 } else { 1 };
                return Offset::from_seconds(sign * (hours * 3600 + minutes * 60))
                    .ok()
                    .map(Offset::to_time_zone);
            }
            let database = jiff::tz::db();
            let input = input.replace(' ', "_");
            let found = database.available().find(|name| {
                let name = name.as_str();
                name.eq_ignore_ascii_case(&input)
                    || name
                        .rsplit('/')
                        .next()
                        .is_some_and(|city| city.eq_ignore_ascii_case(&input))
            })?;
            return database.get(found.as_str()).ok();
        }
    };
    TimeZone::get(name).ok()
}

fn clock(at: &Zoned) -> String {
    at.strftime("%-I:%M %p").to_string()
}

fn moment(at: &Zoned, date: bool, time: bool) -> Answer {
    let day = || at.strftime("%A, %-d %B %Y").to_string();
    let value = match (date, time) {
        (true, true) => format!("{} · {}", day(), clock(at)),
        (false, true) => clock(at),
        _ => day(),
    };
    Answer::new(value, if time { "Time" } else { "Date" }, false)
}
