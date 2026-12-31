//! Every run read from the rooms' daily means: the days that count, the days the house
//! had settled on, and what they say.
//!
//! With every valve open, two things decide how warm a room settles: the Heizkurve, which
//! every room follows alike, and how much of the water its own valve lets through. So the
//! rooms' deviations from their targets come apart into two:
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
//! A house heating radiators and floors on the one curve - a floor fed through a return
//! temperature limiter, say - is set for its radiators: the reference is the coldest
//! radiator room, and a floor loop is opened or throttled to match.
//!
//! The lowest curve that heats every room is the one the coldest room needs, so a radiator
//! too small for the curve wanted pushes it up for the whole house. Every run says what
//! its reference room costs: how much less supply the next coldest would need. A room the
//! runs file lists as undersupplied is never the reference: the curve is set for the
//! others, and it is named as short of its target.
//!
//! Where the runs file says how every valve and floor loop was set, every settled run also
//! says where to set them for the next one: [`advice`](crate::advice).

use std::collections::HashMap;

use chrono::{Datelike, NaiveDate};

use ha_recorder::timeutil::{DayNumber, day_to_date};
use ha_rooms::daily::DayMean;
use ha_rooms::rooms::Heating;

use crate::advice::{self, Next};
use crate::curve::{self, Heizkurve};
use crate::runs::Run;
use crate::valves::Valve;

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
/// A reference room costing this much more supply than the next coldest, in K, is worth
/// asking about: is its radiator too small for the supply wanted?
pub const COSTLY: f64 = 2.0;

/// The thresholds the runs are judged by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// How far apart rooms may settle against their targets and count as balanced, and
    /// how far the coldest may sit from its target before the curve should move, in K.
    pub tolerance: f64,
    /// How far a room's daily means may stray over the days a run is read over for the room
    /// to count as settled, in K.
    pub settled_within: f64,
    /// How many whole days a run is read over at least: enough to show a room still
    /// creeping a little each day.
    pub settled_days: usize,
    /// How far every room must have come towards where it settles for the run to count
    /// towards the Heizkurve and how the valves act, as a share: 0.8 for 80% of the way.
    pub min_settled: f64,
    /// How much of a day a thermometer must cover for the day to count; less is data
    /// missing.
    pub min_coverage: f64,
    /// The last day `--to` reads, if it gives one: a run going on beyond it is read up to
    /// it, as one still going.
    pub until: Option<NaiveDate>,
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
    /// Fewer whole days than a run is read over.
    TooShort,
    /// Data is missing from the run, so it is not read: see [`RunResult::data_missing`].
    DataMissing,
    /// Read over `days[from..]`: the days from which every room's daily means stayed within
    /// the band, or else the last ones, as many as a run is read over. How settled the
    /// rooms were by then is [`Settled::settling`].
    Read { from: usize },
}

/// What a run says, read over its last days - as settled as its rooms were by then.
#[derive(Debug, Clone, PartialEq)]
pub struct Settled {
    /// How far the rooms had come towards where they settle.
    pub settling: Settling,
    /// How many days it was read over: the last ones of the run.
    pub days: usize,
    /// The outside's mean over them, in °C.
    pub outside: f64,
    /// Every room's mean over them, in the rooms file's order; `None` for a room not
    /// recorded in the run.
    pub rooms: Vec<Option<RoomResult>>,
    /// The room the curve has to reach: the coldest against its target - of the radiator
    /// rooms, where the house heats floors too.
    pub reference: usize,
    /// Whether the house heats radiators and floors alike, so the reference is the coldest
    /// radiator room.
    pub mixed: bool,
    /// How far apart the rooms settled against their targets, in K.
    pub spread: f64,
    /// The rooms more than the tolerance above the reference, the furthest first.
    pub throttle: Vec<usize>,
    /// The floors more than the tolerance below a radiator reference, the furthest first:
    /// their loops are opened further, rather than the curve raised.
    pub open: Vec<usize>,
    /// The rooms listed as undersupplied that were recorded in the run.
    pub undersupplied: Vec<usize>,
    /// Those more than the tolerance below the reference, the furthest first: short of their
    /// targets once the curve puts the reference on its own.
    pub short: Vec<usize>,
    /// What setting the curve for the reference room costs, where another room could set it.
    pub cost: Option<Cost>,
    /// What the Heizkurve should do.
    pub curve: CurveChange,
    /// The supply the run's curve gave at its outside temperature, in °C.
    pub supply: f64,
    /// The supply that would have put the reference room on its target, in °C.
    pub needed: f64,
    /// How far the reference room sits below the next coldest that could have been it,
    /// against their targets, when that is [`FAR_BELOW`] or more.
    pub far_below: Option<f64>,
    /// What to do with every room's valve or floor loop before the next run, in the rooms
    /// file's order; `None` for a room not recorded in the run.
    pub next: Vec<Option<Next>>,
}

/// How far a run's rooms had come towards where they settle, over the days it is read
/// over.
///
/// A room whose daily means stayed within the band over those days has settled. One that
/// did not is read by how it was slowing: a room settles by closing the same share of the
/// way left every day, so its daily means from the run's first day on follow
/// `settles + (first - settles) · ratio^day`, and the closest such curve says where it was
/// heading, how far it still had to go and what share of the way it had come.
#[derive(Debug, Clone, PartialEq)]
pub struct Settling {
    /// Every room's, in the rooms file's order; `None` for a room not recorded in the run.
    pub rooms: Vec<Option<RoomSettling>>,
    /// The slowest room's share of the way: 1 when every room had settled.
    pub share: f64,
    /// The slowest room, unless every room had settled.
    pub slowest: Option<usize>,
    /// The room whose daily means lay furthest apart over the days read, unless every room
    /// stayed within the band.
    pub widest: Option<usize>,
    /// Whether the run is settled enough to count towards the Heizkurve and how the valves
    /// act: its share at least the `min_settled` of [`Settings`].
    pub enough: bool,
    /// The slowest room's share of the way by its curve alone, rooms within the band
    /// included: how far a run settled outright had come, for a feeling of what
    /// `min_settled` asks. 1 when no room moved further than the band all told.
    pub curve_share: f64,
    /// The room that share is of, unless it is 1.
    pub curve_slowest: Option<usize>,
}

