//! Every run read from the rooms' daily means: the days that count, the days the house
//! had settled on, and what they say.
//!
//! With every valve open, two things decide how warm a room settles: the heating curve,
//! which every room follows alike, and how much of the water its own valve lets through.
//! So the rooms' deviations from their targets come apart into two:
//!
//! * **The level** - the curve's part. The room coldest against its target is the one the
//!   curve has to reach with its valve fully open; the curve should move until it sits on
//!   its target, and every room moves with it.
//! * **The spread** - the valves' part. How far every other room settles above that one;
//!   a room more than the tolerance above it gets its valve throttled, the furthest first.
//!
//! Across runs, what each settled run needed from the curve - the supply that would have
//! put its coldest room on target - lies on the curve the house wants, as long as that
//! room is the one the curve is set for: the reference room, coldest with every valve open
//! in the first run. Two runs far enough apart outside give its slope as well as its level.
//!
//! Each heating circuit has a curve of its own, so each is read on its own: its reference
//! room, its spread, its level. A circuit heating radiators and floors alike - a floor fed
//! through a return temperature limiter, say - is set for its radiators: its reference is
//! the coldest radiator room, and a floor loop is opened or throttled to match.

use std::collections::HashMap;

use chrono::{Datelike, NaiveDate};

use ha_recorder::timeutil::{DayNumber, day_to_date};
use ha_rooms::daily::DayMean;
use ha_rooms::rooms::Heating;

use crate::curve::{self, Heizkurve};
use crate::runs::{Circuit, Run, Runs};

/// A run counts as settled over this many whole days at least, that agree.
pub const MIN_SETTLED_DAYS: usize = 2;
/// With a room heated from the floor, over this many: the screed holds days of heat, so
/// the room drifts on slowly - a little each day - long after a radiator's has settled.
pub const MIN_SETTLED_DAYS_UNDERFLOOR: usize = 3;
/// The outside's daily means may lie this far apart over a run, in kelvin, before the
/// rooms' figures are worth less: a house follows the weather a day or more behind.
pub const STEADY_OUTSIDE: f64 = 3.0;
/// A coldest room this far below the next coldest, in kelvin, is worth a look before the
/// curve is raised for it alone.
pub const FAR_BELOW: f64 = 1.5;
/// Runs whose outside temperatures lie this far apart, in kelvin, tell the curve's slope.
pub const MIN_OUTSIDE_SPREAD: f64 = 5.0;
/// A run milder than this outside, in °C, says less about the valves: the spread between
/// the rooms shifts with the weather, and the valves have to suit the cold.
pub const MILD: f64 = 5.0;

/// The thresholds the runs are judged by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// How far apart rooms may settle against their targets and count as balanced, and
    /// how far the coldest may sit from its target before the curve should move, in K.
    pub tolerance: f64,
    /// How far a room's daily means may stray over the settled days, in K.
    pub settled_within: f64,
    /// How much of a day a thermometer must cover for the day to count.
    pub min_coverage: f64,
}

/// One day of a run that counted: the outside's mean and every room's, in °C.
#[derive(Debug, Clone, PartialEq)]
pub struct Day {
    pub date: NaiveDate,
    pub outside: f64,
    /// `None` for a room not recorded on any day of the run.
    pub rooms: Vec<Option<f64>>,
}

/// Where a run stands.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// No day of it was recorded well enough to count.
    NotRecorded,
    /// Fewer whole days than a settled run needs.
    TooShort,
    /// The rooms were still moving: the rooms whose daily means over the run's last days -
    /// as many as it is read over - lay further apart than the band, and how far they moved
    /// from the first of those days to the last, the most first.
    Settling { moved: Vec<(usize, f64)> },
    /// The rooms had settled from `days[from]` on.
    Settled { from: usize },
}

/// What a settled run says.
#[derive(Debug, Clone, PartialEq)]
pub struct Settled {
    /// How many days it was read over: the last ones of the run.
    pub days: usize,
    /// The outside's mean over them, in °C.
    pub outside: f64,
    /// Every room's mean over them, in the rooms file's order; `None` for a room not
    /// recorded in the run.
    pub rooms: Vec<Option<RoomResult>>,
    /// What every heating circuit's rooms say, in the circuits' order; `None` for a
    /// circuit none of whose rooms was recorded in the run.
    pub circuits: Vec<Option<CircuitReading>>,
}

impl Settled {
    /// Whether every circuit's rooms settled within the tolerance of its reference room.
    pub fn balanced(&self) -> bool {
        self.circuits.iter().flatten().all(CircuitReading::balanced)
    }
}

/// What one heating circuit's rooms say over a run's settled days.
#[derive(Debug, Clone, PartialEq)]
pub struct CircuitReading {
    /// The room the curve has to reach: the coldest against its target - of the circuit's
    /// radiator rooms, where it heats floors too.
    pub reference: usize,
    /// Whether the circuit heats radiators and floors alike, so the reference is the
    /// coldest radiator room.
    pub mixed: bool,
    /// How far apart its rooms settled against their targets, in K.
    pub spread: f64,
    /// The rooms more than the tolerance above the reference, the furthest first.
    pub throttle: Vec<usize>,
    /// The floors on a circuit with radiators more than the tolerance below the reference,
    /// the furthest first: their loops are opened further, rather than the curve raised.
    pub open: Vec<usize>,
    /// What its heating curve should do.
    pub curve: CurveChange,
    /// The supply its curve gave at the run's outside temperature, in °C.
    pub supply: f64,
    /// The supply that would have put the reference room on its target, in °C.
    pub needed: f64,
    /// How far the reference room sits below the next coldest that could have been it,
    /// against their targets, when that is [`FAR_BELOW`] or more.
    pub far_below: Option<f64>,
}

