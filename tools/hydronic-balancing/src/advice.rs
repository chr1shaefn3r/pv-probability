//! Where to set every valve and floor loop for the next run.
//!
//! A settled run says how far every room settled above the reference room, the one the
//! curve is set for. A room more than the tolerance above it is throttled until it would
//! settle level with it, against their targets; a room below it that the curve is not
//! raised for - a floor in a house with radiators, a room listed as undersupplied - is
//! opened until it would. The reference room itself is opened fully, unless the run is
//! balanced already. A run milder than [`MILD`] outside suggests nothing: the spread between
//! the rooms shifts with the weather, and the valves have to suit the cold.
//!
//! Where a room would settle at another setting follows from the radiator law the analysis
//! reads the rooms by. A room settles where what its heating gives off matches what it
//! loses, so `(room - outside) / (supply - room)^n` - its balance - is fixed by its
//! radiator, its walls and its valve, and moves with the [share](Response::share) of its
//! heat the valve lets out.
//!
//! How strongly a valve acts is read from the room's own runs once it has run at two
//! settings: its balance against the reference room's in every run, the reference's
//! taking up whatever moved every room alike - the weather, the sun, the curve. Until then
//! it is [assumed](Response::assumed), as acting more strongly than most valves do, so a
//! first step falls short rather than overshooting.

use ha_rooms::rooms::Heating;

use crate::analysis::{MILD, RunResult, Settled};
use crate::curve;
use crate::valves::{COOLINGS, Response, Setting, Valve};

/// What to do with a room's valve or floor loop before the next run.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// Leave it as it is.
    Keep,
    /// Set it elsewhere.
    Set(Change),
    /// It should move, but no run has said where it is set.
    Unknown,
    /// It should move, but it is as far as it goes already: the lowest presetting, N, or the
    /// end of a flow meter's scale.
    AtLimit,
}

/// A new setting for a room's valve or floor loop.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub from: Setting,
    pub to: Setting,
    /// How far the room would move, in K at the run's curve and weather: less than nothing
    /// for cooler.
    pub expected: f64,
    pub basis: Basis,
}

/// What a change's response is read from.
#[derive(Debug, Clone, PartialEq)]
pub enum Basis {
    /// The room has not run at another setting: the response is assumed.
    Guess,
    /// Read from how the room settled in these runs, at more than one setting.
    Measured(Vec<usize>),
    /// The room settled in these runs as no valve moves a room - too little, too far or the
    /// wrong way - so the response is assumed again.
    Unclear(Vec<usize>),
}

/// Fill in every settled run's advice, room by room, from that run and the ones before it -
/// what the report would have said right after it.
pub fn advise(results: &mut [RunResult], heating: &[Heating], valve: Valve) {
    let advice: Vec<Option<Vec<Option<Next>>>> = (0..results.len())
        .map(|index| {
            results[index]
                .settled
                .as_ref()
                .map(|settled| advise_run(&results[..=index], settled, heating, valve))
        })
        .collect();
    for (result, next) in results.iter_mut().zip(advice) {
        if let (Some(settled), Some(next)) = (result.settled.as_mut(), next) {
            settled.next = next;
        }
    }
}

/// The rooms whose valve or loop a settled run may move, in the order the report names
/// them: those to throttle, the furthest first, those to open, and the reference room.
pub fn order(settled: &Settled) -> Vec<usize> {
    let mut order: Vec<usize> = Vec::new();
    for room in settled
        .throttle
        .iter()
        .chain(&settled.open)
        .chain(&settled.short)
        .chain(std::iter::once(&settled.reference))
    {
        if !order.contains(room) {
            order.push(*room);
        }
    }
    order
}

