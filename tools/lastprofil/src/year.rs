//! The measured hours laid over the calendar year the calculator asks for.
//!
//! The calculator's year is not a year the house was measured in: its template is 2020.
//! Every day of it is therefore taken from the measured day of the same weekday nearest to
//! its date, never more than three days off, so that weekends stay weekends and January
//! stays January. Every measured year offers one such day, and the latest one that
//! recorded the hour is used, so a hole in this year is first filled from the year before.

use chrono::{Datelike, Days, NaiveDate};

use ha_recorder::timeutil::day_to_date;

use crate::hours::{Consumption, LocalHour};

/// One hour of the calculator's year.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub date: NaiveDate,
    /// 0 to 23, whether or not the clocks changed that day.
    pub hour: u8,
    /// What the house used in it, in Wh, if any year measured it.
    pub watt_hours: Option<f64>,
}

/// A whole calendar year of hours, 24 to every day.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub year: i32,
    pub slots: Vec<Slot>,
}

impl Profile {
    /// Lay the measured hours over `year`.
    pub fn new(year: i32, consumption: &Consumption) -> Self {
        let measured_years = measured_years(consumption);
        let days = NaiveDate::from_ymd_opt(year, 1, 1)
            .into_iter()
            .flat_map(|first| first.iter_days())
            .take_while(|date| date.year() == year);
        let slots = days
            .flat_map(|date| {
                let sources: Vec<NaiveDate> = measured_years
                    .iter()
                    .filter_map(|measured| same_weekday(date, *measured))
                    .collect();
                (0..24).map(move |hour| Slot {
                    date,
                    hour,
                    watt_hours: sources.iter().find_map(|source| {
                        let measured: LocalHour = (source.num_days_from_ce(), hour);
                        consumption.hours.get(&measured).copied()
                    }),
                })
            })
            .collect();
        Self { year, slots }
    }

    /// Hours of the year that were measured.
    pub fn measured_hours(&self) -> usize {
        self.slots
            .iter()
            .filter(|slot| slot.watt_hours.is_some())
            .count()
    }

    /// The year's energy in kWh.
    pub fn total_kwh(&self) -> f64 {
        self.slots
            .iter()
            .filter_map(|slot| slot.watt_hours)
            .sum::<f64>()
            / 1_000.0
    }
}

/// The calendar years whose days can stand in for another's, the latest first: those the
/// measured days lie in, and the one on either side, whose first or last days they may be
/// nearest to.
fn measured_years(consumption: &Consumption) -> Vec<i32> {
    let year = |hour: Option<&LocalHour>| Some(day_to_date(hour?.0)?.year());
    let first = year(consumption.hours.keys().next());
    let last = year(consumption.hours.keys().next_back());
    match (first, last) {
        (Some(first), Some(last)) => (first - 1..=last + 1).rev().collect(),
        _ => Vec::new(),
    }
}

