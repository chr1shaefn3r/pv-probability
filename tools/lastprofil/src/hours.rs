//! What the house used in every local hour, from the meters around it.
//!
//! A Lastprofil is energy per wall-clock hour, so every sensor is averaged over the
//! local hours it covered: a mean of `w` watts over an hour is `w` watt hours. The hour
//! the clocks repeat in autumn is one hour of twice the length and still gets its mean;
//! the one they skip in spring is simply never measured.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike, NaiveTime, TimeZone};
use chrono_tz::Tz;

use ha_recorder::Sample;
use ha_recorder::timeutil::{DayNumber, day_to_date, for_each_hour_slice};

/// How much of an hour a sensor must have covered for its mean to stand for the hour.
const MIN_HOUR_COVERAGE: f64 = 0.9;

const SECONDS_PER_HOUR: f64 = 3_600.0;

/// Measured hours a day needs to count as a full one, as the other tools count it.
const FULL_DAY_HOURS: usize = 20;

/// One hour of one local day: the day, and 0 to 23.
pub type LocalHour = (DayNumber, u8);

/// What one sensor recorded of one local hour.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Covered {
    watt_seconds: f64,
    seconds: f64,
}

impl Covered {
    /// The hour's energy in Wh, if enough of it was recorded to say.
    fn watt_hours(self) -> Option<f64> {
        (self.seconds >= MIN_HOUR_COVERAGE * SECONDS_PER_HOUR)
            .then_some(self.watt_seconds / self.seconds)
    }
}

/// One sensor, hour by local hour.
pub type SensorHours = BTreeMap<LocalHour, Covered>;

/// Sum a power sensor's readings over the local hours they were in effect in.
pub fn sensor_hours(samples: &[Sample], tz: Tz) -> SensorHours {
    let mut hours = SensorHours::new();
    for sample in samples {
        if !sample.value.is_finite() {
            continue;
        }
        for_each_hour_slice(sample.start_ts, sample.end_ts, tz, |parts, seconds| {
            let hour = hours.entry((parts.day, parts.hour)).or_default();
            hour.watt_seconds += sample.value * seconds;
            hour.seconds += seconds;
        });
    }
    hours
}

/// The meters a house's consumption is worked out from.
#[derive(Debug, Clone, PartialEq)]
pub enum Meters {
    /// One sensor that measures the whole house.
    House(SensorHours),
    /// The grid meter of a house without solar power: all it uses is imported.
    Grid { import: SensorHours },
    /// The grid meter and the array of a house with solar power.
    Solar {
        import: SensorHours,
        export: SensorHours,
        solar: SensorHours,
    },
}

/// What the house used, for every local hour the meters could say.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Consumption {
    /// Watt hours per local hour; an hour that is absent was not measured.
    pub hours: BTreeMap<LocalHour, f64>,
    /// Hours the balance came out below zero for, which are counted as zero.
    pub below_zero_hours: usize,
    /// What those hours were short of zero, in kWh.
    pub below_zero_kwh: f64,
}

impl Consumption {
    /// Work out every hour all the meters needed for it covered.
    pub fn measure(meters: &Meters) -> Self {
        match meters {
            Meters::House(hours) | Meters::Grid { import: hours } => Self {
                hours: hours
                    .iter()
                    .filter_map(|(hour, covered)| Some((*hour, covered.watt_hours()?)))
                    .collect(),
                ..Self::default()
            },
            Meters::Solar {
                import,
                export,
                solar,
            } => Self::balance(import, export, solar),
        }
    }

