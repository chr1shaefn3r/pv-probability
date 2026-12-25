//! The standard load profile H0: what a solar calculator reckons with for a household it
//! knows nothing about but its yearly consumption.
//!
//! H0 is nine typical days - a working day, a Saturday and a Sunday in winter, in summer
//! and in between - and a factor for every day of the year that smooths the steps between
//! the seasons. Everything here is for the 1,000 kWh a year it is published for.
//!
//! Public holidays count as the weekday they fall on, not as the Sundays H0 makes of
//! them: the measured days beside it are aligned by weekday, so they are not holidays.

mod table;

use chrono::{Datelike, NaiveDate, Weekday};

use table::QUARTERS;

/// What H0 puts in one hour of one day, in Wh, for a household using 1,000 kWh a year.
pub fn watt_hours(date: NaiveDate, hour: u8) -> f64 {
    let first = usize::from(hour) * 4;
    let column = column(date);
    let watts: f64 = QUARTERS[first..first + 4]
        .iter()
        .map(|quarter| quarter[column])
        .sum::<f64>()
        / 4.0;
    watts * dynamisation(date.ordinal())
}

/// H0's factor for a day of the year: 1.24 around New Year, below 0.8 in July.
fn dynamisation(day_of_year: u32) -> f64 {
    let t = f64::from(day_of_year);
    -3.92e-10 * t.powi(4) + 3.2e-7 * t.powi(3) - 7.02e-5 * t.powi(2) + 2.1e-3 * t + 1.24
}

/// Which column of [`QUARTERS`] a day is in.
fn column(date: NaiveDate) -> usize {
    let season = match (date.month(), date.day()) {
        // 1 November to 20 March, 15 May to 14 September, and what lies between.
        (11.., _) | (..=2, _) | (3, ..=20) => 0,
        (6..=8, _) | (5, 15..) | (9, ..=14) => 1,
        _ => 2,
    };
    let day = match date.weekday() {
        Weekday::Sat => 0,
        Weekday::Sun => 1,
        _ => 2,
    };
    season * 3 + day
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(text: &str) -> NaiveDate {
        text.parse().expect("a date")
    }

    fn year_kwh(year: i32) -> f64 {
        NaiveDate::from_ymd_opt(year, 1, 1)
            .unwrap()
            .iter_days()
            .take_while(|date| date.year() == year)
            .flat_map(|date| (0..24).map(move |hour| watt_hours(date, hour)))
            .sum::<f64>()
            / 1_000.0
    }

    #[test]
    fn a_year_of_h0_is_the_thousand_kilowatt_hours_it_is_published_for() {
        // Worked out from the BDEW's workbook by itself, outside this crate.
        assert!(
            (year_kwh(2020) - 1_000.326_2).abs() < 1e-3,
            "{}",
            year_kwh(2020)
        );
        assert!(
            (year_kwh(2023) - 997.4167).abs() < 1e-3,
            "{}",
            year_kwh(2023)
        );
    }

    #[test]
    fn single_hours_match_the_published_figures() {
        // From the same reckoning: a winter working day, a summer Saturday, a Sunday in
        // between and the last hour of a leap year, a winter working day again.
        for (day, hour, expected) in [
            ("2020-01-15", 18, 208.8429),
            ("2020-07-18", 12, 142.9317),
            ("2020-10-25", 3, 44.84),
            ("2020-12-31", 23, 108.8368),
        ] {
            let actual = watt_hours(date(day), hour);
            assert!((actual - expected).abs() < 1e-3, "{day} {hour}: {actual}");
        }
    }

    #[test]
    fn the_dynamisation_follows_its_polynomial() {
        for (day, factor) in [
            (1, 1.24203012),
            (100, 1.0288),
            (200, 0.7848),
            (300, 1.0168),
            (366, 1.25968523),
        ] {
            assert!((dynamisation(day) - factor).abs() < 1e-8, "day {day}");
        }
    }

    #[test]
    fn the_seasons_change_on_their_dates() {
        // Every pair is the last day of one season and the first of the next.
        for (last, first, seasons) in [
            ("2020-03-20", "2020-03-21", (0, 2)),
            ("2020-05-14", "2020-05-15", (2, 1)),
            ("2020-09-14", "2020-09-15", (1, 2)),
            ("2020-10-31", "2020-11-01", (2, 0)),
        ] {
            assert_eq!(
                (column(date(last)) / 3, column(date(first)) / 3),
                seasons,
                "{last}"
            );
        }
        assert_eq!(column(date("2020-01-04")), 0, "a winter Saturday");
        assert_eq!(column(date("2020-07-05")), 4, "a summer Sunday");
        assert_eq!(column(date("2020-04-01")), 8, "a working day in between");
    }
}