/// How far one room had come towards where it settles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoomSettling {
    /// How far its daily means lay apart over the days read, in K.
    pub range: f64,
    /// How far it still had to go from its mean over those days, in K: less than nothing
    /// for cooler.
    pub to_go: f64,
    /// The share of the way it had come from the run's first day: 1 when settled.
    pub share: f64,
    /// Where it was heading, in °C: its daily means come closer to it every day.
    pub settles_at: f64,
    /// Where the curve its daily means follow starts, on the run's first day, in °C.
    pub first: f64,
    /// The share of the way left it keeps every day: 0 for a room there the next day.
    pub ratio: f64,
    /// How far its curve says it still had to go, in K, for a room within the band too:
    /// [`to_go`](Self::to_go) for one that was not.
    pub curve_to_go: f64,
    /// The share of the way its curve says it had come, for a room within the band too:
    /// [`share`](Self::share) for one that was not.
    pub curve_share: f64,
}

impl RoomSettling {
    /// A room that had settled at `settles_at`, its daily means over the days read `range`
    /// apart.
    pub fn settled(range: f64, settles_at: f64) -> RoomSettling {
        RoomSettling {
            range,
            to_go: 0.0,
            share: 1.0,
            settles_at,
            first: settles_at,
            ratio: 0.0,
            curve_to_go: 0.0,
            curve_share: 1.0,
        }
    }

    /// Where the curve its daily means follow stands on `day`, counted from the run's first
    /// as 0, in °C.
    pub fn at(&self, day: usize) -> f64 {
        self.settles_at + (self.first - self.settles_at) * self.ratio.powi(day as i32)
    }

    /// The share of the way it would have come, read over the `days` ending on `last`, by
    /// the curve it follows.
    pub fn share_on(&self, last: usize, days: usize) -> f64 {
        if (self.first - self.settles_at).abs() < 1e-12 {
            return 1.0;
        }
        let from = (last + 1).saturating_sub(days);
        let left = (from..=last)
            .map(|day| self.ratio.powi(day as i32))
            .sum::<f64>()
            / (last + 1 - from) as f64;
        1.0 - left
    }

    /// The first day a run read over `days` would have it `min_settled` of the way, by the
    /// curve it follows, counted from the run's first as 0; `None` beyond two months.
    pub fn counts_on(&self, days: usize, min_settled: f64) -> Option<usize> {
        (days.saturating_sub(1)..days + 60)
            .find(|last| self.share_on(*last, days) >= min_settled - 1e-9)
    }
}

/// The slowest a room is taken to settle: it closes at least this share of the way left
/// every day. Slower than that, and a room is moving with the weather rather than settling.
const SLOWEST_RATIO: f64 = 0.9;

impl Settled {
    /// Whether every room settled within the tolerance of the reference, but those listed
    /// as undersupplied below it.
    pub fn balanced(&self) -> bool {
        self.throttle.is_empty() && self.open.is_empty()
    }
}

/// What setting the curve for the reference room costs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cost {
    /// The room the curve would be set for without the reference: the next coldest of those
    /// that could set it.
    pub next: usize,
    /// How much more supply the reference needed than that room would, in K.
    pub supply: f64,
}

/// One room over a run's settled days.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoomResult {
    /// Its mean, in °C.
    pub temperature: f64,
    /// Its mean less its target, in K.
    pub deviation: f64,
    /// How far above the reference room it settled, against their targets, in K: below it,
    /// for a floor in a house with radiators, less than nothing.
    pub above_reference: f64,
    /// The supply the curve would have had to give to put it on its target, its valve as it
    /// was, in °C.
    pub needed: f64,
}

/// What the Heizkurve should do after a run.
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

/// A day of a run that a thermometer covered too little of.
#[derive(Debug, Clone, PartialEq)]
pub struct MissedDay {
    pub date: NaiveDate,
    /// The outside's mean, or `None` where its thermometer covered too little of the day.
    pub outside: Option<f64>,
    /// Every room's mean, in the rooms file's order: `None` where its thermometer covered
    /// too little of the day, or has no reading on any day of the run.
    pub rooms: Vec<Option<f64>>,
    /// The rooms recorded in the run whose thermometers covered too little of the day.
    pub short: Vec<usize>,
}

/// One run, read.
#[derive(Debug, Clone, PartialEq)]
pub struct RunResult {
    pub run: Run,
    /// Its days that counted, in order.
    pub days: Vec<Day>,
    /// Its days up to the last read that a thermometer covered too little of.
    pub missed: Vec<MissedDay>,
    /// Rooms with no reading on any day of the run read, in the rooms file's order.
    pub unrecorded: Vec<usize>,
    /// The last day on record, when the run goes on beyond it - one still going, or one
    /// the database was copied before the end of.
    pub record_ends: Option<NaiveDate>,
    /// The last day `--to` reads, when the run goes on beyond it.
    pub until: Option<NaiveDate>,
    /// How far apart the outside's daily means lay over the run, in K.
    pub outside_range: Option<f64>,
    /// How many whole days that agree it is read over at least.
    pub min_days: usize,
    pub status: Status,
    pub settled: Option<Settled>,
}

