//! Dates and times as a caller writes them (fourth review, 2026-12-05): the two readers
//! take text from a request, so they are held like the other readers of bytes from the
//! network. Nothing panics on any text; what is taken is an instant in the years 1 to 9999,
//! and written out and read again it is the same instant; and an offset has one of the
//! shapes an offset has, not any digits with colons anywhere among them.
//!
//!   cargo test -p kumi-rt --test time_review
mod fuzzkit;
use fuzzkit::{below, mutate, one_in, pick};
use kumi_rt::time::{Date, DateTime};

#[test]
fn fuzz_dates_and_times_from_any_text() {
    let good = [
        "2026-12-31",
        "2026-12-31T09:30",
        "2026-12-31 09:30:59",
        "2024-02-29T23:59:59.999Z",
        "0001-01-01T00:00:00+18:00",
        "9999-12-31T23:59:59-18:00",
        "2026-06-01t12:00:00.5+0530",
    ];
    let alphabet: Vec<char> = "0123456789-:T tZz+.9999\u{e9}\u{1F600}/ ".chars().collect();
    fuzzkit::run("dates and times", 300_000, |rng| {
        let text = if one_in(rng, 3) {
            (0..below(rng, 36)).map(|_| alphabet[below(rng, alphabet.len())]).collect::<String>()
        } else {
            let mut bytes = pick(rng, &good).as_bytes().to_vec();
            for _ in 0..below(rng, 3) {
                mutate(rng, &mut bytes);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        };
        fuzzkit::input(text.as_bytes());
        if let Some(date) = Date::parse(&text) {
            assert!((1..=9999).contains(&date.year()) && (1..=12).contains(&date.month()) && (1..=31).contains(&date.day()), "{text:?}");
            assert_eq!(Date::parse(&date.to_string()), Some(date), "{text:?} written as {date}");
            assert_eq!(date.to_string(), text, "a date has one spelling");
        }
        if let Some(time) = DateTime::parse(&text) {
            let again = DateTime::parse(&time.to_string());
            assert_eq!(again, Some(time), "{text:?} written as {time}");
            assert!((1..=9999).contains(&time.date().year()), "{text:?}");
        }
    });
}

#[test]
fn an_offset_has_the_shape_of_an_offset() {
    let at = |offset: &str| DateTime::parse(&format!("2026-12-31T09:30:00{offset}")).map(|t| t.ms());
    let utc = at("Z").unwrap();
    for (offset, hours, minutes) in [
        ("+02:00", 2, 0),
        ("+0200", 2, 0),
        ("+02", 2, 0),
        ("-03:30", -3, -30),
        ("-0330", -3, -30),
        ("+00:00", 0, 0),
        ("+18:00", 18, 0),
        ("+05:30:00", 5, 30),
        ("+053000", 5, 30),
    ] {
        assert_eq!(at(offset), Some(utc - (hours * 60 + minutes) * 60_000), "{offset}");
    }
    // Digits with colons anywhere among them were all read (the colons were dropped first).
    for no in [
        "+0:200",
        "+02:0:0",
        "+:0200",
        "+02::00",
        "+0200:",
        "+0:2",
        "+02:00:",
        "+1:2:3:4",
        "+",
        "-",
        "+2",
        "+020",
        "+19:00",
        "+02:60",
        "+02:00:60",
        "Z+02:00",
        "+02:00Z",
        " +02:00",
    ] {
        assert_eq!(at(no), None, "{no:?}");
    }
}
