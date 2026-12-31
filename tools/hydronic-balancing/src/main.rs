//! Double-check a hydronic balancing done by hand, from a Home Assistant recorder database:
//! every run's rooms against their targets, what to throttle and where the Heizkurve
//! should go.

use std::fmt::Write as _;
use std::fs;
use std::time::Instant;

use anyhow::{Context, Result};
use chrono::NaiveDate;
use chrono_tz::Tz;
use clap::Parser;
use rayon::prelude::*;

use ha_recorder::Sample;
use ha_recorder::source::{LoadedSamples, SourceKind};
use ha_recorder::timeutil::{day_to_date, local_day, parse_local_date};
use ha_report::open_command;
use ha_rooms::daily::{DayMean, daily_means, room_days};
use ha_rooms::offset::{Finding, finding_lines};
use ha_rooms::read::{read_room_thermometer, read_thermometer};
use ha_rooms::rooms::House;

use hydronic_balancing::advice::{self, Next};
use hydronic_balancing::analysis::{
    COSTLY, CurveReading, MILD, RunResult, Settings, Status, Suggestion, analyse, read_curve,
};
use hydronic_balancing::cli::Args;
use hydronic_balancing::curve::{format_neigung, format_niveau, round_niveau};
use hydronic_balancing::report::{
    ReportOptions, date_range, format_celsius, format_kelvin, format_spread, joined, missing, page,
};
use hydronic_balancing::runs::{Run, Runs};
use hydronic_balancing::valves;

fn main() {
    match run() {
        Ok(Outcome::Read) => {}
        // The report is written, but a run in it is not read: that is an error too.
        Ok(Outcome::DataMissing) => std::process::exit(1),
        Err(error) => {
            eprintln!("Error: {error}");
            for cause in error.chain().skip(1) {
                eprintln!("  caused by: {cause}");
            }
            std::process::exit(1);
        }
    }
}

/// How a run of the tool ended, once the report is written.
enum Outcome {
    /// Every run could be read.
    Read,
    /// A run has data missing, and is not read.
    DataMissing,
}