impl RunResult {
    /// Whether the run is still going as far as it is read: written down without a last
    /// day, or going on beyond `--to`.
    pub fn still_going(&self) -> bool {
        self.run.last_day.is_none() || self.until.is_some()
    }

    /// The last day on record, when the database ends before a run that has ended.
    pub fn ends_early(&self) -> Option<NaiveDate> {
        self.record_ends.filter(|_| !self.still_going())
    }

    /// Whether data is missing from the run: a day a thermometer covered too little of, a
    /// room with no reading at all, or a database that ends before the run did. A run with
    /// data missing is not read - its means would not be the rooms' own.
    pub fn data_missing(&self) -> bool {
        !self.missed.is_empty() || !self.unrecorded.is_empty() || self.ends_early().is_some()
    }
}

/// Read every run.
///
/// `heating` is how every room is heated, `valve` the radiators' valve body, and `outside`
/// and `rooms` are daily means, the rooms in the rooms file's order; a day only counts where
/// the outside and every room recorded in the run covered enough of it.
pub fn analyse(
    runs: &[Run],
    heating: &[Heating],
    valve: Valve,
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

    let mut results: Vec<RunResult> = runs
        .iter()
        .map(|run| {
            analyse_run(
                run,
                heating,
                &outside_by_day,
                &rooms_by_day,
                record_end,
                settings,
            )
        })
        .collect();
    advice::advise(&mut results, heating, valve);
    results
}

fn analyse_run(
    run: &Run,
    heating: &[Heating],
    outside: &HashMap<DayNumber, f64>,
    rooms: &[HashMap<DayNumber, f64>],
    record_end: Option<NaiveDate>,
    settings: Settings,
) -> RunResult {
    let wanted_end = run.last_day.unwrap_or(NaiveDate::MAX);
    // --to cuts a run short as if it were still going.
    let until = settings.until.filter(|until| *until < wanted_end);
    let read_end = until.unwrap_or(wanted_end);
    let end = match record_end {
        Some(record_end) => read_end.min(record_end),
        None => run.first_day.pred_opt().unwrap_or(run.first_day),
    };
    let record_ends = record_end.filter(|record_end| *record_end < read_end);
    let dates: Vec<NaiveDate> = run
        .first_day
        .iter_days()
        .take_while(|date| *date <= end)
        .collect();
    let number = |date: &NaiveDate| date.num_days_from_ce();

    // A room recorded on none of the run's days is named once rather than on every day.
    let present: Vec<bool> = rooms
        .iter()
        .map(|room| dates.iter().any(|date| room.contains_key(&number(date))))
        .collect();
    let unrecorded = if dates.is_empty() {
        Vec::new()
    } else {
        (0..rooms.len()).filter(|index| !present[*index]).collect()
    };

    let mut days = Vec::with_capacity(dates.len());
    let mut missed = Vec::new();
    for date in &dates {
        let day = number(date);
        let means: Vec<Option<f64>> = rooms
            .iter()
            .zip(&present)
            .map(|(room, present)| present.then(|| room.get(&day).copied()).flatten())
            .collect();
        let short: Vec<usize> = (0..rooms.len())
            .filter(|room| present[*room] && means[*room].is_none())
            .collect();
        match outside.get(&day) {
            Some(outside) if short.is_empty() => days.push(Day {
                date: *date,
                outside: *outside,
                rooms: means,
            }),
            outside => missed.push(MissedDay {
                date: *date,
                outside: outside.copied(),
                rooms: means,
                short,
            }),
        }
    }

    let outside_range = range(days.iter().map(|day| day.outside));
    let min_days = settings.settled_days;
    let mut result = RunResult {
        run: run.clone(),
        days,
        missed,
        unrecorded,
        record_ends,
        until,
        outside_range,
        min_days,
        status: Status::NotRecorded,
        settled: None,
    };
    // A run with data missing is not read at all.
    if result.data_missing() {
        result.status = Status::DataMissing;
        return result;
    }
    result.status = status(&result.days, settings.settled_within, min_days);
    if let Status::Read { from } = result.status {
        result.settled = settle(run, heating, &result.days, from, settings);
    }
    result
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

/// Which days a run is read over: from the earliest day from which every room's daily
/// means stay within `band` up to the run's last, over `min_days` days at least, or else
/// its last `min_days` days.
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
    let from = (0..=days.len() - min_days)
        .find(|from| agree(&days[*from..]))
        .unwrap_or(days.len() - min_days);
    Status::Read { from }
}

/// How far every room had come towards where it settles by `days[from..]`.
fn settling(days: &[Day], from: usize, settings: Settings) -> Settling {
    let rooms: Vec<Option<RoomSettling>> = (0..days[0].rooms.len())
        .map(|room| {
            let means: Vec<f64> = days
                .iter()
                .map(|day| day.rooms[room])
                .collect::<Option<_>>()?;
            Some(room_settling(&means, from, settings.settled_within))
        })
        .collect();
    let slowest = rooms
        .iter()
        .enumerate()
        .filter_map(|(room, settling)| Some((room, (*settling)?)))
        .filter(|(_, settling)| settling.share < 1.0)
        .min_by(|left, right| left.1.share.total_cmp(&right.1.share))
        .map(|(room, _)| room);
    let widest = rooms
        .iter()
        .enumerate()
        .filter_map(|(room, settling)| Some((room, (*settling)?)))
        .filter(|(_, settling)| settling.range > settings.settled_within + 1e-9)
        .max_by(|left, right| left.1.range.total_cmp(&right.1.range))
        .map(|(room, _)| room);
    let share = slowest
        .and_then(|room| rooms[room])
        .map_or(1.0, |settling| settling.share);
    let curve_slowest = rooms
        .iter()
        .enumerate()
        .filter_map(|(room, settling)| Some((room, (*settling)?)))
        .filter(|(_, settling)| settling.curve_share < 1.0)
        .min_by(|left, right| left.1.curve_share.total_cmp(&right.1.curve_share))
        .map(|(room, _)| room);
    let curve_share = curve_slowest
        .and_then(|room| rooms[room])
        .map_or(1.0, |settling| settling.curve_share);
    Settling {
        rooms,
        share,
        slowest,
        widest,
        // A hair under from rounding is still enough.
        enough: share >= settings.min_settled - 1e-9,
        curve_share,
        curve_slowest,
    }
}