    /// What was imported and made, less what was exported.
    fn balance(import: &SensorHours, export: &SensorHours, solar: &SensorHours) -> Self {
        let awake = awake_hours(solar);
        let mut consumption = Self::default();
        for (hour, imported) in import {
            let (Some(imported), Some(exported)) = (
                imported.watt_hours(),
                export.get(hour).and_then(|covered| covered.watt_hours()),
            ) else {
                continue;
            };
            let covered = solar.get(hour).copied().unwrap_or_default();
            let made = covered.watt_hours();
            let asleep = made.is_none();
            let Some(made) = made.or_else(|| made_asleep(*hour, covered, &awake)) else {
                continue;
            };
            let used = imported + made - exported;
            if used < 0.0 && asleep {
                // Something was exported while the inverter was silent, so it was not
                // asleep but unrecorded.
                continue;
            }
            if used < 0.0 {
                consumption.below_zero_hours += 1;
                consumption.below_zero_kwh -= used / 1_000.0;
            }
            consumption.hours.insert(*hour, used.max(0.0));
        }
        consumption
    }

    /// Local days with at least one measured hour.
    pub fn observed_days(&self) -> u32 {
        self.hours_per_day().len() as u32
    }

    /// Of those, the days with at least 20 of them.
    pub fn full_days(&self) -> u32 {
        self.hours_per_day()
            .values()
            .filter(|hours| **hours >= FULL_DAY_HOURS)
            .count() as u32
    }

    fn hours_per_day(&self) -> BTreeMap<DayNumber, usize> {
        let mut days = BTreeMap::new();
        for (day, _) in self.hours.keys() {
            *days.entry(*day).or_default() += 1;
        }
        days
    }