impl CircuitReading {
    /// Whether every room settled within the tolerance of the reference.
    pub fn balanced(&self) -> bool {
        self.throttle.is_empty() && self.open.is_empty()
    }
}

/// One room over a run's settled days.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoomResult {
    /// Its mean, in °C.
    pub temperature: f64,
    /// Its mean less its target, in K.
    pub deviation: f64,
    /// How far above its circuit's reference room it settled, against their targets, in K:
    /// below it, for a floor on a circuit with radiators, less than nothing.
    pub above_reference: f64,
    /// The supply its circuit would have had to give to put it on its target, its valve as
    /// it was, in °C.
    pub needed: f64,
}

/// What the heating curve should do after a run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurveChange {
    /// How far every room should move, in K: the coldest room's deviation turned round.
    pub rooms: f64,
    /// The Niveau change that moves them so far, in K, unrounded: what the coldest room
    /// needed from the supply, less what it got.
    pub niveau: f64,
    /// The Raumsoll change that moves the supply as far, in K, unrounded.
    pub raumsoll: f64,
    /// Whether the coldest room is within the tolerance of its target, so the curve fits.
    pub fits: bool,
}

/// One run, read.
#[derive(Debug, Clone, PartialEq)]
pub struct RunResult {
    pub run: Run,
    /// Its days that counted, in order.
    pub days: Vec<Day>,
    /// Its days up to the last on record that did not count: the outside thermometer or a
    /// room's covered too little of them.
    pub missed: Vec<NaiveDate>,
    /// Rooms not recorded on any day of the run, in the rooms file's order.
    pub unrecorded: Vec<usize>,
    /// The last day on record, when the run goes on beyond it - one still going, or one
    /// the database was copied before the end of.
    pub record_ends: Option<NaiveDate>,
    /// How far apart the outside's daily means lay over the run, in K.
    pub outside_range: Option<f64>,
    /// How many whole days that agree it is read over at least: more with a room heated
    /// from the floor.
    pub min_days: usize,
    pub status: Status,
    pub settled: Option<Settled>,
}

/// Read every run.
///
/// `heating` is how every room is heated, and `outside` and `rooms` are daily means, the
/// rooms in the rooms file's order; a day only counts where the outside and every room
/// recorded in the run covered enough of it.
pub fn analyse(
    runs: &Runs,
    heating: &[Heating],
    outside: &[DayMean],
    rooms: &[Vec<DayMean>],
    settings: Settings,
) -> Vec<RunResult> {
    let covered = |days: &[DayMean]| -> HashMap<DayNumber, f64> {
        days.iter()
            .filter(|day| day.coverage() >= settings.min_coverage)
            .map(|day| (day.day, day.mean))
            .collect()
    };
    let outside_by_day = covered(outside);
    let rooms_by_day: Vec<HashMap<DayNumber, f64>> =
        rooms.iter().map(|days| covered(days)).collect();
    let record_end = outside_by_day
        .keys()
        .max()
        .and_then(|day| day_to_date(*day));

    let house = House {
        circuits: &runs.circuits,
        heating,
    };
    runs.runs
        .iter()
        .map(|run| {
            analyse_run(
                run,
                house,
                &outside_by_day,
                &rooms_by_day,
                record_end,
                settings,
            )
        })
        .collect()
}

/// What the house is, as far as reading a run goes.
#[derive(Clone, Copy)]
struct House<'a> {
    circuits: &'a [Circuit],
    heating: &'a [Heating],
}