fn run() -> Result<Outcome> {
    let args = Args::parse();
    let mut config = args.resolve()?;
    let tz = config.recorder.tz;

    if let Some(threads) = args.threads {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build_global()
            .context("failed to configure the worker threads")?;
    }

    let started = Instant::now();
    let conn = args.recorder.open(args.verbose > 0)?;
    if args.recorder.print_listing(&conn, tz)? {
        return Ok(Outcome::Read);
    }
    drop(conn);

    // Both files before the database, so a typo in either is reported in a moment rather
    // than after every thermometer has been read.
    let rooms_path = args.rooms.as_deref().expect("clap requires --rooms");
    let runs_path = args.runs.as_deref().expect("clap requires --runs");
    let house = House::read(rooms_path)?;
    let Runs { mut runs, valve } = Runs::read(runs_path, &house)?;

    // Only the runs' days are read, within --from and --to if given; a run wholly
    // outside them is left out.
    let Window { from, to, left_out } =
        window(&runs, config.recorder.from, config.recorder.to, tz)?;
    runs.retain(|run| !left_out.contains(&run.number));
    anyhow::ensure!(
        !runs.is_empty(),
        "every run in {} lies outside --from and --to",
        runs_path.display()
    );
    config.recorder.from = Some(from);
    config.recorder.to = to;

    // Every thermometer on a connection of its own, the outside one first, the rooms' in
    // the rooms file's order; a room's with its thermostat's offset taken back out.
    let mut thermometers: Vec<(&str, Option<String>)> = vec![(args.outside_entity(), None)];
    thermometers.extend(house.sensors().map(|(floor, room, sensor)| {
        (
            sensor,
            Some(if room.sensors.len() == 1 {
                format!("{} / {}", floor.name, room.name)
            } else {
                format!("{} / {}, {sensor}", floor.name, room.name)
            }),
        )
    }));
    let read_all: Vec<Result<Thermometer>> = thermometers
        .par_iter()
        .map(|(entity, label)| {
            let (loaded, finding) = match label {
                Some(label) => read_room_thermometer(&args.recorder, &config.recorder, entity)
                    .with_context(|| format!("reading the thermometer of {label}"))?,
                None => (
                    read_thermometer(&args.recorder, &config.recorder, entity)?,
                    None,
                ),
            };
            let days = daily_means(&loaded.samples, tz);
            Ok(Thermometer {
                loaded,
                days,
                finding,
            })
        })
        .collect();
    let mut read_all = read_all
        .into_iter()
        .collect::<Result<Vec<_>>>()?
        .into_iter();
    let outside = read_all.next().expect("the outside thermometer was read");

    let mut room_rows = 0;
    let mut rooms_days = Vec::with_capacity(house.room_count());
    let mut findings: Vec<(String, Finding)> = Vec::new();
    let mut thermostats = Vec::new();
    let mut room_notes = Vec::new();
    let mut partial: Vec<(String, u32, usize)> = Vec::new();
    for (floor, room) in house.rooms() {
        let label = format!("{} / {}", floor.name, room.name);
        let mut days = Vec::with_capacity(room.sensors.len());
        for sensor in &room.sensors {
            let thermometer = read_all.next().expect("one thermometer read per sensor");
            room_rows += thermometer.loaded.rows;
            days.push(thermometer.days);
            if let Some(finding) = thermometer.finding {
                let label = if room.sensors.len() == 1 {
                    label.clone()
                } else {
                    format!("{label}, {sensor}")
                };
                if let Finding::Corrected(correction) = &finding {
                    room_notes.push((
                        label.clone(),
                        format!(
                            "is read as its thermostat measured rather than as it reported: {}",
                            correction.sentence(tz)
                        ),
                    ));
                }
                if !thermostats.contains(&label) {
                    thermostats.push(label.clone());
                }
                findings.push((label, finding));
            }
        }
        let counted = room_days(&days, config.min_day_coverage);
        if room.sensors.len() > 1 {
            room_notes.insert(
                0,
                (
                    label.clone(),
                    format!(
                        "is the mean of its {} thermometers, {}, every one counting alike on the \
                         days it covered{}",
                        room.sensors.len(),
                        joined(&room.sensors),
                        match counted.partial_days {
                            0 => String::new(),
                            1 => "; on one day only some of them did".to_string(),
                            days => format!("; on {days} days only some of them did"),
                        }
                    ),
                ),
            );
        }
        if counted.partial_days > 0 {
            partial.push((label, counted.partial_days, room.sensors.len()));
        }
        rooms_days.push(counted.days);
    }
    if args.verbose > 0 {
        eprintln!(
            "read {} outside rows from `{}` and {} rows for {} rooms in {:.2?} on {} threads",
            outside.loaded.rows,
            outside.loaded.source,
            room_rows,
            house.room_count(),
            started.elapsed(),
            rayon::current_num_threads()
        );
    }

    let settings = Settings {
        tolerance: config.tolerance,
        settled_within: config.settled_within,
        settled_days: config.settled_days,
        min_settled: config.min_settled,
        min_coverage: config.min_day_coverage,
        // The last day --to reads: a run going on beyond it is read as one still going.
        until: config
            .recorder
            .to
            .and_then(|to| day_to_date(local_day(to - 1, tz))),
    };
    let heating: Vec<_> = house.rooms().map(|(_, room)| room.heating).collect();
    let results = analyse(&runs, &heating, valve, &outside.days, &rooms_days, settings);
    let curve = read_curve(&results);
    let options = ReportOptions {
        outside_entity: args.outside_entity().to_string(),
        house: house.clone(),
        metadata: metadata(&args, &outside.loaded, tz, settings),
        settings,
        room_notes,
        thermostats,
    };
    let html = page(&results, curve.as_ref(), &options);
    fs::write(&args.out, &html)
        .with_context(|| format!("failed to write {}", args.out.display()))?;

    let settled = results
        .iter()
        .filter(|result| {
            result
                .settled
                .as_ref()
                .is_some_and(|settled| settled.settling.enough)
        })
        .count();
    println!(
        "wrote {}: {} run{}, {settled} settled, {:.0} kB, {:.2?}",
        args.out.display(),
        results.len(),
        if results.len() == 1 { "" } else { "s" },
        html.len() as f64 / 1024.0,
        started.elapsed()
    );
    let names: Vec<&str> = house.rooms().map(|(_, room)| room.name.as_str()).collect();
    for result in &results {
        println!("{}", run_line(result, &names, settings));
    }
    if let Some(curve) = &curve {
        println!("{}", curve_line(curve));
    }
    if !left_out.is_empty() {
        let numbers: Vec<String> = left_out.iter().map(usize::to_string).collect();
        println!(
            "note: {} {} {} outside --from and --to and {} left out",
            if numbers.len() == 1 { "run" } else { "runs" },
            joined(&numbers),
            if numbers.len() == 1 { "lies" } else { "lie" },
            if numbers.len() == 1 { "is" } else { "are" }
        );
    }
    for line in finding_lines(&findings, tz, args.verbose > 0) {
        println!("{line}");
    }
    // Another thermometer stood in, so this is routine too; the report says it in any case.
    if args.verbose > 0 {
        for (label, days, thermometers) in &partial {
            println!(
                "note: {label}: on {days} day{} only some of its {thermometers} thermometers \
                 covered enough of the day; {} the mean of those that did",
                if *days == 1 { "" } else { "s" },
                if *days == 1 { "it is" } else { "they are" }
            );
        }
    }
    let missing: Vec<String> = results
        .iter()
        .filter(|result| result.data_missing())
        .map(|result| result.run.number.to_string())
        .collect();
    if !missing.is_empty() {
        eprintln!(
            "error: {} {} {} data missing and {} not read; the report says what is missing",
            if missing.len() == 1 { "run" } else { "runs" },
            joined(&missing),
            if missing.len() == 1 { "has" } else { "have" },
            if missing.len() == 1 { "is" } else { "are" }
        );
    }

    // The last line is the one worth copying.
    println!("\n{}", open_command(&args.out));
    Ok(if missing.is_empty() {
        Outcome::Read
    } else {
        Outcome::DataMissing
    })
}

