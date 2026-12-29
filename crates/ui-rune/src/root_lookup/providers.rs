use std::time::Duration;

use serde::Deserialize;
use zed_reqwest::blocking::{Client, RequestBuilder, Response};

use super::{Outcome, Query, Snapshot, StockProvider, yahoo_symbol};

pub(super) fn fetch(query: &Query, stock_provider: StockProvider, key: Option<&str>) -> Outcome {
    let key = key.map(str::trim).filter(|key| !key.is_empty());
    let client = Client::builder()
        .user_agent(concat!("Ansa/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(7))
        .redirect(zed_reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "Couldn't start the lookup.")?;
    match query {
        Query::Weather {
            place,
            fahrenheit,
            tomorrow,
        } => weather(&client, place, *fahrenheit, *tomorrow),
        Query::Flight(number) => flight(&client, number, key),
        Query::Stock(symbol) => match stock_provider {
            StockProvider::Yahoo => yahoo_stock(&client, symbol),
            StockProvider::Finnhub => finnhub_stock(&client, symbol, key),
        },
    }
}

fn json<T: serde::de::DeserializeOwned>(request: RequestBuilder) -> Result<T, &'static str> {
    let response = request
        .send()
        .map_err(|_| "Couldn't reach the data provider.")?;
    match response.status().as_u16() {
        200 => decode_json(response),
        401 | 403 => {
            Err("The provider rejected the API key or this request isn't included in your plan.")
        }
        429 => Err("The provider's request limit was reached. Try again later."),
        _ => Err("The data provider is temporarily unavailable."),
    }
}

fn decode_json<T: serde::de::DeserializeOwned>(response: Response) -> Result<T, &'static str> {
    serde_json::from_reader(std::io::Read::take(response, 256 * 1024))
        .map_err(|_| "The data provider returned an unreadable response.")
}

#[derive(Deserialize)]
struct Places {
    #[serde(default)]
    results: Vec<Place>,
}

#[derive(Deserialize)]
struct Place {
    name: String,
    country: Option<String>,
    admin1: Option<String>,
    latitude: f64,
    longitude: f64,
}

#[derive(Deserialize)]
struct Forecast {
    current: Conditions,
    daily: Days,
}

#[derive(Deserialize)]
struct Conditions {
    temperature_2m: f64,
    apparent_temperature: f64,
    relative_humidity_2m: u8,
    wind_speed_10m: f64,
    weather_code: u8,
}

#[derive(Deserialize)]
struct Days {
    time: Vec<String>,
    temperature_2m_max: Vec<Option<f64>>,
    temperature_2m_min: Vec<Option<f64>>,
    precipitation_probability_max: Vec<Option<u8>>,
    weather_code: Vec<Option<u8>>,
}