fn analyse_run(
    run: &Run,
    house: House<'_>,
    outside: &HashMap<DayNumber, f64>,
    rooms: &[HashMap<DayNumber, f64>],
    record_end: Option<NaiveDate>,
    settings: Settings,
) -> RunResult {
    let wanted_end = run.last_day.unwrap_or(NaiveDate::MAX);
    let end = match record_end {
        Some(record_end) => wanted_end.min(record_end),
        None => run.first_day.pred_opt().unwrap_or(run.first_day),
    };
    let record_ends = record_end.filter(|record_end| *record_end < wanted_end);
    let dates: Vec<NaiveDate> = run
        .first_day
        .iter_days()
        .take_while(|date| *date <= end)
        .collect();
    let number = |date: &NaiveDate| date.num_days_from_ce();

    // A room recorded on none of the run's days is left out of it, rather than leaving
    // every day out.
    let present: Vec<bool> = rooms
        .iter()
        .map(|room| dates.iter().any(|date| room.contains_key(&number(date))))
        .collect();
    let unrecorded = (0..rooms.len()).filter(|index| !present[*index]).collect();

    let mut days = Vec::with_capacity(dates.len());
    let mut missed = Vec::new();
    for date in &dates {
        let day = number(date);
        let Some(outside) = outside.get(&day) else {
            missed.push(*date);
            continue;
        };
        let means: Vec<Option<f64>> = rooms
            .iter()
            .zip(&present)
            .map(|(room, present)| present.then(|| room.get(&day).copied()).flatten())
            .collect();
        if means
            .iter()
            .zip(&present)
            .any(|(mean, present)| *present && mean.is_none())
        {
            missed.push(*date);
            continue;
        }
        days.push(Day {
            date: *date,
            outside: *outside,
            rooms: means,
        });
    }

    let outside_range = range(days.iter().map(|day| day.outside));
    let floors =
        (0..rooms.len()).any(|room| present[room] && house.heating[room] == Heating::Underfloor);
    let min_days = if floors {
        MIN_SETTLED_DAYS_UNDERFLOOR
    } else {
        MIN_SETTLED_DAYS
    };
    let status = status(&days, settings.settled_within, min_days);
    let settled = match status {
        Status::Settled { from } => settle(run, house, &days[from..], settings),
        _ => None,
    };
    RunResult {
        run: run.clone(),
        days,
        missed,
        unrecorded,
        record_ends,
        outside_range,
        min_days,
        status,
        settled,
    }
}

/// Largest less smallest, or `None` for nothing.
fn range(values: impl Iterator<Item = f64>) -> Option<f64> {
    values
        .fold(None, |extent, value| match extent {
            None => Some((value, value)),
            Some((low, high)) => Some((low.min(value), high.max(value))),
        })
        .map(|(low, high)| high - low)
}

/// Whether the rooms had settled, and from which day: the earliest day from which every
/// room's daily means stay within `band` up to the run's last, over `min_days` days at
/// least.
fn status(days: &[Day], band: f64, min_days: usize) -> Status {
    if days.is_empty() {
        return Status::NotRecorded;
    }
    if days.len() < min_days {
        return Status::TooShort;
    }
    let rooms = days[0].rooms.len();
    let agree = |tail: &[Day]| {
        (0..rooms).all(|room| {
            range(tail.iter().filter_map(|day| day.rooms[room])).is_none_or(|width| {
                // A hair over from rounding is still within.
                width <= band + 1e-9
            })
        })
    };
    if let Some(from) = (0..=days.len() - min_days).find(|from| agree(&days[*from..])) {
        return Status::Settled { from };
    }
    let tail = &days[days.len() - min_days..];
    let mut moved: Vec<(usize, f64)> = (0..rooms)
        .filter(|room| {
            range(tail.iter().filter_map(|day| day.rooms[*room]))
                .is_some_and(|width| width > band + 1e-9)
        })
        .filter_map(|room| Some((room, tail.last()?.rooms[room]? - tail.first()?.rooms[room]?)))
        .collect();
    moved.sort_by(|left, right| right.1.abs().total_cmp(&left.1.abs()));
    Status::Settling { moved }
}

/// What the settled days of a run say.
fn settle(run: &Run, house: House<'_>, days: &[Day], settings: Settings) -> Option<Settled> {
    let count = days.len() as f64;
    let outside = days.iter().map(|day| day.outside).sum::<f64>() / count;
    let rooms = days.first()?.rooms.len();
    let deviations: Vec<Option<f64>> = (0..rooms)
        .map(|room| {
            let means: Vec<f64> = days.iter().filter_map(|day| day.rooms[room]).collect();
            (!means.is_empty())
                .then(|| means.iter().sum::<f64>() / means.len() as f64 - run.targets[room])
        })
        .collect();
    let mut above = vec![0.0; rooms];
    let mut needed = vec![0.0; rooms];
    let circuits: Vec<Option<CircuitReading>> = house
        .circuits
        .iter()
        .zip(&run.heizkurven)
        .map(|(circuit, heizkurve)| {
            let reading = read_circuit(
                circuit,
                *heizkurve,
                house.heating,
                &deviations,
                &run.targets,
                outside,
                settings,
            )?;
            let lowest = deviations[reading.reference]?;
            for room in &circuit.rooms {
                if let Some(deviation) = deviations[*room] {
                    above[*room] = deviation - lowest;
                    needed[*room] = needed_supply(
                        *heizkurve,
                        reading.supply,
                        deviation,
                        run.targets[*room],
                        outside,
                        house.heating[*room],
                    );
                }
            }
            Some(reading)
        })
        .collect();
    if circuits.iter().all(Option::is_none) {
        return None;
    }
    let results = deviations
        .iter()
        .enumerate()
        .map(|(room, deviation)| {
            deviation.map(|deviation| RoomResult {
                temperature: deviation + run.targets[room],
                deviation,
                above_reference: above[room],
                needed: needed[room],
            })
        })
        .collect();
    Some(Settled {
        days: days.len(),
        outside,
        rooms: results,
        circuits,
    })
}

