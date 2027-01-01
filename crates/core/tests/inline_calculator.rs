use ansa_core::inline_calculator::{Options, ResultCard, TimeComparison, evaluate};

#[test]
fn conversions_supply_two_amounts_and_bidirectional_rates() {
    let options = Options {
        rates: Some(std::sync::Arc::new([("INR".into(), 0.0125)].into())),
        ..Options::default()
    };
    for (query, source, forward, reverse) in [
        (
            "247.53 USD to INR",
            "247.53 USD",
            "1 USD = 80 INR",
            "1 INR = 0.0125 USD",
        ),
        ("0 km to m", "0 km", "1 km = 1000 m", "1 m = 0.001 km"),
        ("24px", "24 px", "1 px = 0.0625 rem", "1 rem = 16 px"),
        (
            "1 cup of flour in grams",
            "1 cup",
            "1 cup = 125 grams",
            "1 grams = 0.008 cup",
        ),
        (
            "20 C to F",
            "20 °C",
            "°F = °C × 1.8 + 32",
            "°C = °F × 0.5555556 − 17.77778",
        ),
    ] {
        let result = evaluate(query, &options);
        let Some(ResultCard::Answer(answer)) = &result else {
            panic!("{query}: {result:?}")
        };
        let conversion = answer
            .conversion
            .as_ref()
            .unwrap_or_else(|| panic!("{query}: {result:?}"));
        assert_eq!(conversion.source, source, "{query}");
        assert_eq!(
            conversion.rates[0].as_deref(),
            Some(forward),
            "{query}: {result:?}"
        );
        assert_eq!(
            conversion.rates[1].as_deref(),
            Some(reverse),
            "{query}: {result:?}"
        );
    }
}

#[test]
fn natural_queries_do_not_capture_application_names() {
    for query in [
        "7-Zip",
        "1Password",
        "Project 42",
        "pi",
        "monday",
        "calculator",
        "try all",
    ] {
        assert_eq!(evaluate(query, &Options::default()), None, "{query}");
    }
}

#[test]
fn decimal_comma_disambiguates_list_separators_and_localizes_results() {
    let options = Options {
        decimal_comma: true,
        ..Options::default()
    };
    for (query, expected) in [
        ("2,3 + 1,5", "3,8"),
        ("1.234,5 + 1", "1.235,5"),
        ("max(2,5; 3)", "3"),
    ] {
        assert!(
            matches!(evaluate(query, &options), Some(ResultCard::Answer(answer)) if answer.display == expected)
        );
    }
    assert_eq!(evaluate("1,2,3", &options), None);
}

#[test]
fn fiat_and_crypto_quotes_share_the_same_currency_base() {
    use std::sync::Arc;

    assert!(matches!(evaluate("10 inr", &Options::default()),
        Some(ResultCard::Answer(answer)) if answer.display == "10.00 INR" && answer.conversion.is_none()));
    for query in ["10 inr to", "10 inr to u", "10 inr to us"] {
        assert_eq!(
            evaluate(query, &Options::default()),
            Some(ResultCard::CurrencyTargetNeeded)
        );
    }
    assert!(matches!(evaluate("10 inr to kg", &Options::default()),
        Some(ResultCard::Error(message)) if !message.contains("BASE_CURRENCY")));

    assert_eq!(
        evaluate("1 USD to EUR", &Options::default()),
        Some(ResultCard::RatesNeeded)
    );
    let opts = Options {
        rates: Some(Arc::new(
            [
                ("EUR".into(), 1.25),
                ("BTC".into(), 50_000.0),
                ("XNO".into(), 0.21),
            ]
            .into(),
        )),
        ..Options::default()
    };
    for (query, expected) in [
        ("10 USD to EUR", "8.00 EUR"),
        ("1 BTC to EUR", "40000.00 EUR"),
        ("100 XNO to EUR", "16.80 EUR"),
    ] {
        assert!(
            matches!(evaluate(query, &opts), Some(ResultCard::Answer(answer)) if answer.display.replace(',', "") == expected),
            "{query}: {:?}",
            evaluate(query, &opts)
        );
    }
}