fn weather(client: &Client, place: &str, fahrenheit: bool, tomorrow: bool) -> Outcome {
    let places: Places = json(
        client
            .get("https://geocoding-api.open-meteo.com/v1/search")
            .query(&[("name", place), ("count", "1"), ("language", "en")]),
    )?;
    let place = places
        .results
        .into_iter()
        .next()
        .ok_or("Location not found. Try adding a country or region.")?;
    let unit = if fahrenheit { "°F" } else { "°C" };
    let forecast: Forecast = json(client.get("https://api.open-meteo.com/v1/forecast").query(&[
        ("latitude", place.latitude.to_string()),
        ("longitude", place.longitude.to_string()),
        ("temperature_unit", if fahrenheit { "fahrenheit" } else { "celsius" }.into()),
        ("wind_speed_unit", if fahrenheit { "mph" } else { "kmh" }.into()),
        ("timezone", "auto".into()),
        ("forecast_days", "2".into()),
        ("current", "temperature_2m,apparent_temperature,relative_humidity_2m,wind_speed_10m,weather_code".into()),
        ("daily", "temperature_2m_max,temperature_2m_min,precipitation_probability_max,weather_code".into()),
    ]))?;
    let day = usize::from(tomorrow);
    let high = forecast
        .daily
        .temperature_2m_max
        .get(day)
        .copied()
        .flatten();
    let low = forecast
        .daily
        .temperature_2m_min
        .get(day)
        .copied()
        .flatten();
    let rain = forecast
        .daily
        .precipitation_probability_max
        .get(day)
        .copied()
        .flatten();
    let temperature = |value: f64| format!("{value:.0}{unit}");
    let mut facts = Vec::new();
    if let (Some(high), Some(low)) = (high, low) {
        facts.push((
            "High / low".into(),
            format!("{} / {}", temperature(high), temperature(low)),
        ));
    }
    if let Some(rain) = rain {
        facts.push(("Rain chance".into(), format!("{rain}%")));
    }
    let (headline, subtitle) = if tomorrow {
        let code = forecast
            .daily
            .weather_code
            .get(day)
            .copied()
            .flatten()
            .ok_or("Tomorrow's forecast isn't available yet.")?;
        (
            condition(code).into(),
            format!(
                "Tomorrow · {}",
                forecast
                    .daily
                    .time
                    .get(day)
                    .map(String::as_str)
                    .unwrap_or_default()
            ),
        )
    } else {
        let current = forecast.current;
        facts.push((
            "Humidity".into(),
            format!("{}%", current.relative_humidity_2m),
        ));
        facts.push((
            "Wind".into(),
            format!(
                "{:.0} {}",
                current.wind_speed_10m,
                if fahrenheit { "mph" } else { "km/h" }
            ),
        ));
        (
            temperature(current.temperature_2m),
            format!(
                "{} · Feels like {}",
                condition(current.weather_code),
                temperature(current.apparent_temperature)
            ),
        )
    };
    let mut title = place.name;
    for part in [place.admin1, place.country].into_iter().flatten() {
        if !title.split(", ").any(|existing| existing == part) {
            title.push_str(", ");
            title.push_str(&part);
        }
    }
    Ok(Snapshot {
        title,
        headline,
        subtitle,
        facts,
        source: "Open-Meteo",
    })
}

fn condition(code: u8) -> &'static str {
    match code {
        0 => "Clear",
        1 => "Mostly clear",
        2 => "Partly cloudy",
        3 => "Overcast",
        45 | 48 => "Fog",
        51..=57 => "Drizzle",
        61..=67 | 80..=82 => "Rain",
        71..=77 | 85..=86 => "Snow",
        95..=99 => "Thunderstorms",
        _ => "Conditions unavailable",
    }
}

#[derive(Deserialize)]
struct YahooResponse {
    chart: YahooChart,
}

#[derive(Deserialize)]
struct YahooChart {
    result: Option<Vec<YahooResult>>,
}

