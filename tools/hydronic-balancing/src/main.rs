//! Double-check a hydronic balancing done by hand, from a Home Assistant recorder database:
//! every run's rooms against their targets, what to throttle and where the heating curve
//! should go.

use std::fs;
use std::time::Instant;

use anyhow::{Context, Result};
use chrono::{Datelike, NaiveDate};
use chrono_tz::Tz;
use clap::Parser;
use rayon::prelude::*;

use ha_recorder::Sample;
use ha_recorder::coverage::Coverage;
use ha_recorder::model::Grouping;
use ha_recorder::source::{LoadedSamples, SourceKind};
use ha_recorder::timeutil::{day_to_date, local_day, parse_local_date};
use ha_report::{format_duration, open_command};
use ha_rooms::daily::{DayMean, daily_means, room_days};
use ha_rooms::offset::{Finding, finding_lines};
use ha_rooms::read::{read_room_thermometer, read_thermometer};
use ha_rooms::rooms::House;

use hydronic_balancing::analysis::{
    CircuitReading, CurveReading, RunResult, Settings, Status, Suggestion, analyse, read_curves,
};
use hydronic_balancing::cli::Args;
use hydronic_balancing::curve::{Heizkurve, format_neigung, format_niveau, round_niveau};
use hydronic_balancing::report::{
    ReportOptions, date_range, day_month, format_celsius, format_kelvin, format_spread, joined,
    page,
};
use hydronic_balancing::runs::{Circuit, Run, Runs};

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error}");
        for cause in error.chain().skip(1) {
            eprintln!("  caused by: {cause}");
        }
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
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
        return Ok(());
    }
    drop(conn);

    // Both files before the database, so a typo in either is reported in a moment rather
    // than after every thermometer has been read.
    let rooms_path = args.rooms.as_deref().expect("clap requires --rooms");
    let runs_path = args.runs.as_deref().expect("clap requires --runs");
    let house = House::read(rooms_path)?;
    let Runs { circuits, mut runs } = Runs::read(runs_path, &house)?;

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
                         days it covered",
                        room.sensors.len(),
                        joined(&room.sensors)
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
        min_coverage: config.min_day_coverage,
    };
    let heating: Vec<_> = house.rooms().map(|(_, room)| room.heating).collect();
    let runs = Runs { circuits, runs };
    let results = analyse(&runs, &heating, &outside.days, &rooms_days, settings);
    let curves = read_curves(&results, runs.circuits.len());
    let coverage = Coverage::describe(
        &outside.loaded.samples,
        outside.days.len() as u32,
        outside
            .days
            .iter()
            .filter(|day| day.covered_seconds >= 20.0 * 3_600.0)
            .count() as u32,
        &present_months(&outside.days),
        Grouping::Month,
        tz,
        config.recorder.gap_threshold_seconds,
    );

    let options = ReportOptions {
        outside_entity: args.outside_entity().to_string(),
        house: house.clone(),
        circuits: runs.circuits.clone(),
        metadata: metadata(&args, &outside.loaded, tz, settings),
        coverage: coverage.clone(),
        tz,
        settings,
        room_notes,
        thermostats,
    };
    let html = page(&results, &curves, &options);
    fs::write(&args.out, &html)
        .with_context(|| format!("failed to write {}", args.out.display()))?;

    let settled = results
        .iter()
        .filter(|result| result.settled.is_some())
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
        for line in run_lines(result, &runs.circuits, &names) {
            println!("{line}");
        }
    }
    for curve in &curves {
        println!("{}", curve_line(curve, &runs.circuits));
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
    for line in finding_lines(&findings, tz) {
        println!("{line}");
    }
    for (label, days, thermometers) in &partial {
        println!(
            "note: {label}: on {days} day{} only some of its {thermometers} thermometers \
             covered enough of the day; {} the mean of those that did",
            if *days == 1 { "" } else { "s" },
            if *days == 1 { "it is" } else { "they are" }
        );
    }
    if let Some(coverage) = &coverage {
        println!("{}", coverage_line(coverage, tz));
    }

    // The last line is the one worth copying.
    println!("\n{}", open_command(&args.out));
    Ok(())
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

/// A run in a line, or a line and one per circuit: where it stands, and what it asks for.
fn run_lines(result: &RunResult, circuits: &[Circuit], rooms: &[&str]) -> Vec<String> {
    let run = &result.run;
    let head = format!(
        "{} ({})",
        run.label().to_lowercase(),
        date_range(run.first_day, run.last_day)
    );
    let Some(settled) = &result.settled else {
        let status = match &result.status {
            Status::Settling { moved } => {
                let moved: Vec<String> = moved
                    .iter()
                    .map(|(room, kelvin)| format!("{} {}", rooms[*room], format_kelvin(*kelvin)))
                    .collect();
                let last = result.days.len() - 1;
                format!(
                    "not settled{} - {} from {} to {}",
                    if result.record_ends.is_some() {
                        " yet"
                    } else {
                        ""
                    },
                    joined(&moved),
                    day_month(result.days[last + 1 - result.min_days].date),
                    day_month(result.days[last].date)
                )
            }
            Status::TooShort => format!(
                "too short to read - {} whole day{}, and {} needed",
                result.days.len(),
                if result.days.len() == 1 { "" } else { "s" },
                result.min_days
            ),
            Status::NotRecorded => "not recorded".to_string(),
            Status::Settled { .. } => unreachable!("a settled run has its reading"),
        };
        return vec![format!("{head}: {status}")];
    };
    let read = format!(
        "settled over {} days at {} outside",
        settled.days,
        format_celsius(settled.outside)
    );
    let says = |index: usize| -> String {
        match &settled.circuits[index] {
            Some(reading) => circuit_line(reading, run.heizkurven[index], rooms),
            None => "not recorded".to_string(),
        }
    };
    if circuits.len() == 1 {
        return vec![format!("{head}: {read} - {}", says(0))];
    }
    let mut lines = vec![format!("{head}: {read}")];
    for (index, circuit) in circuits.iter().enumerate() {
        lines.push(format!("  {}: {}", circuit.name, says(index)));
    }
    lines
}

/// What one circuit of a settled run says, in a line.
fn circuit_line(reading: &CircuitReading, heizkurve: Heizkurve, rooms: &[&str]) -> String {
    let names = |list: &[usize]| -> String {
        let names: Vec<String> = list.iter().map(|room| rooms[*room].to_string()).collect();
        joined(&names)
    };
    let mut steps = Vec::new();
    if !reading.throttle.is_empty() {
        steps.push(format!("throttle {}", names(&reading.throttle)));
    }
    if !reading.open.is_empty() {
        steps.push(format!("open the floor loop of {}", names(&reading.open)));
    }
    let spread = if steps.is_empty() {
        "balanced".to_string()
    } else {
        steps.join(", ")
    };
    let curve = if reading.curve.fits {
        "the curve fits".to_string()
    } else {
        let niveau = round_niveau(heizkurve.niveau + reading.curve.niveau);
        if niveau != heizkurve.niveau {
            format!(
                "Niveau {} to {}",
                format_niveau(heizkurve.niveau),
                format_niveau(niveau)
            )
        } else {
            format!("Raumsoll {}", format_kelvin(reading.curve.raumsoll))
        }
    };
    format!(
        "spread {}: {spread}; {} {} at {}: {curve}",
        format_spread(reading.spread),
        rooms[reading.reference],
        if reading.mixed {
            "coldest radiator room against its target"
        } else {
            "coldest against its target"
        },
        format_kelvin(-reading.curve.rooms)
    )
}

/// A circuit's heating curve as the runs ask for it, in a line.
fn curve_line(reading: &CurveReading, circuits: &[Circuit]) -> String {
    let label = if circuits.len() == 1 {
        "heizkurve".to_string()
    } else {
        format!("heizkurve {}", circuits[reading.circuit].name)
    };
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

/// Calendar months, zero-based, the outside thermometer recorded anything in.
fn present_months(days: &[DayMean]) -> Vec<usize> {
    let mut months: Vec<usize> = days
        .iter()
        .filter_map(DayMean::date)
        .map(|date| date.month0() as usize)
        .collect();
    months.sort_unstable();
    months.dedup();
    months
}

/// One line saying what the recorder really covered.
fn coverage_line(coverage: &Coverage, tz: Tz) -> String {
    let (first, last) = coverage.local_dates(tz);
    let span = match (first, last) {
        (Some(first), Some(last)) => format!("{first} to {last}"),
        _ => "unknown span".to_string(),
    };
    let outages = match coverage.longest_gap() {
        Some(longest) => format!(
            "{} outages over {} (longest {})",
            coverage.gaps.len(),
            format_duration(coverage.gap_threshold_seconds as f64),
            format_duration(longest.seconds() as f64)
        ),
        None => format!(
            "no outage over {}",
            format_duration(coverage.gap_threshold_seconds as f64)
        ),
    };
    format!(
        "covers {span} ({} days): {} days observed ({} of them full days), {outages}",
        coverage.span_days, coverage.observed_days, coverage.full_days
    )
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
        format!("{:.1} K", settings.settled_within),
    ));
    if outside.source == SourceKind::States {
        metadata.push((
            "Max gap".to_string(),
            format!("{} s", args.recorder.max_gap),
        ));
    }
    metadata
}