/// The advice for the last of `results`, `settled`, room by room.
fn advise_run(
    results: &[RunResult],
    settled: &Settled,
    heating: &[Heating],
    valve: Valve,
) -> Vec<Option<Next>> {
    let run = &results[results.len() - 1].run;
    if settled.outside > MILD {
        return settled
            .rooms
            .iter()
            .map(|room| room.map(|_| Next::Keep))
            .collect();
    }
    // The room every other is read against: the reference of the first run settled enough,
    // as the curve is read.
    let anchor = results
        .iter()
        .find_map(|result| {
            result
                .settled
                .as_ref()
                .filter(|settled| settled.settling.enough)
                .map(|settled| settled.reference)
        })
        .unwrap_or(settled.reference);
    settled
        .rooms
        .iter()
        .enumerate()
        .map(|(room, result)| {
            let result = (*result)?;
            let level = settled.throttle.contains(&room)
                || settled.open.contains(&room)
                || settled.short.contains(&room);
            let aim = if room == settled.reference {
                // A radiator room the curve is set for keeps its valve fully open; a floor's
                // loop has no such end to open it to. A balanced run leaves it be.
                if heating[room] == Heating::Underfloor || settled.balanced() {
                    return Some(Next::Keep);
                }
                None
            } else if level {
                Some(result.temperature - result.above_reference)
            } else {
                return Some(Next::Keep);
            };
            let Some(from) = run.settings[room] else {
                return Some(if level { Next::Unknown } else { Next::Keep });
            };
            let (response, basis) = response(results, room, anchor, heating, valve);
            let at = Conditions {
                supply: settled.supply,
                outside: settled.outside,
                heating: heating[room],
                valve,
            };
            Some(match aim {
                // A room listed as undersupplied, open as far as it goes, is short as the
                // report says already.
                Some(aim) if settled.short.contains(&room) => {
                    match choose(from, response, at, result.temperature, aim, basis) {
                        Next::AtLimit => Next::Keep,
                        next => next,
                    }
                }
                Some(aim) => choose(from, response, at, result.temperature, aim, basis),
                None if from == Setting::Open => Next::Keep,
                None => match at.predict(response, from, Setting::Open, result.temperature) {
                    Some(room) => Next::Set(Change {
                        from,
                        to: Setting::Open,
                        expected: room - result.temperature,
                        basis,
                    }),
                    None => Next::Set(Change {
                        from,
                        to: Setting::Open,
                        expected: 0.0,
                        basis,
                    }),
                },
            })
        })
        .collect()
}

/// What a room's heating sees in a run.
#[derive(Debug, Clone, Copy)]
struct Conditions {
    supply: f64,
    outside: f64,
    heating: Heating,
    valve: Valve,
}

impl Conditions {
    /// Where a room that settled at `room` with its valve or loop at `from` would settle
    /// at `to`, in °C; `None` where its balance cannot be told.
    fn predict(self, response: Response, from: Setting, to: Setting, room: f64) -> Option<f64> {
        let balance = balance(self.supply, room, self.outside, self.heating)?;
        let moved = response.share(to, self.valve) / response.share(from, self.valve);
        Some(settles_at(
            balance * moved,
            self.supply,
            self.outside,
            self.heating,
        ))
    }
}

/// The setting that brings a room that settled at `room` closest to `aim`, of those that
/// move it that way at all; of two about as close, the smaller step.
fn choose(
    from: Setting,
    response: Response,
    at: Conditions,
    room: f64,
    aim: f64,
    basis: Basis,
) -> Next {
    let cooler = aim < room;
    let mut candidates: Vec<(Setting, f64)> = Setting::choices(at.heating)
        .into_iter()
        .filter(|to| {
            if cooler {
                to.less_than(from, at.valve)
            } else {
                to.more_than(from, at.valve)
            }
        })
        .filter_map(|to| Some((to, at.predict(response, from, to, room)?)))
        .collect();
    if candidates.is_empty() {
        return if at.predict(response, from, from, room).is_some() {
            Next::AtLimit
        } else {
            Next::Unknown
        };
    }
    // The smallest step first.
    if cooler {
        candidates.reverse();
    }
    let off = |settles: f64| (settles - aim).abs();
    let closest = candidates
        .iter()
        .map(|(_, settles)| off(*settles))
        .fold(f64::INFINITY, f64::min);
    let (to, settles) = candidates
        .into_iter()
        .find(|(_, settles)| off(*settles) <= closest + 0.05)
        .expect("the closest is among them");
    Next::Set(Change {
        from,
        to,
        expected: settles - room,
        basis,
    })
}

