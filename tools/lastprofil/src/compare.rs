//! The house's profile beside H0, month by month, at the same yearly consumption.
//!
//! H0 is only a shape: a calculator scales it to the consumption it is told. Scaled to
//! what this house uses in the year, the two differ in when it is used and in nothing
//! else, so over the whole year the differences cancel out.

use chrono::Datelike;

use crate::h0;
use crate::year::Profile;

/// Below this share of measured hours, a month says more about the averages it was filled
/// with than about the house.
const MOSTLY_MEASURED: f64 = 0.5;

/// One month of both profiles.
#[derive(Debug, Clone, PartialEq)]
pub struct Month {
    /// 0 for January.
    pub index: usize,
    pub hours: usize,
    /// Of those, the hours that were measured rather than filled with an average.
    pub measured_hours: usize,
    pub house_kwh: f64,
    pub h0_kwh: f64,
    /// What the house used on the month's average day, in Wh by hour.
    pub house_day: [f64; 24],
    /// The same for H0.
    pub h0_day: [f64; 24],
}

impl Month {
    /// How much more the house used than H0 has it, in kWh; negative for less.
    pub fn difference_kwh(&self) -> f64 {
        self.house_kwh - self.h0_kwh
    }

    /// The same as a share of H0's.
    pub fn difference_share(&self) -> f64 {
        self.difference_kwh() / self.h0_kwh
    }

    /// Share of the month that was measured, 0 to 1.
    pub fn measured_share(&self) -> f64 {
        self.measured_hours as f64 / self.hours as f64
    }

    /// Whether the month is the house's own rather than mostly averages.
    pub fn is_measured(&self) -> bool {
        self.measured_share() >= MOSTLY_MEASURED
    }
}

/// Both profiles over the year.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    pub year: i32,
    /// What either of them comes to.
    pub total_kwh: f64,
    pub months: Vec<Month>,
}

impl Comparison {
    /// Set a filled profile beside H0 at the same yearly consumption.
    pub fn new(profile: &Profile) -> Self {
        let mut months: Vec<Month> = (0..12)
            .map(|index| Month {
                index,
                hours: 0,
                measured_hours: 0,
                house_kwh: 0.0,
                h0_kwh: 0.0,
                house_day: [0.0; 24],
                h0_day: [0.0; 24],
            })
            .collect();
        for slot in &profile.slots {
            let month = &mut months[slot.date.month0() as usize];
            month.hours += 1;
            month.measured_hours += usize::from(slot.watt_hours.is_some() && !slot.averaged);
            month.house_day[usize::from(slot.hour)] += slot.watt_hours.unwrap_or(0.0);
            month.h0_day[usize::from(slot.hour)] += h0::watt_hours(slot.date, slot.hour);
        }

        // Up to here the days are sums over the month, and H0 is for its own yearly total.
        let total_kwh = profile.total_kwh();
        let h0_total: f64 = months.iter().flat_map(|month| month.h0_day).sum();
        let scale = total_kwh * 1_000.0 / h0_total;
        for month in &mut months {
            let days = month.hours as f64 / 24.0;
            month.house_kwh = month.house_day.iter().sum::<f64>() / 1_000.0;
            month.h0_kwh = month.h0_day.iter().sum::<f64>() * scale / 1_000.0;
            for watt_hours in &mut month.house_day {
                *watt_hours /= days;
            }
            for watt_hours in &mut month.h0_day {
                *watt_hours *= scale / days;
            }
        }
        Self {
            year: profile.year,
            total_kwh,
            months,
        }
    }

    /// The measured month furthest above H0, if any is above it.
    pub fn furthest_above(&self) -> Option<&Month> {
        self.measured_months()
            .filter(|month| month.difference_kwh() > 0.0)
            .max_by(|a, b| a.difference_kwh().total_cmp(&b.difference_kwh()))
    }

    /// The measured month furthest below H0, if any is below it.
    pub fn furthest_below(&self) -> Option<&Month> {
        self.measured_months()
            .filter(|month| month.difference_kwh() < 0.0)
            .min_by(|a, b| a.difference_kwh().total_cmp(&b.difference_kwh()))
    }