#[derive(Deserialize)]
struct YahooResult {
    meta: YahooQuote,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct YahooQuote {
    symbol: String,
    short_name: Option<String>,
    currency: Option<String>,
    price_hint: Option<usize>,
    regular_market_price: Option<f64>,
    regular_market_time: Option<u64>,
    regular_market_day_high: Option<f64>,
    regular_market_day_low: Option<f64>,
    previous_close: Option<f64>,
    chart_previous_close: Option<f64>,
}

const YAHOO_NO_QUOTE: &str = "Yahoo Finance has no quote for this symbol.";

fn yahoo_stock(client: &Client, symbol: &str) -> Outcome {
    // yfinance uses this chart endpoint for price history. The one-day
    // intraday response includes the previous session close in metadata.
    let response = client
        .get(format!(
            "https://query2.finance.yahoo.com/v8/finance/chart/{}",
            yahoo_symbol(symbol)
        ))
        .query(&[
            ("range", "1d"),
            ("interval", "5m"),
            ("includePrePost", "false"),
        ])
        .send()
        .map_err(|_| "Couldn't reach Yahoo Finance.")?;
    let chart: YahooResponse = match response.status().as_u16() {
        200 => decode_json(response)?,
        404 => return Err(YAHOO_NO_QUOTE),
        429 => return Err("Yahoo Finance's request limit was reached. Try again later."),
        _ => return Err("Yahoo Finance is temporarily unavailable."),
    };
    chart
        .chart
        .result
        .and_then(|results| results.into_iter().next())
        .ok_or(YAHOO_NO_QUOTE)?
        .meta
        .snapshot()
}

impl YahooQuote {
    fn snapshot(self) -> Outcome {
        let price = self
            .regular_market_price
            .filter(|price| *price > 0.0)
            .ok_or(YAHOO_NO_QUOTE)?;
        let currency = self.currency.as_deref().ok_or(YAHOO_NO_QUOTE)?;
        let precision = self.price_hint.unwrap_or(2).min(6);
        let format_price = |price| format!("{price:.precision$} {currency}");
        let previous_close = self
            .previous_close
            .or(self.chart_previous_close)
            .filter(|close| *close > 0.0);
        let change = previous_close.map_or_else(
            || "Last reported quote".into(),
            |close| {
                format!(
                    "{:+.2}% vs. previous close",
                    (price - close) / close * 100.0
                )
            },
        );
        let subtitle = match self.regular_market_time.filter(|time| *time > 0) {
            Some(time) => format!("{change} · {}", reported_age(time)),
            None => change,
        };
        let title = match self
            .short_name
            .filter(|name| !name.is_empty() && name != &self.symbol)
        {
            Some(name) => format!("{} · {name}", self.symbol),
            None => self.symbol,
        };
        Ok(Snapshot {
            title,
            headline: format_price(price),
            subtitle,
            facts: [
                ("Day high", self.regular_market_day_high),
                ("Day low", self.regular_market_day_low),
                ("Previous close", previous_close),
            ]
            .into_iter()
            .filter_map(|(label, price)| {
                price
                    .filter(|price| *price > 0.0)
                    .map(|price| (label.into(), format_price(price)))
            })
            .collect(),
            source: "Yahoo Finance · Regular session",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yahoo_quote_keeps_exchange_currency_and_previous_session_close() {
        let quote: YahooQuote = serde_json::from_str(
            r#"{
                "symbol": "VOD.L", "shortName": "Vodafone", "currency": "GBp",
                "regularMarketPrice": 99.5, "previousClose": null, "chartPreviousClose": 100,
                "regularMarketDayHigh": 101, "regularMarketDayLow": null, "priceHint": 2
            }"#,
        )
        .unwrap();
        let snapshot = quote.snapshot().unwrap();
        assert_eq!(snapshot.headline, "99.50 GBp");
        assert_eq!(snapshot.subtitle, "-0.50% vs. previous close");
        assert_eq!(
            snapshot.facts,
            [
                ("Day high".into(), "101.00 GBp".into()),
                ("Previous close".into(), "100.00 GBp".into()),
            ]
        );
    }
}

#[derive(Deserialize)]
struct FinnhubQuote {
    c: f64,
    d: Option<f64>,
    dp: Option<f64>,
    h: f64,
    l: f64,
    pc: f64,
    t: u64,
}

fn finnhub_stock(client: &Client, symbol: &str, key: Option<&str>) -> Outcome {
    let key = key.ok_or(
        "Add a Finnhub key in Settings, or select Yahoo Finance for quotes without a key.",
    )?;
    let quote: FinnhubQuote = json(
        client
            .get("https://finnhub.io/api/v1/quote")
            .header("X-Finnhub-Token", key.trim())
            .query(&[("symbol", symbol)]),
    )?;
    if quote.c <= 0.0 || quote.t == 0 {
        return Err("No US stock quote was found for this symbol.");
    }
    let change = match (quote.d, quote.dp) {
        (Some(change), Some(percent)) => {
            format!("{change:+.2} ({percent:+.2}%) vs. previous close")
        }
        _ => "Last reported quote".into(),
    };
    let subtitle = format!("{change} · {}", reported_age(quote.t));
    Ok(Snapshot {
        title: symbol.into(),
        headline: format!("{:.2} USD", quote.c),
        subtitle,
        facts: [
            ("Day high", quote.h),
            ("Day low", quote.l),
            ("Previous close", quote.pc),
        ]
        .into_iter()
        .filter(|(_, price)| *price > 0.0)
        .map(|(label, price)| (label.into(), format!("{price:.2} USD")))
        .collect(),
        source: "Finnhub · US equities",
    })
}

fn reported_age(timestamp: u64) -> String {
    let age = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .saturating_sub(timestamp);
    match age {
        0..=59 => "Reported just now".into(),
        60..=3599 => format!("Reported {} min ago", age / 60),
        3600..=86399 => format!("Reported {} hr ago", age / 3600),
        _ => format!("Reported {} days ago", age / 86400),
    }
}

#[derive(Deserialize)]
struct FlightResponse {
    #[serde(default)]
    data: Vec<Flight>,
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Flight {
    flight_date: String,
    flight_status: String,
    departure: Airport,
    arrival: Airport,
    airline: Option<Airline>,
}

#[derive(Deserialize)]
struct Airline {
    name: Option<String>,
}

#[derive(Deserialize)]
struct Airport {
    iata: Option<String>,
    airport: Option<String>,
    scheduled: Option<String>,
    estimated: Option<String>,
    actual: Option<String>,
}

impl Airport {
    fn code(&self) -> &str {
        self.iata
            .as_deref()
            .or(self.airport.as_deref())
            .unwrap_or("—")
    }

    fn time(&self) -> Option<String> {
        let (time, kind) = if let Some(time) = &self.actual {
            (time, "actual")
        } else if let Some(time) = &self.estimated {
            (time, "estimated")
        } else {
            (self.scheduled.as_ref()?, "scheduled")
        };
        Some(format!("{} ({kind})", time.replace('T', " ")))
    }
}

fn flight(client: &Client, number: &str, key: Option<&str>) -> Outcome {
    let key = key.ok_or("Add an Aviationstack key in Settings for inline status, or press Enter to open FlightAware.")?;
    let response: FlightResponse = json(
        client
            .get("https://api.aviationstack.com/v1/flights")
            .query(&[
                ("access_key", key.trim()),
                ("flight_iata", number),
                ("limit", "10"),
            ]),
    )?;
    if response.error.is_some() {
        return Err("Aviationstack couldn't authorize or complete this flight lookup.");
    }
    let flight = response
        .data
        .into_iter()
        .max_by(|a, b| {
            let rank = |flight: &Flight| matches!(flight.flight_status.as_str(), "active");
            rank(a)
                .cmp(&rank(b))
                .then_with(|| a.flight_date.cmp(&b.flight_date))
        })
        .ok_or("No recent flight was found for this number.")?;
    let status = match flight.flight_status.as_str() {
        "active" => "In flight",
        "landed" => "Landed",
        "scheduled" => "Scheduled",
        "cancelled" => "Cancelled",
        "diverted" => "Diverted",
        "incident" => "Incident",
        _ => "Status unavailable",
    };
    let mut facts = Vec::new();
    if let Some(time) = flight.departure.time() {
        facts.push(("Departure".into(), time));
    }
    if let Some(time) = flight.arrival.time() {
        facts.push(("Arrival".into(), time));
    }
    let title = match flight.airline.and_then(|airline| airline.name) {
        Some(airline) => format!("{number} · {airline}"),
        None => number.into(),
    };
    Ok(Snapshot {
        title,
        headline: format!("{} → {}", flight.departure.code(), flight.arrival.code()),
        subtitle: format!("{status} · {}", flight.flight_date),
        facts,
        source: "Aviationstack",
    })
}