/// How strongly a room's valve or loop moves it, read from the runs it settled in at more
/// than one setting, against `anchor`, the room the curve is read from.
fn response(
    results: &[RunResult],
    room: usize,
    anchor: usize,
    heating: &[Heating],
    valve: Valve,
) -> (Response, Basis) {
    let assumed = Response::assumed(heating[room]);
    if room == anchor {
        return (assumed, Basis::Guess);
    }
    let anchor_now = results[results.len() - 1].run.settings[anchor];
    // Every run settled enough, not a mild one, with both rooms on record and the anchor set
    // as it is now: the room's setting, and the log of its balance against the anchor's. A
    // room still on its way has not moved as far as its valve will move it.
    let points: Vec<(usize, Setting, f64)> = results
        .iter()
        .filter(|result| result.run.settings[anchor] == anchor_now)
        .filter_map(|result| {
            let settled = result
                .settled
                .as_ref()
                .filter(|settled| settled.settling.enough && settled.outside <= MILD)?;
            let setting = result.run.settings[room]?;
            let own = settled.rooms[room]?;
            let other = settled.rooms[anchor]?;
            let own = balance(
                settled.supply,
                own.temperature,
                settled.outside,
                heating[room],
            )?;
            let other = balance(
                settled.supply,
                other.temperature,
                settled.outside,
                heating[anchor],
            )?;
            Some((result.run.number, setting, (own / other).ln()))
        })
        .collect();
    let mut settings: Vec<Setting> = Vec::new();
    for (_, setting, _) in &points {
        if !settings.contains(setting) {
            settings.push(*setting);
        }
    }
    if settings.len() < 2 {
        return (assumed, Basis::Guess);
    }
    let runs: Vec<usize> = points.iter().map(|(run, _, _)| *run).collect();

    // The response whose shares match the balances best, by least squares on their logs:
    // the room's own radiator and walls are a constant factor that drops out.
    let misfit = |response: Response| {
        let residuals: Vec<f64> = points
            .iter()
            .map(|(_, setting, balance)| balance - response.share(*setting, valve).ln())
            .collect();
        let mean = residuals.iter().sum::<f64>() / residuals.len() as f64;
        residuals
            .iter()
            .map(|residual| (residual - mean).powi(2))
            .sum::<f64>()
    };
    const STEPS: usize = 400;
    let (low, high) = (
        Response::cooling(*COOLINGS.start()).units.ln(),
        Response::cooling(*COOLINGS.end()).units.ln(),
    );
    let at = |step: usize| Response {
        units: (low + (high - low) * step as f64 / STEPS as f64).exp(),
    };
    let best = (0..=STEPS)
        .min_by(|left, right| misfit(at(*left)).total_cmp(&misfit(at(*right))))
        .expect("steps to try");
    if best == 0 || best == STEPS {
        (assumed, Basis::Unclear(runs))
    } else {
        (at(best), Basis::Measured(runs))
    }
}

/// A room's balance where it settled at `room`: what it loses to the outside for every
/// unit its heating gives off at the supply's excess over it, `(room - outside) / (supply -
/// room)^n`. `None` where that cannot be told: a room no warmer than the outside, or water
/// no warmer than the room.
fn balance(supply: f64, room: f64, outside: f64, heating: Heating) -> Option<f64> {
    let (excess, loss) = (supply - room, room - outside);
    (excess > 0.5 && loss > 0.5).then(|| loss / excess.powf(curve::exponent(heating)))
}

/// Where a room of `balance` settles at `supply` and `outside`, in °C.
fn settles_at(balance: f64, supply: f64, outside: f64, heating: Heating) -> f64 {
    let exponent = curve::exponent(heating);
    let (mut low, mut high) = (outside, supply);
    for _ in 0..80 {
        let room = (low + high) / 2.0;
        if (room - outside) / (supply - room).powf(exponent) < balance {
            low = room;
        } else {
            high = room;
        }
    }
    (low + high) / 2.0
}

#[cfg(test)]
mod tests {
    use chrono::{Datelike, NaiveDate};
    use ha_rooms::daily::DayMean;

    use super::*;
    use crate::analysis::{Settings, analyse};
    use crate::curve::Heizkurve;
    use crate::runs::Run;

    const AT: Conditions = Conditions {
        supply: 40.0,
        outside: 0.0,
        heating: Heating::Radiator,
        valve: Valve::RaN15,
    };

    #[test]
    fn a_room_settles_back_where_its_balance_says() {
        for heating in [Heating::Radiator, Heating::Underfloor] {
            let balance = balance(40.0, 21.0, 0.0, heating).unwrap();
            assert!((settles_at(balance, 40.0, 0.0, heating) - 21.0).abs() < 1e-9);
        }
        assert_eq!(balance(40.0, 39.8, 0.0, Heating::Radiator), None);
        assert_eq!(balance(40.0, 0.2, 0.0, Heating::Radiator), None);
    }