/// How far a room whose daily means from the run's first day were `means` had come towards
/// where it settles by `means[from..]`, the days read.
fn room_settling(means: &[f64], from: usize, band: f64) -> RoomSettling {
    let read = &means[from..];
    let range = range(read.iter().copied()).unwrap_or(0.0);
    // Its own mean over the days read: the figure it is read at.
    let reading = read.iter().sum::<f64>() / read.len() as f64;
    let settled = RoomSettling::settled(range, reading);
    // The closest curve `settles + moves · ratio^day`, by least squares: for every ratio
    // tried, `settles` and `moves` are a straight line through the means against
    // `ratio^day`.
    const STEPS: u32 = 180;
    let count = means.len() as f64;
    let mean = means.iter().sum::<f64>() / count;
    let (mut settles_at, mut moves, mut ratio, mut least) = (mean, 0.0, 0.0, f64::INFINITY);
    for step in 0..=STEPS {
        let tried = SLOWEST_RATIO * f64::from(step) / f64::from(STEPS);
        let powers: Vec<f64> = (0..means.len()).map(|day| tried.powi(day as i32)).collect();
        let mean_power = powers.iter().sum::<f64>() / count;
        let spread: f64 = powers
            .iter()
            .map(|power| (power - mean_power).powi(2))
            .sum();
        if spread < 1e-12 {
            continue;
        }
        let slope = powers
            .iter()
            .zip(means)
            .map(|(power, value)| (power - mean_power) * (value - mean))
            .sum::<f64>()
            / spread;
        let level = mean - slope * mean_power;
        let misfit: f64 = powers
            .iter()
            .zip(means)
            .map(|(power, value)| (value - level - slope * power).powi(2))
            .sum();
        if misfit < least - 1e-12 {
            (settles_at, moves, ratio, least) = (level, slope, tried, misfit);
        }
    }
    // A room that moved less than the band all told has settled as far as anyone can tell:
    // its means only follow the weather.
    if moves.abs() <= band {
        return settled;
    }
    // The curve says where the room started and where it settles; its reading says how far
    // along it was.
    let to_go = settles_at - reading;
    let share = (1.0 - (reading - settles_at) / moves).clamp(0.0, 1.0);
    // Means that stayed within the band are settled whatever the curve says: the last
    // tenths of a kelvin are as much the weather as the room. The curve's figures stay, to
    // say how far it had come.
    if range <= band + 1e-9 {
        return RoomSettling {
            curve_to_go: to_go,
            curve_share: share,
            ..settled
        };
    }
    RoomSettling {
        range,
        to_go,
        share,
        settles_at,
        first: settles_at + moves,
        ratio,
        curve_to_go: to_go,
        curve_share: share,
    }
}