/// One thermometer read, its days counted, and what became of its offset.
struct Thermometer {
    loaded: LoadedSamples,
    days: Vec<DayMean>,
    finding: Option<Finding>,
}

/// The stretch of the record the runs need.
struct Window {
    /// From local midnight on the first run's first day, as a UTC timestamp.
    from: i64,
    /// To the midnight after the last run's last day, or on for a run still going.
    to: Option<i64>,
    /// The runs that lie wholly outside `--from` and `--to`.
    left_out: Vec<usize>,
}

/// What to read: the runs' days within `--from` and `--to`.
fn window(runs: &[Run], from: Option<i64>, to: Option<i64>, tz: Tz) -> Result<Window> {
    let midnight = |date: NaiveDate| parse_local_date(&date.to_string(), tz);
    let mut left_out = Vec::new();
    for run in runs {
        let starts = midnight(run.first_day)?;
        let ends = run
            .last_day
            .and_then(|last| last.succ_opt())
            .map(midnight)
            .transpose()?;
        let before = to.is_some_and(|to| starts >= to);
        let after = matches!((from, ends), (Some(from), Some(ends)) if ends <= from);
        if before || after {
            left_out.push(run.number);
        }
    }
    let kept: Vec<&Run> = runs
        .iter()
        .filter(|run| !left_out.contains(&run.number))
        .collect();
    let first = match kept.first() {
        Some(run) => midnight(run.first_day)?,
        None => {
            return Ok(Window {
                from: from.unwrap_or(0),
                to,
                left_out,
            });
        }
    };
    let last = match kept.last().and_then(|run| run.last_day) {
        Some(last) => Some(midnight(
            last.succ_opt()
                .context("the last run ends at the end of time")?,
        )?),
        None => None,
    };
    Ok(Window {
        from: from.map_or(first, |from| from.max(first)),
        to: match (to, last) {
            (Some(to), Some(last)) => Some(to.min(last)),
            (to, last) => to.or(last),
        },
        left_out,
    })
}