#[test]
fn calculator_answers_representative_queries_inline() {
    let mut failures = Vec::new();
    for (query, expected) in [
        ("what is 20% of 50?", "10"),
        ("2+3+", "5"),
        ("$10 +", "10.00 USD"),
        ("10kg +", "10 kg"),
        ("4(2+3)", "20"),
        ("10kg + 500g to g", "10500"),
        ("1 cup to ml", "236.588"),
        ("1hr 30min", "1.5"),
        ("90km / 1h 30min to km/h", "60"),
        ("25% off $60", "45.00 USD"),
        ("average of 10, 20, 30", "20"),
        ("sum(1km, 500m)", "1.5"),
        ("1km == 1000m", "true"),
        ("1 BTC to SATS", "100000000"),
        ("145 min to timespan", "2 hr 25 min"),
        ("3000 px to inches at 300 ppi", "10"),
        ("440 hz to pitch", "A4"),
        ("$120 split 4", "30.00 USD"),
        ("#ff5733", "#FF5733"),
        ("weekday on 1 january 2030", "Tuesday"),
        ("10kg + 500g", "10500"),
        ("5kg + 5", "10 kg"),
        ("5/16\" in mm", "7.9375"),
        ("1 1/2 cups to ml", "354.88"),
        ("5'10\" in cm", "177.8"),
        ("how many feet in a mile", "5280"),
        ("2m * 3m * 4m to l", "24000"),
        ("cube root of -8m3", "-2"),
        ("1 microfarad * 1 kiloohm", "0.001"),
        ("1GB / 100mbps to s", "80"),
        ("12V / 6ohm", "2"),
        ("1500w * 2h to kwh", "3"),
        ("10 km/h to min/km", "6"),
        ("30 mpg to l/100km", "7.840"),
        ("1 cup of flour in grams", "125"),
        ("$2,000 after 5 years at 4%", "2433.31"),
        ("$50/hr for 3 hours", "150.00"),
        ("20% vat in 120", "20"),
        ("0xff", "255"),
        ("1 EUR + 1 EUR", "2.00 EUR"),
        ("24px", "1.5"),
        ("2.3 + 1.5", "3.8"),
        ("=2.3", "2.3"),
        ("255 to base 7", "513"),
        ("sqrt(25m2)", "5 m"),
        ("10kg+20%", "12 kg"),
        ("6 min/km to km/h", "10"),
        ("density of honey", "1.432"),
        ("round 47 to nearest 5", "45"),
        ("$1240 rounded to nearest hundred", "1200.00"),
        ("is 91 a prime number", "false"),
        ("14 / 5 people", "2.8"),
        ("15 as % after adding 3", "25%"),
        ("if 30 is 20%, what is 50%", "75"),
        ("1 hour at 2x", "0.5"),
        ("download 20 GB at 10 MB/s", "33 min 20 s"),
        ("3000px / 300ppi to inches", "10"),
        ("25 USD/hr to USD/min", "0.416"),
        ("5 usd per gallon to usd per liter", "1.32"),
        (
            "annual return on 500 invested 1000 returned after 5 years",
            "14.869",
        ),
        ("20 after 5 years at 5% every year", "25.525"),
        ("31.1.26 + 1 month", "28 February 2026"),
        ("29.2.24 + 1 year", "28 February 2025"),
        ("9:30 - 7:00 to minutes", "150"),
        ("10pm to 2am", "4 hours"),
        ("easter 2027", "28 March 2027"),
        ("chinese new year 2027", "6 February 2027"),
        ("ramadan 2027", "8 February 2027"),
        ("hanukkah 2026", "4 December 2026"),
        ("molar mass of C6H12O6", "180.156"),
        ("first 3 characters of \"hello\"", "hel"),
        ("\"hello\" in uppercase", "HELLO"),
        ("speed of light in km/s", "299792.458"),
        ("(15% tip on $80) / 2", "6.00 USD"),
        ("9am-5pm et in cet", "PM"),
    ] {
        let result = evaluate(query, &Options::default());
        if !matches!(&result, Some(ResultCard::Answer(answer)) if answer.display.replace(',', "").contains(expected))
        {
            failures.push(format!("{query}: expected {expected}, got {result:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn dragging_either_zone_projects_the_same_instant_into_the_other() {
    let mut time = TimeComparison::for_query("sep 23 2026 8:37am nyc in sydney").unwrap();
    assert_eq!(time.face(0).city, "New York");
    assert_eq!(time.face(1).city, "Sydney");
    assert_eq!(time.face(0).minute, 8 * 60 + 37);
    assert_eq!(time.face(1).minute, 22 * 60 + 37);
    assert_eq!(time.offset_label(0), "+14 hr");
    assert_eq!(time.offset_label(1), "−14 hr");
    let destination = time.face(1).minute;
    let source = time.face(0).minute;
    let target = if source < 1380 {
        source + 60
    } else {
        source - 60
    };
    let expected =
        (i32::from(destination) + i32::from(target) - i32::from(source)).rem_euclid(1440);
    time.set_minute(0, target);
    assert_eq!(time.face(0).minute, target);
    assert_eq!(i32::from(time.face(1).minute), expected);
    let destination = time.face(1).minute;
    let target = if destination < 1410 {
        destination + 30
    } else {
        destination - 30
    };
    let expected = (i32::from(time.face(0).minute) + i32::from(target) - i32::from(destination))
        .rem_euclid(1440);
    time.set_minute(1, target);
    assert_eq!(time.face(1).minute, target);
    assert_eq!(i32::from(time.face(0).minute), expected);
}
