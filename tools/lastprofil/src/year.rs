//! The measured hours laid over the calendar year the calculator asks for.
//!
//! The calculator's year is not a year the house was measured in: its template is 2020.
//! Every day of it is therefore taken from the measured day of the same weekday nearest to
//! its date, never more than three days off, so that weekends stay weekends and January
//! stays January. Every measured year offers one such day, and the latest one that
//! recorded the hour is used, so an outage in this year is first filled from the year before.
//! What no year measured gets the average of its hour of the day.

use chrono::{Datelike, Days, NaiveDate};

use ha_recorder::timeutil::day_to_date;

use crate::hours::{Consumption, LocalHour};

/// One hour of the calculator's year.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub date: NaiveDate,
    /// 0 to 23, whether or not the clocks changed that day.
    pub hour: u8,
    /// What the house used in it, in Wh, if any year measured it or once it is filled in.
    pub watt_hours: Option<f64>,
    /// Whether that is an average filled in rather than a measurement.
    pub averaged: bool,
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
                    averaged: false,
                })
            })
            .collect();
        Self { year, slots }
    }

    /// Give every hour nobody measured the average of the measured ones at the same hour of
    /// the day.
    ///
    /// The average is taken over this year's own hours, in which every date counts once,
    /// however many years were recorded.
    ///
    /// # Errors
    ///
    /// The hours of the day that were never measured at all, which leaves nothing to
    /// average. The profile is unchanged then.
    pub fn fill_missing(&mut self) -> Result<(), Vec<u8>> {
        let mut sums = [(0.0, 0u32); 24];
        for slot in &self.slots {
            if let Some(watt_hours) = slot.watt_hours {
                let (sum, count) = &mut sums[usize::from(slot.hour)];
                *sum += watt_hours;
                *count += 1;
            }
        }
        let never: Vec<u8> = (0..24)
            .filter(|hour| sums[usize::from(*hour)].1 == 0)
            .collect();
        if !never.is_empty() {
            return Err(never);
        }
        for slot in self.slots.iter_mut() {
            if slot.watt_hours.is_none() {
                let (sum, count) = sums[usize::from(slot.hour)];
                slot.watt_hours = Some(sum / f64::from(count));
                slot.averaged = true;
            }
        }
        Ok(())
    }

    /// Hours of the year that were measured.
    pub fn measured_hours(&self) -> usize {
        self.slots
            .iter()
            .filter(|slot| slot.watt_hours.is_some() && !slot.averaged)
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
    fn the_latest_year_counts_and_an_older_one_fills_its_outages() {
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
    fn a_missing_hour_gets_the_average_of_its_hour_of_the_day() {
        // Two days of June: 100 and 300 W at every hour, plus the hour itself.
        let consumption = measured("2025-06-10", "2025-06-12", |day, hour| {
            let base = if day == date("2025-06-10") {
                100.0
            } else {
                300.0
            };
            Some(base + f64::from(hour))
        });
        let mut profile = Profile::new(2020, &consumption);
        assert_eq!(profile.measured_hours(), 48);
        profile.fill_missing().expect("every hour was measured");

        for slot in &profile.slots {
            let watt_hours = slot.watt_hours.expect("no hour is left empty");
            if slot.averaged {
                assert_eq!(watt_hours, 200.0 + f64::from(slot.hour), "{slot:?}");
            }
        }
        assert_eq!(profile.measured_hours(), 48, "an average is no measurement");
        let measured = profile.slots.iter().filter(|slot| !slot.averaged);
        assert_eq!(
            measured.map(|slot| slot.watt_hours.unwrap()).sum::<f64>(),
            24.0 * 400.0 + 2.0 * 276.0,
            "and the measured hours are as they were"
        );
    }

    #[test]
    fn a_date_counts_once_in_the_average_however_many_years_measured_it() {
        // January measured twice, at 900 W; July once, at 300 W.
        let consumption = measured("2024-01-01", "2025-08-01", |day, _| match day.month() {
            1 if day.day() <= 28 => Some(900.0),
            7 if day.year() == 2025 && day.day() <= 28 => Some(300.0),
            _ => None,
        });
        let mut profile = Profile::new(2020, &consumption);
        let days_at = |watts| {
            profile
                .slots
                .iter()
                .filter(|slot| slot.hour == 12 && slot.watt_hours == Some(watts))
                .count() as f64
        };
        let (january, july) = (days_at(900.0), days_at(300.0));
        let expected = (january * 900.0 + july * 300.0) / (january + july);
        assert!(expected < 650.0, "January twice would make it 700 W");

        profile.fill_missing().expect("every hour was measured");
        let filled = slot(&profile, "2020-04-15", 12);
        assert!(filled.averaged);
        assert!((filled.watt_hours.unwrap() - expected).abs() < 1e-9);
    }

    #[test]
    fn an_hour_of_the_day_nobody_ever_measured_cannot_be_averaged() {
        let consumption = measured("2025-06-01", "2025-07-01", |_, hour| {
            (hour > 1).then_some(100.0)
        });
        let mut profile = Profile::new(2020, &consumption);
        let before = profile.clone();
        assert_eq!(profile.fill_missing(), Err(vec![0, 1]));
        assert_eq!(profile, before);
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