/// A run in a line: where it stands, and what it asks for.
fn run_line(result: &RunResult, rooms: &[&str], settings: Settings) -> String {
    let run = &result.run;
    let head = format!(
        "{} ({})",
        run.label().to_lowercase(),
        date_range(run.first_day, run.last_day)
    );
    let Some(settled) = &result.settled else {
        let status = match &result.status {
            Status::TooShort => format!(
                "too short to read - {} whole day{}, and {} needed",
                result.days.len(),
                if result.days.len() == 1 { "" } else { "s" },
                result.min_days
            ),
            Status::NotRecorded => "nothing on record yet".to_string(),
            Status::DataMissing => format!(
                "data missing, not read - {}",
                missing(result, rooms, settings.min_coverage).join("; ")
            ),
            Status::Read { .. } => unreachable!("a run read has its reading"),
        };
        return format!("{head}: {status}");
    };
    let names = |list: &[usize]| -> String {
        let names: Vec<String> = list.iter().map(|room| rooms[*room].to_string()).collect();
        joined(&names)
    };
    let mut steps = Vec::new();
    if !settled.throttle.is_empty() {
        steps.push(format!("throttle {}", names(&settled.throttle)));
    }
    if !settled.open.is_empty() {
        steps.push(format!("open the floor loop of {}", names(&settled.open)));
    }
    let mut spread = if steps.is_empty() {
        "balanced".to_string()
    } else {
        steps.join(", ")
    };
    for room in &settled.short {
        let short = settled.rooms[*room].map_or(0.0, |result| -result.above_reference);
        let _ = write!(
            spread,
            ", {} {} short (undersupplied)",
            rooms[*room],
            format_spread(short)
        );
    }
    let heizkurve = run.heizkurve;
    let curve = if settled.curve.fits {
        "the curve fits".to_string()
    } else {
        let niveau = round_niveau(heizkurve.niveau + settled.curve.niveau);
        if niveau != heizkurve.niveau {
            format!(
                "Niveau {} to {}",
                format_niveau(heizkurve.niveau),
                format_niveau(niveau)
            )
        } else {
            format!("Raumsoll {}", format_kelvin(settled.curve.raumsoll))
        }
    };
    let cost = settled
        .cost
        .filter(|cost| cost.supply >= COSTLY)
        .map(|cost| {
            format!(
                " ({} needs {} more supply than {} would)",
                rooms[settled.reference],
                format_spread(cost.supply),
                rooms[cost.next]
            )
        })
        .unwrap_or_default();
    let mut next = Vec::new();
    for room in advice::order(settled) {
        match &settled.next[room] {
            Some(Next::Set(change)) => next.push(format!(
                "{} {}",
                rooms[room],
                valves::change(change.from, change.to)
            )),
            Some(Next::AtLimit) => next.push(format!("{} as far as it goes", rooms[room])),
            Some(Next::Unknown) if run.settings.iter().any(Option::is_some) => {
                next.push(format!("{} (setting not given)", rooms[room]));
            }
            _ => {}
        }
    }
    let next = if !next.is_empty() {
        format!(
            "\n  {}set for the next run: {}",
            if settled.settling.enough {
                ""
            } else {
                "so far, "
            },
            joined(&next)
        )
    } else if settled.outside > MILD
        && !settled.balanced()
        && run.settings.iter().any(Option::is_some)
    {
        format!(
            "\n  a mild run: set the valves by a run below {}",
            format_celsius(MILD)
        )
    } else {
        String::new()
    };
    // How settled it was, and how far its slowest room still had to go.
    let settling = &settled.settling;
    let share = format!("{:.0}%", (settling.share * 100.0).floor());
    let how = match (settling.share >= 1.0, settling.enough, result.still_going()) {
        (true, _, _) => "settled".to_string(),
        (false, true, _) => format!("{share} settled"),
        (false, false, true) => format!("{share} settled so far"),
        (false, false, false) => format!("only {share} settled"),
    };
    let to_go = match settling.slowest {
        Some(room) => settling.rooms[room]
            .map(|slowest| format!(" ({} {} to go)", rooms[room], format_kelvin(slowest.to_go)))
            .unwrap_or_default(),
        // Settled outright: how far its rooms had come by their curves all the same.
        None => {
            let share = format!("{:.0}%", (settling.curve_share * 100.0).floor());
            match settling
                .curve_slowest
                .and_then(|room| Some((room, settling.rooms[room]?)))
            {
                Some((room, slowest)) => format!(
                    " ({share} of the way: {} {} to go)",
                    rooms[room],
                    format_kelvin(slowest.curve_to_go)
                ),
                None => format!(" ({share} of the way)"),
            }
        }
    };
    format!(
        "{head}: {how} over {} days at {} outside{to_go} - spread {}: {spread}; {} {} at \
         {}{cost}: {curve}{next}",
        settled.days,
        format_celsius(settled.outside),
        format_spread(settled.spread),
        rooms[settled.reference],
        match (settled.mixed, settled.undersupplied.is_empty()) {
            (false, true) => "coldest against its target",
            (true, true) => "coldest radiator room against its target",
            (false, false) => "coldest of the rooms the curve is set for",
            (true, false) => "coldest radiator room the curve is set for",
        },
        format_kelvin(-settled.curve.rooms)
    )
}