/// What one circuit's rooms say, or `None` where none of them was recorded.
fn read_circuit(
    circuit: &Circuit,
    heizkurve: Heizkurve,
    heating: &[Heating],
    deviations: &[Option<f64>],
    targets: &[f64],
    outside: f64,
    settings: Settings,
) -> Option<CircuitReading> {
    let recorded: Vec<(usize, f64)> = circuit
        .rooms
        .iter()
        .filter_map(|room| Some((*room, deviations[*room]?)))
        .collect();
    let radiators: Vec<(usize, f64)> = recorded
        .iter()
        .copied()
        .filter(|(room, _)| heating[*room] == Heating::Radiator)
        .collect();
    // The curve follows the radiators where the circuit has any: a floor on it is set at
    // its own loop.
    let mixed = !radiators.is_empty() && radiators.len() < recorded.len();
    let eligible = if radiators.is_empty() {
        &recorded
    } else {
        &radiators
    };
    let (reference, lowest) = eligible
        .iter()
        .copied()
        .min_by(|left, right| left.1.total_cmp(&right.1))?;

    let (low, high) = recorded
        .iter()
        .fold((lowest, lowest), |(low, high), (_, deviation)| {
            (low.min(*deviation), high.max(*deviation))
        });
    let furthest = |rooms: &mut Vec<usize>| {
        rooms.sort_by(|left, right| {
            let away = |room: &usize| (deviations[*room].unwrap_or(lowest) - lowest).abs();
            away(right).total_cmp(&away(left))
        });
    };
    let mut throttle: Vec<usize> = recorded
        .iter()
        .filter(|(_, deviation)| deviation - lowest > settings.tolerance)
        .map(|(room, _)| *room)
        .collect();
    furthest(&mut throttle);
    let mut open: Vec<usize> = recorded
        .iter()
        .filter(|(_, deviation)| lowest - deviation > settings.tolerance)
        .map(|(room, _)| *room)
        .collect();
    furthest(&mut open);
    let next = eligible
        .iter()
        .filter(|(room, _)| *room != reference)
        .map(|(_, deviation)| deviation - lowest)
        .fold(f64::INFINITY, f64::min);
    let far_below = (next.is_finite() && next >= FAR_BELOW).then_some(next);

    let supply = heizkurve.supply(outside);
    let niveau = needed_supply(
        heizkurve,
        supply,
        lowest,
        targets[reference],
        outside,
        heating[reference],
    ) - supply;
    Some(CircuitReading {
        reference,
        mixed,
        spread: high - low,
        throttle,
        open,
        curve: CurveChange {
            rooms: -lowest,
            niveau,
            raumsoll: heizkurve.raumsoll_change(niveau, outside),
            fits: lowest.abs() <= settings.tolerance,
        },
        supply,
        needed: supply + niveau,
        far_below,
    })
}

/// The supply that would have put a room `deviation` off its `target` on it, given that
/// the curve gave `supply`: from how its heating settles it, or where that cannot tell - a
/// room no warmer than outside - from what a kelvin of Raumsoll moves.
fn needed_supply(
    heizkurve: Heizkurve,
    supply: f64,
    deviation: f64,
    target: f64,
    outside: f64,
    heating: Heating,
) -> f64 {
    curve::needed_supply(supply, target + deviation, target, outside, heating)
        .unwrap_or_else(|| supply + heizkurve.niveau_change(-deviation, outside))
}

/// What one settled run needed from the curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    /// The run's number.
    pub run: usize,
    /// The curve it ran on.
    pub heizkurve: Heizkurve,
    /// Its outside temperature, in °C.
    pub outside: f64,
    /// The supply its curve gave, in °C.
    pub supply: f64,
    /// The supply that would have put the reference room on its target, in °C - or, were
    /// it not recorded in the run, the run's coldest room.
    pub needed: f64,
    /// Its coldest room against its target, of those the curve could be set for.
    pub coldest: usize,
    /// How far the reference room settled above that one, against their targets, in K.
    pub above_coldest: f64,
    /// Whether the reference room was recorded in the run, so the curve can be read from
    /// it.
    pub used: bool,
}

/// The heating curve the runs ask for.
#[derive(Debug, Clone, PartialEq)]
pub enum Suggestion {
    /// No run has settled yet.
    Waiting,
    /// The runs so far tell the level only: the curve's slope kept, its level moved to the
    /// latest run's need. `disagree` when runs far enough apart outside gave a slope no
    /// Vitotronic can be set to.
    Level {
        curve: Heizkurve,
        from: usize,
        disagree: bool,
    },
    /// Slope and level both, through the runs read; `outside_spread` is how far apart they
    /// lay outside, in K.
    Fit {
        curve: Heizkurve,
        runs: Vec<usize>,
        outside_spread: f64,
    },
}

/// One circuit's heating curve as the runs read it.
#[derive(Debug, Clone, PartialEq)]
pub struct CurveReading {
    /// The circuit, by its place in the runs file's order.
    pub circuit: usize,
    /// The curve set now: the latest run's.
    pub now: Heizkurve,
    /// The run it is set in.
    pub now_run: usize,
    /// The room the curve is set for: the coldest against its target in the first run
    /// that settled, with every valve open if the balancing began as it should.
    pub reference: Option<usize>,
    /// What every settled run needed.
    pub points: Vec<Point>,
    pub suggestion: Suggestion,
}