    #[test]
    fn a_throttled_valve_cools_its_room_and_the_closest_setting_is_chosen() {
        let response = Response::cooling(0.25);
        // Two kelvin too warm, at N.
        let Next::Set(change) = choose(Setting::Open, response, AT, 23.0, 21.0, Basis::Guess)
        else {
            panic!("a change");
        };
        assert_eq!(change.from, Setting::Open);
        let Setting::Preset(to) = change.to else {
            panic!("a presetting");
        };
        assert!((3.0..=5.0).contains(&to), "{to}");
        assert!((change.expected + 2.0).abs() < 0.4, "{}", change.expected);
        // Every other setting would land further from the aim.
        for other in Setting::choices(Heating::Radiator) {
            let settles = AT.predict(response, Setting::Open, other, 23.0).unwrap();
            assert!((settles - 21.0).abs() + 1e-9 >= (change.expected + 2.0).abs());
        }
    }

    #[test]
    fn a_valve_that_barely_acts_is_throttled_further() {
        let strong = Response::cooling(0.25);
        let weak = Response::cooling(0.08);
        let to = |response| match choose(Setting::Open, response, AT, 22.0, 21.0, Basis::Guess) {
            Next::Set(Change {
                to: Setting::Preset(to),
                ..
            }) => to,
            other => panic!("{other:?}"),
        };
        assert!(to(weak) < to(strong), "{} {}", to(weak), to(strong));
    }

    #[test]
    fn a_loop_is_opened_and_a_valve_at_its_end_says_so() {
        let floor = Conditions {
            heating: Heating::Underfloor,
            ..AT
        };
        let Next::Set(change) = choose(
            Setting::Flow(1.0),
            Response::cooling(0.5),
            floor,
            19.0,
            20.0,
            Basis::Guess,
        ) else {
            panic!("a change");
        };
        let Setting::Flow(flow) = change.to else {
            panic!("a flow");
        };
        assert!(flow > 1.0 && flow <= 5.0, "{flow}");
        assert!(change.expected > 0.5, "{}", change.expected);
        assert_eq!(
            choose(
                Setting::Open,
                Response::cooling(0.25),
                AT,
                19.0,
                20.0,
                Basis::Guess
            ),
            Next::AtLimit
        );
        assert_eq!(
            choose(
                Setting::Preset(1.0),
                Response::cooling(0.25),
                AT,
                23.0,
                21.0,
                Basis::Guess
            ),
            Next::AtLimit
        );
    }

    /// Five days of `mean` from `first` on.
    fn days(first: NaiveDate, mean: f64) -> Vec<DayMean> {
        first
            .iter_days()
            .take(5)
            .map(|date| DayMean {
                day: date.num_days_from_ce(),
                mean,
                covered_seconds: 86_400.0,
                day_seconds: 86_400.0,
            })
            .collect()
    }