    /// Zero-based calendar months with at least one measured hour, in order.
    pub fn months(&self) -> Vec<usize> {
        self.hours_per_day()
            .keys()
            .filter_map(|day| Some(day_to_date(*day)?.month0() as usize))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// The measured hours as samples, for [`ha_recorder::coverage`] to describe.
    pub fn samples(&self, tz: Tz) -> Vec<Sample> {
        self.hours
            .iter()
            .filter_map(|((day, hour), watt_hours)| {
                let start = NaiveTime::from_hms_opt(u32::from(*hour), 0, 0)?;
                let local = tz.from_local_datetime(&day_to_date(*day)?.and_time(start));
                // The hour the clocks repeat runs from its first start to its second end.
                Some(Sample::new(
                    local.earliest()?.timestamp(),
                    local.latest()?.timestamp() + 3_600,
                    *watt_hours,
                ))
            })
            .collect()
    }
}

/// The first and the last hour of every day the inverter reported anything in.
fn awake_hours(solar: &SensorHours) -> BTreeMap<DayNumber, (u8, u8)> {
    let mut awake: BTreeMap<DayNumber, (u8, u8)> = BTreeMap::new();
    // In order, so the first hour seen of a day is its earliest.
    for (day, hour) in solar.keys() {
        awake.entry(*day).or_insert((*hour, *hour)).1 = *hour;
    }
    awake
}

/// What an array made in an hour its inverter did not cover, in Wh.
///
/// Many inverters switch off with the sun and report nothing until morning. From the
/// day's first reading back and from its last one on, the time without readings is that
/// sleep, and made nothing. An outage between two readings, or a day without any, is
/// a recording that failed: nobody knows what the array made then.
fn made_asleep(
    (day, hour): LocalHour,
    covered: Covered,
    awake: &BTreeMap<DayNumber, (u8, u8)>,
) -> Option<f64> {
    let (first, last) = awake.get(&day)?;
    (hour <= *first || hour >= *last).then_some(covered.watt_seconds / SECONDS_PER_HOUR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Europe::Berlin;
    use ha_recorder::timeutil::local_day;
    use ha_testdb::ts;

    const HOUR: i64 = 3_600;

    /// Hourly readings of `watts`, one after another from the UTC instant `from` on.
    fn hourly(from: &str, watts: &[f64]) -> Vec<Sample> {
        watts
            .iter()
            .enumerate()
            .map(|(index, watts)| {
                let start = ts(from) + index as i64 * HOUR;
                Sample::new(start, start + HOUR, *watts)
            })
            .collect()
    }

    fn sensor(from: &str, watts: &[f64]) -> SensorHours {
        sensor_hours(&hourly(from, watts), Berlin)
    }

    /// 10 June 2024, from its local midnight on.
    const JUNE: &str = "2024-06-09 22:00:00";

    fn june() -> DayNumber {
        local_day(ts("2024-06-10 10:00:00"), Berlin)
    }

    fn solar_house(import: &[f64], export: &[f64], solar: SensorHours) -> Consumption {
        Consumption::measure(&Meters::Solar {
            import: sensor(JUNE, import),
            export: sensor(JUNE, export),
            solar,
        })
    }

    #[test]
    fn a_mean_of_500_watts_over_an_hour_is_500_watt_hours() {
        let house = Consumption::measure(&Meters::House(sensor(JUNE, &[500.0, 250.0])));
        assert_eq!(
            house.hours,
            BTreeMap::from([((june(), 0), 500.0), ((june(), 1), 250.0)])
        );
    }

    #[test]
    fn a_chatty_sensor_is_averaged_over_the_hour() {
        let start = ts(JUNE);
        let samples: Vec<Sample> = (0..60)
            .map(|minute| {
                let watts = if minute < 15 { 2_000.0 } else { 0.0 };
                Sample::new(start + minute * 60, start + (minute + 1) * 60, watts)
            })
            .collect();
        let house = Consumption::measure(&Meters::House(sensor_hours(&samples, Berlin)));
        assert_eq!(house.hours[&(june(), 0)], 500.0);
    }

    #[test]
    fn an_hour_recorded_only_in_part_is_not_measured() {
        let start = ts(JUNE);
        let samples = [
            Sample::new(start, start + 1_800, 500.0),
            Sample::new(start + HOUR, start + HOUR + 3_300, 500.0),
        ];
        let house = Consumption::measure(&Meters::House(sensor_hours(&samples, Berlin)));
        assert_eq!(
            house.hours,
            BTreeMap::from([((june(), 1), 500.0)]),
            "half an hour is too little, 55 minutes are not"
        );
    }

    #[test]
    fn the_hour_the_clocks_repeat_is_averaged_and_the_one_they_skip_is_absent() {
        // 27 October 2024: 02:00 CEST at 00:00 UTC and 02:00 CET at 01:00 UTC.
        let autumn = sensor("2024-10-26 22:00:00", &[100.0, 100.0, 300.0, 500.0, 100.0]);
        let day = local_day(ts("2024-10-27 10:00:00"), Berlin);
        let house = Consumption::measure(&Meters::House(autumn));
        assert_eq!(house.hours.len(), 4);
        assert_eq!(house.hours[&(day, 2)], 400.0);

        // 31 March 2024: 01:00 is followed by 03:00.
        let spring = sensor("2024-03-30 23:00:00", &[100.0, 100.0, 100.0]);
        let day = local_day(ts("2024-03-31 10:00:00"), Berlin);
        let house = Consumption::measure(&Meters::House(spring));
        let hours: Vec<LocalHour> = house.hours.keys().copied().collect();
        assert_eq!(hours, [(day, 0), (day, 1), (day, 3)]);
    }

    #[test]
    fn without_solar_power_the_house_uses_what_it_buys() {
        let house = Consumption::measure(&Meters::Grid {
            import: sensor(JUNE, &[320.0]),
        });
        assert_eq!(house.hours[&(june(), 0)], 320.0);
    }

    #[test]
    fn with_solar_power_the_house_uses_what_it_buys_and_makes_but_does_not_feed_in() {
        let house = solar_house(
            &[300.0, 50.0, 0.0],
            &[0.0, 200.0, 2_500.0],
            sensor(JUNE, &[0.0, 600.0, 3_000.0]),
        );
        let used: Vec<f64> = house.hours.values().copied().collect();
        assert_eq!(used, [300.0, 450.0, 500.0]);
        assert_eq!(house.below_zero_hours, 0);
    }

    #[test]
    fn an_hour_one_of_the_meters_missed_is_not_measured() {
        let house = solar_house(&[300.0, 300.0], &[0.0], sensor(JUNE, &[0.0, 0.0]));
        assert_eq!(house.hours, BTreeMap::from([((june(), 0), 300.0)]));
    }

    #[test]
    fn an_inverter_asleep_at_night_made_nothing() {
        // The inverter only reports from 01:00 to 03:00 of these five hours.
        let house = solar_house(
            &[300.0, 100.0, 100.0, 200.0, 310.0],
            &[0.0; 5],
            sensor("2024-06-09 23:00:00", &[50.0, 400.0, 20.0]),
        );
        let used: Vec<f64> = house.hours.values().copied().collect();
        assert_eq!(used, [300.0, 150.0, 500.0, 220.0, 310.0]);
    }

    #[test]
    fn the_part_of_an_hour_before_the_inverter_woke_made_nothing_either() {
        let start = ts(JUNE);
        let waking = sensor_hours(
            &[
                Sample::new(start + 1_800, start + HOUR, 100.0),
                Sample::new(start + HOUR, start + 2 * HOUR, 400.0),
            ],
            Berlin,
        );
        let house = solar_house(&[300.0, 0.0], &[0.0, 0.0], waking);
        assert_eq!(
            house.hours[&(june(), 0)],
            350.0,
            "half an hour at 100 W is 50 Wh"
        );
    }

    #[test]
    fn an_hour_the_inverter_missed_by_day_is_not_measured() {
        let solar: SensorHours = sensor(JUNE, &[400.0, 0.0, 400.0])
            .into_iter()
            .filter(|((_, hour), _)| *hour != 1)
            .collect();
        let house = solar_house(&[100.0; 3], &[0.0; 3], solar);
        let hours: Vec<u8> = house.hours.keys().map(|(_, hour)| *hour).collect();
        assert_eq!(hours, [0, 2]);
    }

    #[test]
    fn a_day_the_inverter_never_reported_is_not_measured() {
        let house = solar_house(&[100.0; 3], &[0.0; 3], SensorHours::new());
        assert!(house.hours.is_empty());
    }

    #[test]
    fn a_silent_inverter_cannot_have_exported() {
        // It dies at 01:00 with the sun up: the meter still counts what it exports.
        let house = solar_house(
            &[0.0, 0.0, 100.0],
            &[2_000.0, 2_000.0, 0.0],
            sensor(JUNE, &[2_500.0]),
        );
        let hours: Vec<u8> = house.hours.keys().map(|(_, hour)| *hour).collect();
        assert_eq!(
            hours,
            [0, 2],
            "01:00 exported 2 kWh nobody measured the making of"
        );
        assert_eq!(house.below_zero_hours, 0);
    }

    #[test]
    fn a_balance_below_zero_counts_as_zero_and_is_reported() {
        let house = solar_house(&[0.0, 0.0], &[1_010.0, 900.0], sensor(JUNE, &[1_000.0; 2]));
        let used: Vec<f64> = house.hours.values().copied().collect();
        assert_eq!(used, [0.0, 100.0]);
        assert_eq!(house.below_zero_hours, 1);
        assert!((house.below_zero_kwh - 0.010).abs() < 1e-12);
    }

    #[test]
    fn the_calendar_behind_it_counts_local_days() {
        // 20 hours of 10 June, a day's outage, then three hours of 12 June.
        let mut samples = hourly(JUNE, &[100.0; 20]);
        samples.extend(hourly("2024-06-11 22:00:00", &[100.0; 3]));
        let house = Consumption::measure(&Meters::House(sensor_hours(&samples, Berlin)));
        assert_eq!(house.observed_days(), 2);
        assert_eq!(house.full_days(), 1);
        assert_eq!(house.months(), [5]);
        assert_eq!(house.samples(Berlin), samples);
    }

    #[test]
    fn the_repeated_hour_leaves_no_outage_in_the_samples() {
        let house =
            Consumption::measure(&Meters::House(sensor("2024-10-26 22:00:00", &[100.0; 25])));
        let samples = house.samples(Berlin);
        assert_eq!(samples.len(), 24);
        assert!(
            samples
                .windows(2)
                .all(|pair| pair[0].end_ts == pair[1].start_ts)
        );
    }
}