/// Read every circuit's curve, in the circuits' order.
pub fn read_curves(results: &[RunResult], circuits: usize) -> Vec<CurveReading> {
    (0..circuits)
        .filter_map(|circuit| read_curve(results, circuit))
        .collect()
}

/// Read the curve `circuit` wants from what its reference room needed in every settled
/// run.
///
/// Balanced or not, a run says what the reference room needed with its valve open, which
/// it keeps all through the balancing. Another room settling colder - a valve throttled a
/// little too far, or a mild run moving the rooms apart - changes nothing about that; the
/// report names it. Only a run without the reference room on record is left out.
pub fn read_curve(results: &[RunResult], circuit: usize) -> Option<CurveReading> {
    let latest = results.last()?;
    let now = latest.run.heizkurven[circuit];
    let reading = |result: &RunResult| -> Option<CircuitReading> {
        result.settled.as_ref()?.circuits[circuit].clone()
    };
    let reference = results
        .iter()
        .find_map(|result| reading(result).map(|reading| reading.reference));
    let points: Vec<Point> = results
        .iter()
        .filter_map(|result| {
            let settled = result.settled.as_ref()?;
            let reading = reading(result)?;
            let own =
                reference.and_then(|reference| settled.rooms.get(reference).copied().flatten());
            Some(Point {
                run: result.run.number,
                heizkurve: result.run.heizkurven[circuit],
                outside: settled.outside,
                supply: reading.supply,
                needed: own.map_or(reading.needed, |room| room.needed),
                coldest: reading.reference,
                above_coldest: own.map_or(0.0, |room| room.above_reference),
                used: own.is_some(),
            })
        })
        .collect();
    let used: Vec<&Point> = points.iter().filter(|point| point.used).collect();
    let rounded = |neigung: f64, niveau: f64| Heizkurve {
        neigung: curve::round_neigung(neigung),
        niveau: curve::round_niveau(niveau),
        raumsoll: now.raumsoll,
    };
    let level = |disagree: bool| {
        let last = used.last().expect("a run to read the level from");
        Suggestion::Level {
            curve: rounded(
                now.neigung,
                curve::niveau_through(now.neigung, now.raumsoll, last.outside, last.needed),
            ),
            from: last.run,
            disagree,
        }
    };
    let suggestion = if used.is_empty() {
        Suggestion::Waiting
    } else {
        let outside_spread = range(used.iter().map(|point| point.outside)).unwrap_or(0.0);
        if used.len() >= 2 && outside_spread >= MIN_OUTSIDE_SPREAD {
            let needs: Vec<(f64, f64)> = used
                .iter()
                .map(|point| (point.outside, point.needed))
                .collect();
            match curve::fit(&needs, now.raumsoll) {
                Some((neigung, niveau))
                    if curve::NEIGUNG.contains(&curve::round_neigung(neigung))
                        && curve::NIVEAU.contains(&curve::round_niveau(niveau)) =>
                {
                    Suggestion::Fit {
                        curve: rounded(neigung, niveau),
                        runs: used.iter().map(|point| point.run).collect(),
                        outside_spread,
                    }
                }
                _ => level(true),
            }
        } else {
            level(false)
        }
    };
    Some(CurveReading {
        circuit,
        now,
        now_run: latest.run.number,
        reference,
        points,
        suggestion,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::DEFAULT_RAUMSOLL;

    fn date(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    fn curve(neigung: f64, niveau: f64) -> Heizkurve {
        Heizkurve {
            neigung,
            niveau,
            raumsoll: DEFAULT_RAUMSOLL,
        }
    }

    /// A run on one circuit, on Neigung 1.4 and Niveau 0.
    fn run(number: usize, first: &str, last: Option<&str>, targets: &[f64]) -> Run {
        Run {
            number,
            first_day: date(first),
            last_day: last.map(date),
            heizkurven: vec![curve(1.4, 0.0)],
            raumsoll_given: vec![false],
            targets: targets.to_vec(),
            comment: String::new(),
        }
    }

    /// The runs, on one circuit heating every room.
    fn one_circuit(runs: Vec<Run>) -> Runs {
        Runs {
            circuits: vec![Circuit {
                name: "Heating circuit".to_string(),
                rooms: (0..runs[0].targets.len()).collect(),
            }],
            runs,
        }
    }

    /// Read runs on one circuit of radiators.
    fn radiators(runs: Vec<Run>, outside: &[DayMean], rooms: &[Vec<DayMean>]) -> Vec<RunResult> {
        let heating = vec![Heating::Radiator; rooms.len()];
        analyse(&one_circuit(runs), &heating, outside, rooms, SETTINGS)
    }

    /// Whole days from `first` on, one mean per day.
    fn days(first: &str, means: &[f64]) -> Vec<DayMean> {
        date(first)
            .iter_days()
            .zip(means)
            .map(|(date, mean)| DayMean {
                day: date.num_days_from_ce(),
                mean: *mean,
                covered_seconds: 86_400.0,
                day_seconds: 86_400.0,
            })
            .collect()
    }

    const SETTINGS: Settings = Settings {
        tolerance: 0.5,
        settled_within: 0.4,
        min_coverage: 0.9,
    };

    fn only(settled: &Settled) -> &CircuitReading {
        settled.circuits[0].as_ref().unwrap()
    }

    #[test]
    fn a_run_is_read_over_its_last_days_that_agree() {
        // The living room warms over two days and settles; the bedroom is there from the
        // start.
        let outside = days("2025-01-06", &[0.0, -0.5, 0.2, 0.1, -0.2]);
        let living = days("2025-01-06", &[21.5, 22.6, 23.0, 23.1, 23.0]);
        let bedroom = days("2025-01-06", &[19.0, 19.1, 19.0, 19.0, 19.1]);
        let results = radiators(
            vec![run(1, "2025-01-06", Some("2025-01-10"), &[21.0, 18.0])],
            &outside,
            &[living, bedroom],
        );
        let result = &results[0];
        assert_eq!(result.days.len(), 5);
        assert_eq!(result.min_days, MIN_SETTLED_DAYS);
        assert_eq!(result.status, Status::Settled { from: 2 });
        let settled = result.settled.as_ref().unwrap();
        assert_eq!(settled.days, 3);
        assert!((settled.outside - (0.2 + 0.1 - 0.2) / 3.0).abs() < 1e-9);
        let living = settled.rooms[0].unwrap();
        assert!((living.temperature - 23.033_333).abs() < 1e-5);
        assert!((living.deviation - 2.033_333).abs() < 1e-5);
        assert!((living.above_reference - 1.0).abs() < 1e-5);
        // The bedroom is coldest against its target, the living room a kelvin above it.
        let circuit = only(settled);
        assert_eq!(circuit.reference, 1);
        assert!(!circuit.mixed);
        assert!((circuit.spread - 1.0).abs() < 1e-5);
        assert_eq!(circuit.throttle, [0]);
        assert!(circuit.open.is_empty());
        assert!(!settled.balanced());
        // Even the coldest room is a kelvin over: the curve comes down for it.
        assert!(!circuit.curve.fits);
        assert!((circuit.curve.rooms + 1.033_333).abs() < 1e-5);
        assert!(circuit.curve.niveau < -2.0, "{}", circuit.curve.niveau);
        assert!((circuit.needed - circuit.supply - circuit.curve.niveau).abs() < 1e-9);
        assert_eq!(circuit.far_below, None);
    }

    #[test]
    fn rooms_still_moving_are_named_with_how_far() {
        let outside = days("2025-01-06", &[0.0, 0.0, 0.0]);
        let living = days("2025-01-06", &[21.0, 22.0, 22.9]);
        let bedroom = days("2025-01-06", &[19.0, 19.1, 19.0]);
        let result = &radiators(
            vec![run(1, "2025-01-06", None, &[21.0, 18.0])],
            &outside,
            &[living, bedroom],
        )[0];
        match &result.status {
            Status::Settling { moved } => {
                assert_eq!(moved.len(), 1);
                assert_eq!(moved[0].0, 0);
                assert!((moved[0].1 - 0.9).abs() < 1e-9);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(result.settled, None);
        assert_eq!(result.record_ends, Some(date("2025-01-08")), "still going");
    }

    #[test]
    fn a_short_or_unrecorded_run_says_so() {
        let outside = days("2025-01-06", &[0.0, 0.0]);
        let living = days("2025-01-06", &[21.0, 21.0]);
        let results = radiators(
            vec![
                run(1, "2025-01-06", Some("2025-01-06"), &[21.0]),
                run(2, "2025-02-01", Some("2025-02-03"), &[21.0]),
            ],
            &outside,
            std::slice::from_ref(&living),
        );
        assert_eq!(results[0].status, Status::TooShort);
        assert_eq!(results[1].status, Status::NotRecorded);
        assert!(
            results[1].missed.is_empty(),
            "beyond the record, not missed"
        );
        assert_eq!(results[1].record_ends, Some(date("2025-01-07")));
    }

    #[test]
    fn a_day_a_room_missed_is_left_out_and_a_room_never_recorded_is_named() {
        let outside = days("2025-01-06", &[0.0, 0.0, 0.0, 0.0]);
        let mut living = days("2025-01-06", &[21.0, 21.0, 21.0, 21.0]);
        living[1].covered_seconds = 3_600.0;
        let result = &radiators(
            vec![run(1, "2025-01-06", Some("2025-01-09"), &[21.0, 18.0])],
            &outside,
            &[living, Vec::new()],
        )[0];
        assert_eq!(result.missed, [date("2025-01-07")]);
        assert_eq!(result.days.len(), 3);
        assert_eq!(result.unrecorded, [1]);
        let settled = result.settled.as_ref().unwrap();
        assert_eq!(settled.rooms[1], None);
        assert_eq!(only(settled).reference, 0);
        assert!(settled.balanced());
        assert!(only(settled).curve.fits);
    }

    #[test]
    fn a_coldest_room_far_below_the_rest_is_flagged() {
        let outside = days("2025-01-06", &[0.0, 0.0, 0.0]);
        let result = &radiators(
            vec![run(
                1,
                "2025-01-06",
                Some("2025-01-08"),
                &[20.0, 20.0, 20.0],
            )],
            &outside,
            &[
                days("2025-01-06", &[21.0; 3]),
                days("2025-01-06", &[21.2; 3]),
                days("2025-01-06", &[19.0; 3]),
            ],
        )[0];
        let circuit = only(result.settled.as_ref().unwrap());
        assert_eq!(circuit.reference, 2);
        assert!((circuit.far_below.unwrap() - 2.0).abs() < 1e-9);
        assert_eq!(circuit.throttle, [1, 0], "the furthest first");
    }

    #[test]
    fn a_floor_on_a_circuit_with_radiators_is_set_at_its_loop() {
        // Living room and bedroom on radiators; the bathroom's floor on the same circuit,
        // colder than either, and the kitchen's warmer.
        let outside = days("2025-01-06", &[0.0; 4]);
        let rooms = [
            days("2025-01-06", &[21.5; 4]),
            days("2025-01-06", &[19.5; 4]),
            days("2025-01-06", &[20.8; 4]),
            days("2025-01-06", &[19.0; 4]),
        ];
        let heating = [
            Heating::Radiator,
            Heating::Underfloor,
            Heating::Radiator,
            Heating::Underfloor,
        ];
        let runs = one_circuit(vec![run(
            1,
            "2025-01-06",
            Some("2025-01-09"),
            &[21.0, 18.0, 18.0, 21.0],
        )]);
        let result = &analyse(&runs, &heating, &outside, &rooms, SETTINGS)[0];
        assert_eq!(result.min_days, MIN_SETTLED_DAYS_UNDERFLOOR);
        let settled = result.settled.as_ref().unwrap();
        let circuit = only(settled);
        // The curve follows the radiators: the living room, half a kelvin over, is the
        // reference, though the bathroom is two kelvin under.
        assert!(circuit.mixed);
        assert_eq!(circuit.reference, 0);
        assert!(circuit.curve.fits);
        // The kitchen's floor is 1 K above it and the bedroom 2.3 K: both throttled; the
        // bathroom's floor 2.5 K below it is opened further.
        assert_eq!(circuit.throttle, [2, 1]);
        assert_eq!(circuit.open, [3]);
        assert!((settled.rooms[3].unwrap().above_reference + 2.5).abs() < 1e-9);
        assert!((circuit.spread - 4.8).abs() < 1e-9, "{}", circuit.spread);
        assert!(!settled.balanced());
    }

    #[test]
    fn a_floor_takes_three_days_that_agree() {
        // A room creeping up a quarter of a kelvin a day: two days agree, three do not.
        let outside = days("2025-01-06", &[0.0; 5]);
        let rooms = [days("2025-01-06", &[20.0, 20.5, 20.75, 21.0, 21.25])];
        let runs = one_circuit(vec![run(1, "2025-01-06", Some("2025-01-10"), &[21.0])]);
        let radiator = &analyse(&runs, &[Heating::Radiator], &outside, &rooms, SETTINGS)[0];
        assert_eq!(radiator.status, Status::Settled { from: 3 });
        let floor = &analyse(&runs, &[Heating::Underfloor], &outside, &rooms, SETTINGS)[0];
        assert!(
            matches!(floor.status, Status::Settling { .. }),
            "{:?}",
            floor.status
        );
    }

    #[test]
    fn every_circuit_is_read_against_its_own_curve() {
        // Radiators in the living room and bedroom on Neigung 1.4; floors in the kitchen
        // and bathroom on a mixer circuit at 0.6.
        let outside = days("2025-01-06", &[0.0; 4]);
        let rooms = [
            days("2025-01-06", &[21.3; 4]),
            days("2025-01-06", &[20.3; 4]),
            days("2025-01-06", &[18.5; 4]),
            days("2025-01-06", &[21.6; 4]),
        ];
        let heating = [
            Heating::Radiator,
            Heating::Underfloor,
            Heating::Radiator,
            Heating::Underfloor,
        ];
        let mut first = run(
            1,
            "2025-01-06",
            Some("2025-01-09"),
            &[21.0, 20.0, 18.0, 22.0],
        );
        first.heizkurven = vec![curve(1.4, 0.0), curve(0.6, 0.0)];
        first.raumsoll_given = vec![false, false];
        let runs = Runs {
            circuits: vec![
                Circuit {
                    name: "Radiators".to_string(),
                    rooms: vec![0, 2],
                },
                Circuit {
                    name: "Underfloor".to_string(),
                    rooms: vec![1, 3],
                },
            ],
            runs: vec![first],
        };
        let result = &analyse(&runs, &heating, &outside, &rooms, SETTINGS)[0];
        let settled = result.settled.as_ref().unwrap();
        let radiators = settled.circuits[0].as_ref().unwrap();
        let floors = settled.circuits[1].as_ref().unwrap();
        // Each circuit's coldest room against its target, and each its own spread.
        assert_eq!((radiators.reference, floors.reference), (0, 3));
        assert!(!radiators.mixed && !floors.mixed);
        assert!((settled.rooms[2].unwrap().above_reference - 0.2).abs() < 1e-9);
        assert!((settled.rooms[1].unwrap().above_reference - 0.7).abs() < 1e-9);
        assert_eq!(floors.throttle, [1]);
        assert!(radiators.throttle.is_empty());
        // Each against its own curve: the mixer circuit's supply is its own.
        assert!((radiators.supply - curve(1.4, 0.0).supply(0.0)).abs() < 1e-9);
        assert!((floors.supply - curve(0.6, 0.0).supply(0.0)).abs() < 1e-9);
        let needed =
            curve::needed_supply(floors.supply, 21.6, 22.0, 0.0, Heating::Underfloor).unwrap();
        assert!((floors.needed - needed).abs() < 1e-9);
        assert!(floors.curve.fits && radiators.curve.fits);
    }

    /// A settled run at `outside` on one circuit of five rooms, whose coldest room is
    /// `coldest` and in which room 4 - when recorded - needed `needed` from the curve.
    fn settled_run(number: usize, outside: f64, needed: f64, coldest: usize) -> RunResult {
        let base = run(number, "2025-01-06", Some("2025-01-08"), &[20.0; 5]);
        let room = |above: f64| {
            Some(RoomResult {
                temperature: 20.0,
                deviation: 0.0,
                above_reference: above,
                needed,
            })
        };
        let mut rooms = vec![room(0.0); 5];
        rooms[coldest] = room(0.0);
        if coldest != 4 {
            rooms[4] = room(0.3);
        }
        RunResult {
            run: base.clone(),
            days: Vec::new(),
            missed: Vec::new(),
            unrecorded: Vec::new(),
            record_ends: None,
            outside_range: Some(0.0),
            min_days: MIN_SETTLED_DAYS,
            status: Status::Settled { from: 0 },
            settled: Some(Settled {
                days: 2,
                outside,
                rooms,
                circuits: vec![Some(CircuitReading {
                    reference: coldest,
                    mixed: false,
                    spread: 0.0,
                    throttle: Vec::new(),
                    open: Vec::new(),
                    curve: CurveChange {
                        rooms: 0.0,
                        niveau: 0.0,
                        raumsoll: 0.0,
                        fits: true,
                    },
                    supply: base.heizkurven[0].supply(outside),
                    needed,
                    far_below: None,
                })],
            }),
        }
    }

    #[test]
    fn runs_far_enough_apart_give_slope_and_level() {
        let truth = curve(1.1, -1.0);
        // The second run lost the reference room's thermometer; the third settled another
        // room a little colder, which changes nothing about what the reference needed.
        let mut lost = settled_run(2, -1.0, 60.0, 0);
        lost.settled.as_mut().unwrap().rooms[4] = None;
        let results = [
            settled_run(1, 0.0, truth.supply(0.0), 4),
            lost,
            settled_run(3, 7.0, truth.supply(7.0), 1),
        ];
        let reading = read_curve(&results, 0).unwrap();
        assert_eq!(reading.circuit, 0);
        assert_eq!(reading.now_run, 3);
        assert_eq!(
            reading.reference,
            Some(4),
            "the first settled run's coldest room"
        );
        assert_eq!(reading.points.len(), 3);
        assert!(!reading.points[1].used);
        assert!(reading.points[2].used);
        assert_eq!(reading.points[2].coldest, 1);
        assert!((reading.points[2].above_coldest - 0.3).abs() < 1e-9);
        match reading.suggestion {
            Suggestion::Fit {
                curve,
                runs,
                outside_spread,
            } => {
                assert_eq!((curve.neigung, curve.niveau), (1.1, -1.0));
                assert_eq!(runs, [1, 3], "a run without the reference room is not read");
                assert_eq!(outside_spread, 7.0);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(read_curves(&results, 1).len(), 1);
    }

    #[test]
    fn runs_at_one_outside_temperature_tell_the_level_only() {
        let results = [settled_run(1, 0.0, 47.0, 0), settled_run(2, 2.0, 45.0, 0)];
        match read_curve(&results, 0).unwrap().suggestion {
            Suggestion::Level {
                curve,
                from,
                disagree,
            } => {
                assert_eq!(from, 2);
                assert!(!disagree);
                assert_eq!(curve.neigung, 1.4, "the slope kept");
                let expected = curve::niveau_through(1.4, 20.0, 2.0, 45.0).round();
                assert_eq!(curve.niveau, expected);
            }
            other => panic!("{other:?}"),
        }
        let mut unsettled = settled_run(1, 0.0, 47.0, 0);
        unsettled.settled = None;
        unsettled.status = Status::TooShort;
        let reading = read_curve(&[unsettled], 0).unwrap();
        assert_eq!(reading.suggestion, Suggestion::Waiting);
        assert_eq!(reading.reference, None);
        assert_eq!(read_curve(&[], 0), None);
    }

    #[test]
    fn runs_asking_for_an_impossible_slope_fall_back_to_the_level() {
        // Milder outside, yet more supply needed: no slope fits that.
        let results = [settled_run(1, 0.0, 40.0, 0), settled_run(2, 8.0, 50.0, 0)];
        match read_curve(&results, 0).unwrap().suggestion {
            Suggestion::Level { disagree, from, .. } => {
                assert!(disagree);
                assert_eq!(from, 2);
            }
            other => panic!("{other:?}"),
        }
    }
}