    #[test]
    fn the_second_run_reads_how_strongly_a_valve_acts_and_lands_the_room() {
        let valve = Valve::RaN15;
        let radiator = Heating::Radiator;
        // The valve acts more weakly than assumed: its water barely cools at N.
        let truth = Response::cooling(0.1);
        let heizkurve = Heizkurve {
            neigung: 1.4,
            niveau: -4.0,
            raumsoll: 20.0,
        };
        let supply = heizkurve.supply(0.0);
        // The reference room on its target; the other's radiator keeps it 2 K above its own
        // with its valve at N.
        let strong =
            balance(supply, 22.0, 0.0, radiator).unwrap() / truth.share(Setting::Open, valve);
        let settle =
            |setting| settles_at(strong * truth.share(setting, valve), supply, 0.0, radiator);
        let settings = Settings {
            tolerance: 0.5,
            settled_within: 0.4,
            settled_days: 3,
            min_settled: 0.8,
            min_coverage: 0.9,
            until: None,
        };
        let (mut runs, mut outside, mut rooms) = (Vec::new(), Vec::new(), vec![Vec::new(); 2]);
        let mut setting = Setting::Open;
        let mut changes = Vec::new();
        for number in 1..=3 {
            let first = NaiveDate::from_ymd_opt(2025, 1, 6).unwrap()
                + chrono::Days::new(7 * (number as u64 - 1));
            runs.push(Run {
                number,
                first_day: first,
                last_day: Some(first + chrono::Days::new(4)),
                heizkurve,
                raumsoll_given: false,
                targets: vec![20.0, 20.0],
                undersupplied: Vec::new(),
                settings: vec![Some(Setting::Open), Some(setting)],
                changed: Vec::new(),
                comment: String::new(),
            });
            outside.extend(days(first, 0.0));
            rooms[0].extend(days(first, 20.0));
            rooms[1].extend(days(first, settle(setting)));
            let results = analyse(&runs, &[radiator; 2], valve, &outside, &rooms, settings);
            let settled = results[number - 1].settled.as_ref().unwrap();
            assert_eq!(settled.reference, 0);
            assert_eq!(settled.next[0], Some(Next::Keep), "fully open already");
            match &settled.next[1] {
                Some(Next::Set(change)) => {
                    setting = change.to;
                    changes.push(change.clone());
                }
                Some(Next::Keep) => break,
                other => panic!("run {number}: {other:?}"),
            }
        }
        assert_eq!(changes.len(), 2, "{changes:?}");
        // A first guess: aimed at the reference room, it falls short.
        assert_eq!(changes[0].basis, Basis::Guess);
        assert!((changes[0].expected + 2.0).abs() < 0.5, "{changes:?}");
        let first = settle(changes[0].to);
        assert!(first > 20.5, "still too warm: {first}");
        // Measured: the next step lands it.
        assert_eq!(changes[1].basis, Basis::Measured(vec![1, 2]));
        let second = settle(changes[1].to);
        assert!((second - 20.0).abs() < 0.5, "{second}");
        assert!(changes[1].to.less_than(changes[0].to, valve));
    }

    #[test]
    fn a_run_short_of_settled_enough_does_not_tell_how_a_valve_acts() {
        let valve = Valve::RaN15;
        let radiator = Heating::Radiator;
        let heizkurve = Heizkurve {
            neigung: 1.4,
            niveau: -4.0,
            raumsoll: 20.0,
        };
        let settings = Settings {
            tolerance: 0.5,
            settled_within: 0.4,
            settled_days: 3,
            min_settled: 0.8,
            min_coverage: 0.9,
            until: None,
        };
        let series = |first: NaiveDate, means: &[f64]| -> Vec<DayMean> {
            first
                .iter_days()
                .zip(means)
                .map(|(date, mean)| DayMean {
                    day: date.num_days_from_ce(),
                    mean: *mean,
                    covered_seconds: 86_400.0,
                    day_seconds: 86_400.0,
                })
                .collect()
        };
        let (first, second) = (
            NaiveDate::from_ymd_opt(2025, 1, 6).unwrap(),
            NaiveDate::from_ymd_opt(2025, 1, 13).unwrap(),
        );
        let run = |number, first_day: NaiveDate, setting| Run {
            number,
            first_day,
            last_day: Some(first_day + chrono::Days::new(4)),
            heizkurve,
            raumsoll_given: false,
            targets: vec![20.0, 20.0],
            undersupplied: Vec::new(),
            settings: vec![Some(Setting::Open), Some(setting)],
            changed: Vec::new(),
            comment: String::new(),
        };
        let runs = [
            run(1, first, Setting::Open),
            run(2, second, Setting::Preset(4.0)),
        ];
        // Settled at N in the first run; throttled in the second, and still on its way down
        // when it ended.
        let falling: Vec<f64> = (0..5)
            .map(|day| 22.0 - 2.5 * (1.0 - 0.8_f64.powi(day)))
            .collect();
        let outside = [series(first, &[0.0; 5]), series(second, &[0.0; 5])].concat();
        let rooms = [
            [series(first, &[20.0; 5]), series(second, &[20.0; 5])].concat(),
            [series(first, &[22.0; 5]), series(second, &falling)].concat(),
        ];
        let results = analyse(&runs, &[radiator; 2], valve, &outside, &rooms, settings);
        let settled = results[1].settled.as_ref().unwrap();
        assert!(!settled.settling.enough, "{}", settled.settling.share);
        match &settled.next[1] {
            Some(Next::Set(change)) => assert_eq!(
                change.basis,
                Basis::Guess,
                "how far it moved is not yet how far it will"
            ),
            other => panic!("{other:?}"),
        }
    }
}