/// What the days a run is read over, `days[from..]`, say.
fn settle(
    run: &Run,
    heating: &[Heating],
    days: &[Day],
    from: usize,
    settings: Settings,
) -> Option<Settled> {
    let settling = settling(days, from, settings);
    let days = &days[from..];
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
    let recorded: Vec<(usize, f64)> = deviations
        .iter()
        .enumerate()
        .filter_map(|(room, deviation)| Some((room, (*deviation)?)))
        .collect();
    let mixed = recorded
        .iter()
        .any(|(room, _)| heating[*room] == Heating::Radiator)
        && recorded
            .iter()
            .any(|(room, _)| heating[*room] == Heating::Underfloor);
    // A room listed as undersupplied never sets the curve - unless every room is listed.
    let undersupplied: Vec<usize> = recorded
        .iter()
        .map(|(room, _)| *room)
        .filter(|room| run.undersupplied.contains(room))
        .collect();
    let candidates: Vec<(usize, f64)> = match recorded
        .iter()
        .copied()
        .filter(|(room, _)| !undersupplied.contains(room))
        .collect::<Vec<_>>()
    {
        listed if listed.is_empty() => recorded.clone(),
        listed => listed,
    };
    // The curve follows the radiators where the house has any: a floor is set at its own
    // loop.
    let radiators: Vec<(usize, f64)> = candidates
        .iter()
        .copied()
        .filter(|(room, _)| heating[*room] == Heating::Radiator)
        .collect();
    let eligible = if radiators.is_empty() {
        &candidates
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
    let below: Vec<usize> = recorded
        .iter()
        .filter(|(_, deviation)| lowest - deviation > settings.tolerance)
        .map(|(room, _)| *room)
        .collect();
    let (mut short, mut open): (Vec<usize>, Vec<usize>) = below
        .into_iter()
        .partition(|room| undersupplied.contains(room));
    furthest(&mut short);
    furthest(&mut open);
    let next = eligible
        .iter()
        .copied()
        .filter(|(room, _)| *room != reference)
        .min_by(|left, right| left.1.total_cmp(&right.1));
    let far_below = next
        .map(|(_, deviation)| deviation - lowest)
        .filter(|apart| *apart >= FAR_BELOW);

    let heizkurve = run.heizkurve;
    let supply = heizkurve.supply(outside);
    let needed_by = |room: usize, deviation: f64| {
        needed_supply(
            heizkurve,
            supply,
            deviation,
            run.targets[room],
            outside,
            heating[room],
        )
    };
    let niveau = needed_by(reference, lowest) - supply;
    let cost = next.map(|(room, deviation)| Cost {
        next: room,
        supply: needed_by(reference, lowest) - needed_by(room, deviation),
    });
    let results = deviations
        .iter()
        .enumerate()
        .map(|(room, deviation)| {
            deviation.map(|deviation| RoomResult {
                temperature: deviation + run.targets[room],
                deviation,
                above_reference: deviation - lowest,
                needed: needed_by(room, deviation),
            })
        })
        .collect();
    Some(Settled {
        settling,
        days: days.len(),
        outside,
        rooms: results,
        reference,
        mixed,
        spread: high - low,
        throttle,
        open,
        undersupplied,
        short,
        cost,
        curve: CurveChange {
            rooms: -lowest,
            niveau,
            raumsoll: heizkurve.raumsoll_change(niveau, outside),
            fits: lowest.abs() <= settings.tolerance,
        },
        supply,
        needed: supply + niveau,
        far_below,
        next: vec![None; rooms],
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

/// The Heizkurve the runs ask for.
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

/// The Heizkurve as the runs read it.
#[derive(Debug, Clone, PartialEq)]
pub struct CurveReading {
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

/// Read the curve the house wants from what its reference room needed in every settled
/// run.
///
/// Balanced or not, a run says what the reference room needed with its valve open, which
/// it keeps all through the balancing. Another room settling colder - a valve throttled a
/// little too far, or a mild run moving the rooms apart - changes nothing about that; the
/// report names it. Only a run without the reference room on record is left out.
pub fn read_curve(results: &[RunResult]) -> Option<CurveReading> {
    let latest = results.last()?;
    let now = latest.run.heizkurve;
    // Only a run settled enough says what the curve should be.
    fn enough(result: &RunResult) -> Option<&Settled> {
        result
            .settled
            .as_ref()
            .filter(|settled| settled.settling.enough)
    }
    let reference = results
        .iter()
        .find_map(|result| enough(result).map(|settled| settled.reference));
    let points: Vec<Point> = results
        .iter()
        .filter_map(|result| {
            let settled = enough(result)?;
            let own =
                reference.and_then(|reference| settled.rooms.get(reference).copied().flatten());
            Some(Point {
                run: result.run.number,
                heizkurve: result.run.heizkurve,
                outside: settled.outside,
                supply: settled.supply,
                needed: own.map_or(settled.needed, |room| room.needed),
                coldest: settled.reference,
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

    /// A run on Neigung 1.4 and Niveau 0.
    fn run(number: usize, first: &str, last: Option<&str>, targets: &[f64]) -> Run {
        Run {
            number,
            first_day: date(first),
            last_day: last.map(date),
            heizkurve: curve(1.4, 0.0),
            raumsoll_given: false,
            targets: targets.to_vec(),
            undersupplied: Vec::new(),
            settings: vec![None; targets.len()],
            changed: Vec::new(),
            comment: String::new(),
        }
    }

    /// Read runs in a house of radiators.
    fn radiators(runs: Vec<Run>, outside: &[DayMean], rooms: &[Vec<DayMean>]) -> Vec<RunResult> {
        let heating = vec![Heating::Radiator; rooms.len()];
        analyse(&runs, &heating, Valve::RaN15, outside, rooms, SETTINGS)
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
        settled_days: 3,
        min_settled: 0.8,
        min_coverage: 0.9,
        until: None,
    };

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
        assert_eq!(result.min_days, 3);
        assert_eq!(result.status, Status::Read { from: 2 });
        let settled = result.settled.as_ref().unwrap();
        assert_eq!(settled.days, 3);
        // Every room's daily means within the band: settled all the way.
        assert_eq!(settled.settling.share, 1.0);
        assert!(settled.settling.enough);
        assert_eq!(settled.settling.slowest, None);
        assert!((settled.outside - (0.2 + 0.1 - 0.2) / 3.0).abs() < 1e-9);
        let living = settled.rooms[0].unwrap();
        assert!((living.temperature - 23.033_333).abs() < 1e-5);
        assert!((living.deviation - 2.033_333).abs() < 1e-5);
        assert!((living.above_reference - 1.0).abs() < 1e-5);
        // The bedroom is coldest against its target, the living room a kelvin above it.
        assert_eq!(settled.reference, 1);
        assert!(!settled.mixed);
        assert!((settled.spread - 1.0).abs() < 1e-5);
        assert_eq!(settled.throttle, [0]);
        assert!(settled.open.is_empty());
        assert!(!settled.balanced());
        // Even the coldest room is a kelvin over: the curve comes down for it.
        assert!(!settled.curve.fits);
        assert!((settled.curve.rooms + 1.033_333).abs() < 1e-5);
        assert!(settled.curve.niveau < -2.0, "{}", settled.curve.niveau);
        assert!((settled.needed - settled.supply - settled.curve.niveau).abs() < 1e-9);
        assert_eq!(settled.far_below, None);
    }

    #[test]
    fn a_run_still_moving_is_read_as_far_as_its_rooms_had_come() {
        // The living room warms from 21 °C towards 25 °C, closing a quarter of the way
        // left every day; the bedroom is there from the start.
        let outside = days("2025-01-06", &[0.0; 5]);
        let climb: Vec<f64> = (0..5).map(|day| 25.0 - 4.0 * 0.75_f64.powi(day)).collect();
        let living = days("2025-01-06", &climb);
        let bedroom = days("2025-01-06", &[19.0, 19.1, 19.0, 19.0, 19.1]);
        let result = &radiators(
            vec![run(1, "2025-01-06", None, &[21.0, 18.0])],
            &outside,
            &[living, bedroom],
        )[0];
        assert_eq!(result.record_ends, Some(date("2025-01-10")), "still going");
        // Read all the same, over its last three days.
        assert_eq!(result.status, Status::Read { from: 2 });
        let settled = result.settled.as_ref().expect("read while still moving");
        assert_eq!(settled.days, 3);
        assert_eq!(settled.throttle, [0], "the advice is there");
        let settling = &settled.settling;
        // Its means over those days lie 0.98 K apart; by how it was slowing it had come
        // 57% of the way from the first day, with 1.7 K still to go.
        let living = settling.rooms[0].unwrap();
        assert!((living.range - (climb[4] - climb[2])).abs() < 1e-9);
        assert!((living.share - 0.566).abs() < 0.01, "{}", living.share);
        assert!((living.to_go - 1.734).abs() < 0.03, "{}", living.to_go);
        let bedroom = settling.rooms[1].unwrap();
        assert_eq!((bedroom.share, bedroom.to_go), (1.0, 0.0));
        assert_eq!(settling.slowest, Some(0));
        assert_eq!(settling.widest, Some(0));
        assert_eq!(settling.share, living.share);
        assert!(!settling.enough, "short of 80%");
        // The curve it follows: from 21 °C on the first day towards 25 °C, keeping three
        // quarters of the way left every day.
        assert!(
            (living.settles_at - 25.0).abs() < 0.01,
            "{}",
            living.settles_at
        );
        assert!((living.first - 21.0).abs() < 0.01, "{}", living.first);
        assert!((living.ratio - 0.75).abs() < 1e-9, "{}", living.ratio);
        assert!((living.at(2) - climb[2]).abs() < 0.01);
        // Read over its last three days, it would have come far enough by the eighth day.
        assert!((living.share_on(4, 3) - living.share).abs() < 1e-9);
        assert_eq!(living.counts_on(3, 0.8), Some(7));
        // A settled room is where it settles from the first day on.
        assert_eq!(bedroom.counts_on(3, 0.8), Some(2));
        assert!((bedroom.settles_at - 19.033_333).abs() < 1e-5);
        assert_eq!(bedroom.at(0), bedroom.settles_at);
    }

    #[test]
    fn a_room_is_read_by_its_own_mean_and_heads_where_its_curve_does() {
        // The same climb, its last day a tenth warmer than the curve would have it.
        let outside = days("2025-01-06", &[0.0; 5]);
        let mut climb: Vec<f64> = (0..5).map(|day| 25.0 - 4.0 * 0.75_f64.powi(day)).collect();
        climb[4] += 0.1;
        let result = &radiators(
            vec![run(1, "2025-01-06", None, &[21.0])],
            &outside,
            &[days("2025-01-06", &climb)],
        )[0];
        let living = result.settled.as_ref().unwrap().settling.rooms[0].unwrap();
        // How far it still had to go and how far it had come are told from its mean over
        // the days read - the figure the report reads it at - against the curve's start and
        // end.
        let mean = climb[2..].iter().sum::<f64>() / 3.0;
        assert!((living.to_go - (living.settles_at - mean)).abs() < 1e-9);
        let share = (mean - living.first) / (living.settles_at - living.first);
        assert!(
            (living.share - share).abs() < 1e-9,
            "{} {share}",
            living.share
        );
    }

    #[test]
    fn a_room_wobbling_with_the_weather_has_nowhere_to_go() {
        // Half a kelvin up and down, day after day: wider than the band, but no trend.
        let outside = days("2025-01-06", &[0.0, 0.5, 0.0, 0.5, 0.0]);
        let living = days("2025-01-06", &[21.0, 21.5, 21.0, 21.5, 21.0]);
        let result = &radiators(
            vec![run(1, "2025-01-06", Some("2025-01-10"), &[21.0])],
            &outside,
            std::slice::from_ref(&living),
        )[0];
        let settling = &result.settled.as_ref().unwrap().settling;
        let living = settling.rooms[0].unwrap();
        assert!((living.range - 0.5).abs() < 1e-9);
        assert!(living.to_go.abs() < 0.2, "{}", living.to_go);
        assert!(settling.share >= 0.8, "{}", settling.share);
        assert!(settling.enough);
    }

    #[test]
    fn a_run_settled_outright_still_says_how_far_its_rooms_had_come() {
        // The living room halves the way left to 23 °C every day: from the fourth day on its
        // means stay within the band, but it still had a little to go.
        let outside = days("2025-01-06", &[0.0; 7]);
        let living = days(
            "2025-01-06",
            &[21.0, 22.0, 22.5, 22.75, 22.875, 22.9375, 22.968_75],
        );
        let bedroom = days("2025-01-06", &[19.0, 19.1, 19.0, 19.1, 19.0, 19.1, 19.0]);
        let result = &radiators(
            vec![run(1, "2025-01-06", Some("2025-01-12"), &[21.0, 18.0])],
            &outside,
            &[living, bedroom],
        )[0];
        assert_eq!(result.status, Status::Read { from: 3 });
        let settling = &result.settled.as_ref().unwrap().settling;
        // Within the band, it counts as settled all the way ...
        assert_eq!(settling.share, 1.0);
        assert!(settling.enough);
        assert_eq!(settling.slowest, None);
        let living = settling.rooms[0].unwrap();
        assert_eq!((living.share, living.to_go), (1.0, 0.0));
        // ... and its curve says how far it had come: read at 22.88 °C, 0.12 K short of the
        // 23 °C it settles at, 94% of the 2 K it had to come.
        assert!((living.curve_to_go - 0.117_187_5).abs() < 1e-6);
        assert!((living.curve_share - 0.941_406_25).abs() < 1e-6);
        assert!((settling.curve_share - 0.941_406_25).abs() < 1e-6);
        assert_eq!(settling.curve_slowest, Some(0));
        // The bedroom never moved further than the band: nowhere to go.
        let bedroom = settling.rooms[1].unwrap();
        assert_eq!((bedroom.curve_share, bedroom.curve_to_go), (1.0, 0.0));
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
        // A run that has ended, after the database does: data missing.
        assert_eq!(results[1].status, Status::DataMissing);
        assert!(
            results[1].missed.is_empty(),
            "beyond the record, not missed"
        );
        assert!(results[1].unrecorded.is_empty());
        assert_eq!(results[1].ends_early(), Some(date("2025-01-07")));
        // One still going, with nothing on record yet: simply not recorded yet.
        let waiting = &radiators(
            vec![run(1, "2025-02-01", None, &[21.0])],
            &outside,
            std::slice::from_ref(&living),
        )[0];
        assert_eq!(waiting.status, Status::NotRecorded);
        assert!(!waiting.data_missing());
    }

    #[test]
    fn a_run_with_data_missing_is_not_read_and_says_what_is_missing() {
        let outside = days("2025-01-06", &[0.0, 0.0, 0.0, 0.0]);
        let mut living = days("2025-01-06", &[21.0, 21.0, 21.0, 21.0]);
        living[1].covered_seconds = 3_600.0;
        let result = &radiators(
            vec![run(1, "2025-01-06", Some("2025-01-09"), &[21.0, 18.0])],
            &outside,
            &[living, Vec::new()],
        )[0];
        assert_eq!(result.status, Status::DataMissing);
        assert!(result.data_missing());
        assert_eq!(result.settled, None, "not read");
        assert_eq!(
            result.missed,
            [MissedDay {
                date: date("2025-01-07"),
                outside: Some(0.0),
                rooms: vec![None, None],
                short: vec![0],
            }]
        );
        assert_eq!(result.unrecorded, [1]);
        assert_eq!(
            result.days.len(),
            3,
            "the days that counted are kept for the table"
        );
    }

    #[test]
    fn to_cuts_a_run_short_as_if_it_were_still_going() {
        let outside = days("2025-01-06", &[0.0; 4]);
        let living = days("2025-01-06", &[21.0; 4]);
        let runs = vec![run(1, "2025-01-06", Some("2025-01-12"), &[21.0])];
        let read = |until| {
            let settings = Settings { until, ..SETTINGS };
            analyse(
                &runs,
                &[Heating::Radiator],
                Valve::RaN15,
                &outside,
                std::slice::from_ref(&living),
                settings,
            )
            .remove(0)
        };
        // Read to the end of the record, the run ends after it: data missing.
        let whole = read(None);
        assert_eq!(whole.ends_early(), Some(date("2025-01-09")));
        assert_eq!(whole.status, Status::DataMissing);
        // --to ends the reading on the 9th: still going, and read.
        let cut = read(Some(date("2025-01-09")));
        assert_eq!(cut.until, Some(date("2025-01-09")));
        assert!(cut.still_going() && !cut.data_missing());
        assert_eq!(cut.status, Status::Read { from: 0 });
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
        let settled = result.settled.as_ref().unwrap();
        assert_eq!(settled.reference, 2);
        assert!((settled.far_below.unwrap() - 2.0).abs() < 1e-9);
        assert_eq!(settled.throttle, [1, 0], "the furthest first");
    }

    #[test]
    fn a_floor_in_a_house_with_radiators_is_set_at_its_loop() {
        // Living room and bedroom on radiators; the bathroom's floor on the same curve,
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
        let runs = vec![run(
            1,
            "2025-01-06",
            Some("2025-01-09"),
            &[21.0, 18.0, 18.0, 21.0],
        )];
        let result = &analyse(&runs, &heating, Valve::RaN15, &outside, &rooms, SETTINGS)[0];
        assert_eq!(result.min_days, 3);
        let settled = result.settled.as_ref().unwrap();
        // The curve follows the radiators: the living room, half a kelvin over, is the
        // reference, though the bathroom is two kelvin under.
        assert!(settled.mixed);
        assert_eq!(settled.reference, 0);
        assert!(settled.curve.fits);
        // The kitchen's floor is 1 K above it and the bedroom 2.3 K: both throttled; the
        // bathroom's floor 2.5 K below it is opened further.
        assert_eq!(settled.throttle, [2, 1]);
        assert_eq!(settled.open, [3]);
        assert!((settled.rooms[3].unwrap().above_reference + 2.5).abs() < 1e-9);
        assert!((settled.spread - 4.8).abs() < 1e-9, "{}", settled.spread);
        assert!(!settled.balanced());
    }

    #[test]
    fn a_room_listed_as_undersupplied_does_not_set_the_curve() {
        // The bathroom's radiator is too small: 1.8 K under, the living room 0.4 K over and
        // the kitchen 0.7 K.
        let outside = days("2025-01-06", &[0.0; 3]);
        let rooms = [
            days("2025-01-06", &[21.4; 3]),
            days("2025-01-06", &[21.2; 3]),
            days("2025-01-06", &[19.2; 3]),
        ];
        let heating = [Heating::Radiator; 3];
        let read = |listed: Vec<usize>| {
            let mut first = run(1, "2025-01-06", Some("2025-01-08"), &[21.0, 20.5, 21.0]);
            first.undersupplied = listed;
            analyse(&[first], &heating, Valve::RaN15, &outside, &rooms, SETTINGS)[0]
                .settled
                .clone()
                .unwrap()
        };
        // Unlisted, it sets the curve - the curve would rise by 1.8 K of room for it - and
        // what that costs is how much less supply the next coldest, the living room, needs.
        let unlisted = read(Vec::new());
        assert_eq!(unlisted.reference, 2);
        assert!(!unlisted.curve.fits && unlisted.curve.rooms > 1.7);
        assert_eq!(unlisted.throttle, [1, 0]);
        let cost = unlisted.cost.unwrap();
        assert_eq!(cost.next, 0);
        let living = unlisted.rooms[0].unwrap();
        assert!((cost.supply - (unlisted.needed - living.needed)).abs() < 1e-9);
        assert!(cost.supply > 4.0, "{}", cost.supply);
        // Listed, the living room sets it, the curve fits, and the bathroom is short by
        // 2.2 K.
        let listed = read(vec![2]);
        assert_eq!(listed.reference, 0);
        assert!(listed.curve.fits);
        assert!(listed.throttle.is_empty() && listed.open.is_empty());
        assert_eq!(listed.short, [2]);
        assert_eq!(listed.undersupplied, [2]);
        assert!((listed.rooms[2].unwrap().above_reference + 2.2).abs() < 1e-9);
        assert!(
            listed.balanced(),
            "a room listed as short does not unbalance the run"
        );
        assert_eq!(listed.cost.unwrap().next, 1);
    }

    #[test]
    fn three_days_that_agree_show_a_creep_two_would_hide() {
        // A room creeping up a quarter of a kelvin a day, radiator or floor alike: two days
        // agree, three do not.
        let outside = days("2025-01-06", &[0.0; 5]);
        let rooms = [days("2025-01-06", &[20.0, 20.5, 20.75, 21.0, 21.25])];
        let runs = vec![run(1, "2025-01-06", Some("2025-01-10"), &[21.0])];
        for heating in [Heating::Radiator, Heating::Underfloor] {
            let read = |settled_days| {
                let settings = Settings {
                    settled_days,
                    ..SETTINGS
                };
                analyse(&runs, &[heating], Valve::RaN15, &outside, &rooms, settings).remove(0)
            };
            let (two, three) = (read(2), read(3));
            assert_eq!(two.status, Status::Read { from: 3 }, "{heating:?}");
            assert_eq!(two.settled.unwrap().settling.share, 1.0);
            assert_eq!(three.status, Status::Read { from: 2 }, "{heating:?}");
            let creeping = three.settled.unwrap().settling;
            assert!(creeping.share < 0.8, "{heating:?}: {}", creeping.share);
            assert!(creeping.rooms[0].unwrap().to_go > 0.2, "{heating:?}");
        }
    }

    /// A settled run at `outside` in a house of five rooms, whose coldest room is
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
            until: None,
            outside_range: Some(0.0),
            min_days: 3,
            status: Status::Read { from: 0 },
            settled: Some(Settled {
                settling: Settling {
                    rooms: vec![Some(RoomSettling::settled(0.0, 20.0)); 5],
                    share: 1.0,
                    slowest: None,
                    widest: None,
                    enough: true,
                    curve_share: 1.0,
                    curve_slowest: None,
                },
                days: 2,
                outside,
                rooms,
                reference: coldest,
                mixed: false,
                spread: 0.0,
                throttle: Vec::new(),
                open: Vec::new(),
                undersupplied: Vec::new(),
                short: Vec::new(),
                cost: None,
                curve: CurveChange {
                    rooms: 0.0,
                    niveau: 0.0,
                    raumsoll: 0.0,
                    fits: true,
                },
                supply: base.heizkurve.supply(outside),
                needed,
                far_below: None,
                next: vec![None; 5],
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
        let reading = read_curve(&results).unwrap();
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
    }

    #[test]
    fn a_run_short_of_settled_enough_says_nothing_about_the_curve() {
        let truth = curve(1.1, -1.0);
        let mut moving = settled_run(2, 7.0, 70.0, 4);
        let settling = &mut moving.settled.as_mut().unwrap().settling;
        settling.share = 0.6;
        settling.enough = false;
        let results = [settled_run(1, 0.0, truth.supply(0.0), 4), moving];
        let reading = read_curve(&results).unwrap();
        assert_eq!(
            reading
                .points
                .iter()
                .map(|point| point.run)
                .collect::<Vec<_>>(),
            [1],
            "only the run settled enough is a point"
        );
        assert!(matches!(
            reading.suggestion,
            Suggestion::Level { from: 1, .. }
        ));
        // The first run settled enough sets the reference, too.
        let mut first = settled_run(1, 0.0, 47.0, 2);
        let settling = &mut first.settled.as_mut().unwrap().settling;
        settling.enough = false;
        let reading = read_curve(&[first, settled_run(2, 0.0, 47.0, 4)]).unwrap();
        assert_eq!(reading.reference, Some(4));
    }

    #[test]
    fn runs_at_one_outside_temperature_tell_the_level_only() {
        let results = [settled_run(1, 0.0, 47.0, 0), settled_run(2, 2.0, 45.0, 0)];
        match read_curve(&results).unwrap().suggestion {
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
        let reading = read_curve(&[unsettled]).unwrap();
        assert_eq!(reading.suggestion, Suggestion::Waiting);
        assert_eq!(reading.reference, None);
        assert_eq!(read_curve(&[]), None);
    }

    #[test]
    fn runs_asking_for_an_impossible_slope_fall_back_to_the_level() {
        // Milder outside, yet more supply needed: no slope fits that.
        let results = [settled_run(1, 0.0, 40.0, 0), settled_run(2, 8.0, 50.0, 0)];
        match read_curve(&results).unwrap().suggestion {
            Suggestion::Level { disagree, from, .. } => {
                assert!(disagree);
                assert_eq!(from, 2);
            }
            other => panic!("{other:?}"),
        }
    }
}