    fn measured_months(&self) -> impl Iterator<Item = &Month> {
        self.months.iter().filter(|month| month.is_measured())
    }

    /// The months that are mostly averages.
    pub fn averaged_months(&self) -> Vec<&Month> {
        self.months
            .iter()
            .filter(|month| !month.is_measured())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hours::Consumption;
    use crate::year::Slot;

    /// A profile of 2020 with every hour worth what `watt_hours` says.
    fn profile(watt_hours: impl Fn(&Slot) -> f64) -> Profile {
        let mut profile = Profile::new(2020, &Consumption::default());
        for slot in &mut profile.slots {
            slot.watt_hours = Some(watt_hours(slot));
        }
        profile
    }

    #[test]
    fn a_house_that_is_h0_differs_nowhere() {
        // Four times H0: a household of 4,000 kWh a year.
        let comparison =
            Comparison::new(&profile(|slot| 4.0 * h0::watt_hours(slot.date, slot.hour)));
        assert!((comparison.total_kwh - 4_001.3).abs() < 0.1);
        assert_eq!(comparison.months.len(), 12);
        for month in &comparison.months {
            assert!(month.difference_kwh().abs() < 1e-6, "{}", month.index);
            for hour in 0..24 {
                assert!((month.house_day[hour] - month.h0_day[hour]).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn a_house_that_never_changes_uses_less_than_h0_in_winter_and_more_in_summer() {
        let comparison = Comparison::new(&profile(|_| 500.0));
        assert_eq!(comparison.total_kwh, 366.0 * 12.0);
        let january = &comparison.months[0];
        assert_eq!(january.house_kwh, 31.0 * 12.0);
        assert_eq!(january.house_day, [500.0; 24]);
        // January is 101.545 of H0's 1,000.3262 kWh in 2020.
        let expected = 366.0 * 12.0 * 101.545 / 1_000.326_2;
        assert!(
            (january.h0_kwh - expected).abs() < 0.01,
            "{}",
            january.h0_kwh
        );
        assert!((january.difference_kwh() - (372.0 - expected)).abs() < 0.01);
        assert!((january.difference_share() - (372.0 / expected - 1.0)).abs() < 1e-4);

        assert_eq!(comparison.furthest_below().unwrap().index, 0);
        assert_eq!(comparison.furthest_above().unwrap().index, 6);
        let sum: f64 = comparison.months.iter().map(Month::difference_kwh).sum();
        assert!(sum.abs() < 1e-6, "over the year they cancel out: {sum}");
    }

    #[test]
    fn the_average_day_adds_up_to_the_month() {
        let comparison = Comparison::new(&profile(|slot| 100.0 * f64::from(slot.hour)));
        let february = &comparison.months[1];
        assert_eq!(february.hours, 29 * 24);
        assert_eq!(february.house_day[7], 700.0);
        for (day, kwh) in [
            (february.house_day, february.house_kwh),
            (february.h0_day, february.h0_kwh),
        ] {
            assert!((day.iter().sum::<f64>() * 29.0 / 1_000.0 - kwh).abs() < 1e-6);
        }
    }

    #[test]
    fn a_month_of_averages_is_not_held_against_h0() {
        let mut profile = profile(|_| 500.0);
        // January, the furthest below, measured for its first ten days only.
        for slot in &mut profile.slots {
            slot.averaged = slot.date.month() == 1 && slot.date.day() > 10;
        }
        let comparison = Comparison::new(&profile);
        let january = &comparison.months[0];
        assert_eq!(january.measured_hours, 240);
        assert!((january.measured_share() - 10.0 / 31.0).abs() < 1e-12);
        assert!(!january.is_measured());
        assert!(comparison.months[1].is_measured());
        assert_eq!(comparison.furthest_below().unwrap().index, 11);
        let averaged: Vec<usize> = comparison
            .averaged_months()
            .iter()
            .map(|month| month.index)
            .collect();
        assert_eq!(averaged, [0]);
    }
}