/// The day with the weekday of `date` that lies nearest to its place in the calendar of
/// `year`: at most three days before or after it.
fn same_weekday(date: NaiveDate, year: i32) -> Option<NaiveDate> {
    // 29 February has no place in most years; the day before it is as good as any.
    let there = date
        .with_year(year)
        .or_else(|| NaiveDate::from_ymd_opt(year, 2, 28))?;
    let ahead = date.weekday().days_since(there.weekday());
    if ahead <= 3 {
        there.checked_add_days(Days::new(u64::from(ahead)))
    } else {
        there.checked_sub_days(Days::new(u64::from(7 - ahead)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn date(text: &str) -> NaiveDate {
        text.parse().expect("a date")
    }

    /// Every hour from `from` up to `to`, each worth what `watt_hours` says.
    fn measured(
        from: &str,
        to: &str,
        watt_hours: impl Fn(NaiveDate, u8) -> Option<f64>,
    ) -> Consumption {
        let mut hours = BTreeMap::new();
        for day in date(from).iter_days().take_while(|day| *day < date(to)) {
            for hour in 0..24 {
                if let Some(value) = watt_hours(day, hour) {
                    hours.insert((day.num_days_from_ce(), hour), value);
                }
            }
        }
        Consumption {
            hours,
            ..Consumption::default()
        }
    }

    /// Hours that carry the date they were measured on.
    fn dated(from: &str, to: &str) -> Consumption {
        measured(from, to, |day, _| Some(f64::from(day.num_days_from_ce())))
    }

    fn source(slot: &Slot) -> Option<NaiveDate> {
        slot.watt_hours.and_then(|day| day_to_date(day as i32))
    }

    fn slot<'a>(profile: &'a Profile, day: &str, hour: u8) -> &'a Slot {
        profile
            .slots
            .iter()
            .find(|slot| slot.date == date(day) && slot.hour == hour)
            .expect("an hour of the year")
    }

    #[test]
    fn a_year_has_24_hours_on_every_day_of_it() {
        let empty = Consumption::default();
        let leap = Profile::new(2020, &empty);
        assert_eq!(leap.slots.len(), 366 * 24);
        assert_eq!(leap.slots[0].date, date("2020-01-01"));
        assert_eq!(leap.slots[0].hour, 0);
        assert_eq!(leap.slots.last().unwrap().date, date("2020-12-31"));
        assert_eq!(leap.slots.last().unwrap().hour, 23);
        // The clocks went forward on this day; the template has all 24 hours of it.
        assert_eq!(
            leap.slots
                .iter()
                .filter(|slot| slot.date == date("2020-03-29"))
                .count(),
            24
        );
        assert_eq!(Profile::new(2023, &empty).slots.len(), 365 * 24);
    }

    #[test]
    fn every_day_comes_from_the_same_weekday_within_three_days() {
        let profile = Profile::new(2020, &dated("2024-12-01", "2026-02-01"));
        assert_eq!(profile.measured_hours(), 366 * 24);
        for slot in &profile.slots {
            let source = source(slot).expect("a measured day");
            assert_eq!(source.weekday(), slot.date.weekday(), "{}", slot.date);
            let in_that_year = |year| {
                NaiveDate::from_ymd_opt(year, slot.date.month(), slot.date.day())
                    .unwrap_or(NaiveDate::from_ymd_opt(year, 2, 28).unwrap())
            };
            let off = (source.year() - 1..=source.year() + 1)
                .map(|year| (source - in_that_year(year)).num_days().abs())
                .min()
                .unwrap();
            assert!(off <= 3, "{} from {source}", slot.date);
        }
    }

    #[test]
    fn a_single_calendar_year_reaches_round_new_year() {
        // 31 December 2020 is a Thursday, and 2024's nearest is 2 January 2025.
        let profile = Profile::new(2020, &dated("2025-01-01", "2025-12-31"));
        assert_eq!(
            source(slot(&profile, "2020-12-31", 12)),
            Some(date("2025-01-02"))
        );
    }

    #[test]
    fn the_latest_year_counts_and_an_older_one_fills_its_holes() {
        // 10 June 2020 is a Wednesday: 11 June 2025 and 12 June 2024 stand for it.
        let consumption = measured("2024-01-01", "2026-01-01", |day, hour| {
            let missed = day == date("2025-06-11") && hour == 7;
            (!missed).then(|| f64::from(day.num_days_from_ce()))
        });
        let profile = Profile::new(2020, &consumption);
        assert_eq!(
            source(slot(&profile, "2020-06-10", 6)),
            Some(date("2025-06-11"))
        );
        assert_eq!(
            source(slot(&profile, "2020-06-10", 7)),
            Some(date("2024-06-12"))
        );
    }

    #[test]
    fn an_hour_no_year_measured_stays_empty() {
        let profile = Profile::new(2020, &dated("2025-06-01", "2025-07-01"));
        assert_eq!(slot(&profile, "2020-01-15", 12).watt_hours, None);
        assert!(slot(&profile, "2020-06-15", 12).watt_hours.is_some());
        assert!(profile.measured_hours() < 35 * 24);
    }

    #[test]
    fn a_leap_day_is_taken_from_the_end_of_february() {
        let profile = Profile::new(2020, &dated("2025-01-01", "2025-12-31"));
        // 29 February 2020 is a Saturday, and so is 1 March 2025.
        assert_eq!(
            source(slot(&profile, "2020-02-29", 12)),
            Some(date("2025-03-01"))
        );
    }

    #[test]
    fn the_total_is_in_kilowatt_hours() {
        let profile = Profile::new(
            2020,
            &measured("2025-01-01", "2026-01-08", |_, _| Some(500.0)),
        );
        assert_eq!(profile.total_kwh(), 366.0 * 12.0);
    }
}
