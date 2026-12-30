//! Which thermometers the recorder database can give the heating tools.
//!
//! A thermometer Home Assistant knows is not always one the heating tools can read: they
//! read months and years, which only the hourly statistics keep, and Home Assistant
//! compiles those only for a sensor with a state class of measurement that the recorder
//! does not exclude. Given the database, every thermometer it has no hourly temperature
//! means for is left out of the rooms file, with the reason, rather than failing the
//! heating tools' run later.

use std::collections::HashMap;

use anyhow::Result;
use rusqlite::Connection;

use ha_recorder::Quantity;
use ha_recorder::source::catalog::{Candidate, StatisticKind, list_statistics};

/// The statistics a database holds, by statistic id.
#[derive(Debug, Clone, Default)]
pub struct Recorded {
    statistics: HashMap<String, Candidate>,
}

impl Recorded {
    pub fn read(conn: &Connection) -> Result<Recorded> {
        Ok(Recorded::from_candidates(list_statistics(conn, None)?))
    }

    pub fn from_candidates(candidates: Vec<Candidate>) -> Recorded {
        Recorded {
            statistics: candidates
                .into_iter()
                .map(|candidate| (candidate.statistic_id.clone(), candidate))
                .collect(),
        }
    }

    /// Why the heating tools could not read this thermometer, if they could not.
    pub fn problem(&self, sensor: &str) -> Option<String> {
        let Some(candidate) = self.statistics.get(sensor) else {
            return Some(
                "no hourly statistics in the database - it needs a state class of measurement, \
                 and the recorder must not exclude it"
                    .to_string(),
            );
        };
        if candidate.is_readable_as(Quantity::Temperature) {
            return None;
        }
        Some(match (candidate.kind, candidate.unit.as_deref()) {
            (StatisticKind::Empty, _) => "the database holds no readings of it".to_string(),
            (StatisticKind::Total, _) => {
                "the database holds running totals of it rather than means".to_string()
            }
            (_, Some(unit)) if candidate.quantity() != Some(Quantity::Temperature) => {
                format!("the database records it in {unit}, not as a temperature")
            }
            (_, None) => "the database records it without a unit".to_string(),
            _ => "the database holds no readings of it".to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, unit: Option<&str>, kind: StatisticKind, rows: i64) -> Candidate {
        Candidate {
            statistic_id: id.into(),
            unit: unit.map(Into::into),
            kind,
            rows,
            first_ts: None,
            last_ts: None,
        }
    }

    #[test]
    fn only_a_thermometer_with_hourly_means_is_readable() {
        let recorded = Recorded::from_candidates(vec![
            candidate("sensor.good", Some("°C"), StatisticKind::Mean, 10),
            candidate("sensor.fahrenheit", Some("°F"), StatisticKind::Mean, 10),
            candidate("sensor.power", Some("W"), StatisticKind::Mean, 10),
            candidate("sensor.counter", Some("°C"), StatisticKind::Total, 10),
            candidate("sensor.empty", Some("°C"), StatisticKind::Empty, 0),
            candidate("sensor.unitless", None, StatisticKind::Mean, 10),
        ]);
        assert_eq!(recorded.problem("sensor.good"), None);
        assert_eq!(recorded.problem("sensor.fahrenheit"), None);
        for (sensor, why) in [
            ("sensor.power", "in W, not as a temperature"),
            ("sensor.counter", "running totals"),
            ("sensor.empty", "no readings"),
            ("sensor.unitless", "without a unit"),
            ("sensor.missing", "state class of measurement"),
        ] {
            let problem = recorded.problem(sensor).expect(sensor);
            assert!(problem.contains(why), "{sensor}: {problem}");
        }
    }
}