/// The Heizkurve the runs ask for, in a line.
fn curve_line(reading: &CurveReading) -> String {
    let label = "heizkurve";
    let now = format!(
        "Neigung {}, Niveau {}",
        format_neigung(reading.now.neigung),
        format_niveau(reading.now.niveau)
    );
    match &reading.suggestion {
        Suggestion::Waiting => {
            format!("{label}: {now} - no settled run yet to read the curve from")
        }
        Suggestion::Level { curve, from, .. } => format!(
            "{label}: {now} - run {from} asks for Niveau {} at Neigung {}; the slope needs a run \
             milder or colder",
            format_niveau(curve.niveau),
            format_neigung(curve.neigung)
        ),
        Suggestion::Fit {
            curve,
            runs,
            outside_spread,
        } => {
            let runs: Vec<String> = runs.iter().map(usize::to_string).collect();
            format!(
                "{label}: {now} - runs {} ({} apart outside) ask for Neigung {}, Niveau {}",
                joined(&runs),
                format_spread(*outside_spread),
                format_neigung(curve.neigung),
                format_niveau(curve.niveau)
            )
        }
    }
}

/// The facts worth recording in the report header.
fn metadata(
    args: &Args,
    outside: &LoadedSamples,
    tz: Tz,
    settings: Settings,
) -> Vec<(String, String)> {
    let file = |path: Option<&std::path::Path>| {
        path.and_then(|path| path.file_name())
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    };
    let mut metadata = vec![
        ("Runs".to_string(), file(args.runs.as_deref())),
        ("Rooms".to_string(), file(args.rooms.as_deref())),
        ("Outside".to_string(), args.outside_entity().to_string()),
        ("Source".to_string(), outside.source.to_string()),
        ("Timezone".to_string(), tz.to_string()),
    ];
    if matches!(
        outside.source,
        SourceKind::Statistics | SourceKind::ShortTerm
    ) {
        metadata.push((
            "Statistic".to_string(),
            format!("{:?}", args.recorder.stat).to_lowercase(),
        ));
    }
    let first = outside
        .samples
        .first()
        .map(|sample: &Sample| sample.start_ts);
    let last = outside
        .samples
        .last()
        .map(|sample: &Sample| sample.end_ts - 1);
    if let (Some(first), Some(last)) = (first, last) {
        let date = |ts: i64| {
            day_to_date(local_day(ts, tz)).map_or_else(|| "?".to_string(), |date| date.to_string())
        };
        metadata.push((
            "Range".to_string(),
            format!("{} to {}", date(first), date(last)),
        ));
    }
    metadata.push((
        "Tolerance".to_string(),
        format!("{:.1} K", settings.tolerance),
    ));
    metadata.push((
        "Settled within".to_string(),
        format!(
            "{:.1} K over {} days",
            settings.settled_within, settings.settled_days
        ),
    ));
    metadata.push((
        "Settled enough".to_string(),
        format!("{:.0}% of the way", settings.min_settled * 100.0),
    ));
    if outside.source == SourceKind::States {
        metadata.push((
            "Max gap".to_string(),
            format!("{} s", args.recorder.max_gap),
        ));
    }
    metadata
}
