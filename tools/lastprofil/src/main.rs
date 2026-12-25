//! Write a house's own load profile as the CSV a German solar calculator takes in place of
//! the standard profile H0, from a Home Assistant recorder database, and a report that
//! compares the two.

use std::fs;
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use chrono_tz::Tz;
use clap::Parser;
use rayon::prelude::*;

use ha_recorder::Quantity;
use ha_recorder::coverage::Coverage;
use ha_recorder::model::Grouping;
use ha_recorder::source;
use ha_report::{format_percent, open_command};

use lastprofil::cli::{Args, Config, Entities};
use lastprofil::compare::Comparison;
use lastprofil::csv;
use lastprofil::hours::{Consumption, Meters, SensorHours, sensor_hours};
use lastprofil::report::{ReportOptions, format_share, month_name, page};
use lastprofil::year::Profile;

fn main() {
    if let Err(error) = run() {
        // A diagnostic is the whole point of most of these errors, so print it plainly
        // rather than letting anyhow follow it with a backtrace.
        eprintln!("Error: {error}");
        for cause in error.chain().skip(1) {
            eprintln!("  caused by: {cause}");
        }
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = Args::parse();
    let config = args.resolve()?;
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

    let (meters, sources) = read_meters(&args, &config)?;
    let consumption = Consumption::measure(&meters);
    ensure!(
        !consumption.hours.is_empty(),
        "{} never recorded the same hour, so there is nothing to work the consumption out \
         from. Try a wider --from/--to, or --list-entities to see when each was recorded.",
        config.entities.all().join(", ")
    );
    if args.verbose > 0 {
        eprintln!(
            "measured {} hours in {:.2?} on {} threads",
            consumption.hours.len(),
            started.elapsed(),
            rayon::current_num_threads()
        );
    }

    let mut profile = Profile::new(args.year, &consumption);
    if let Err(never) = profile.fill_missing() {
        let hours: Vec<String> = never.iter().map(|hour| format!("{hour:02}:00")).collect();
        bail!(
            "no day ever recorded the hours from {}, so there is no average to fill them \
             with. Try a wider --from/--to.",
            hours.join(", ")
        );
    }
    ensure!(
        profile.total_kwh() > 0.0,
        "by {} the house used nothing at all, so there is no profile to write",
        config.entities.balance()
    );
    let comparison = Comparison::new(&profile);
    let coverage = describe_coverage(&consumption, &config);
    let html = page(
        &comparison,
        &ReportOptions {
            balance: config.entities.balance(),
            metadata: vec![
                ("Source".to_string(), sources.join(", ")),
                ("Timezone".to_string(), tz.to_string()),
                ("Profile".to_string(), args.csv.display().to_string()),
            ],
            coverage: coverage.clone(),
            tz,
        },
    );

    fs::write(&args.csv, csv::write(&profile))
        .with_context(|| format!("failed to write {}", args.csv.display()))?;
    fs::write(&args.out, &html)
        .with_context(|| format!("failed to write {}", args.out.display()))?;

    println!(
        "wrote {}: {} hours of {}, {:.0} kWh in all",
        args.csv.display(),
        profile.slots.len(),
        profile.year,
        profile.total_kwh()
    );
    println!("consumption is {}", config.entities.balance());
    println!("{}", filled_line(&profile));
    println!("{}", h0_line(&comparison));
    if consumption.below_zero_hours > 0 {
        println!(
            "note: {} of {} measured hours balanced below zero, by {:.1} kWh in all, and count \
             as zero - a few are the meters disagreeing by a little, many mean that a sensor \
             is swapped or missing",
            consumption.below_zero_hours,
            consumption.hours.len(),
            consumption.below_zero_kwh
        );
    }
    if let Some(coverage) = &coverage {
        println!("{}", coverage_line(coverage, tz));
    }
    println!(
        "wrote {}: the comparison with H0, {:.0} kB, {:.2?}",
        args.out.display(),
        html.len() as f64 / 1024.0,
        started.elapsed()
    );

    // The last line is the one worth copying.
    println!("\n{}", open_command(&args.out));
    Ok(())
}

/// Where the house and H0 part ways the most.
fn h0_line(comparison: &Comparison) -> String {
    let mut parts = Vec::new();
    for (direction, month) in [
        ("above", comparison.furthest_above()),
        ("below", comparison.furthest_below()),
    ] {
        if let Some(month) = month {
            parts.push(format!(
                "most {direction} it in {} by {:.0} kWh ({})",
                month_name(month),
                month.difference_kwh().abs(),
                format_share(month.difference_share())
            ));
        }
    }
    if parts.is_empty() {
        parts.push("no month was measured well enough to tell them apart".to_string());
    }
    format!(
        "against H0 at the same {:.0} kWh: {}",
        comparison.total_kwh,
        parts.join(", ")
    )
}

/// How much of the year was measured, and how much is an average.
fn filled_line(profile: &Profile) -> String {
    let (measured, hours) = (profile.measured_hours(), profile.slots.len());
    format!(
        "{measured} of its hours were measured ({}), {} filled with the average of the \
         measured ones at the same hour of the day",
        format_percent(measured as f64 / hours as f64),
        hours - measured
    )
}

/// Read every sensor on a connection of its own, in parallel, and average it by the hour;
/// with them, the recorder tables they came from.
fn read_meters(args: &Args, config: &Config) -> Result<(Meters, Vec<String>)> {
    let sensors: Vec<Result<(SensorHours, String)>> = config
        .entities
        .all()
        .par_iter()
        .map(|entity| read_sensor(args, config, entity))
        .collect();
    let (sensors, mut sources): (Vec<_>, Vec<_>) = sensors
        .into_iter()
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .unzip();
    sources.sort();
    sources.dedup();
    let mut sensors = sensors.into_iter();
    let mut next = || sensors.next().expect("one sensor read per entity");
    let meters = match config.entities {
        Entities::House(_) => Meters::House(next()),
        Entities::Grid { .. } => Meters::Grid { import: next() },
        Entities::Solar { .. } => {
            let (import, solar, export) = (next(), next(), next());
            Meters::Solar {
                import,
                export,
                solar,
            }
        }
    };
    Ok((meters, sources))
}

fn read_sensor(args: &Args, config: &Config, entity: &str) -> Result<(SensorHours, String)> {
    let conn = source::open_database(&args.recorder.db)?;
    // None of these can run backwards: a reading below zero is noise.
    let options = args
        .recorder
        .load_options(entity, Quantity::Power, &config.recorder, true);
    let loaded = source::load(&conn, &options)?;
    if loaded.samples.is_empty() {
        return Err(source::explain_no_samples(
            &conn,
            &options,
            &loaded,
            config.recorder.tz,
        ));
    }
    if args.verbose > 0 {
        eprintln!(
            "read {} rows of {entity} from `{}`",
            loaded.rows, loaded.source
        );
    }
    Ok((
        sensor_hours(&loaded.samples, config.recorder.tz),
        loaded.source.to_string(),
    ))
}

fn describe_coverage(consumption: &Consumption, config: &Config) -> Option<Coverage> {
    Coverage::describe(
        &consumption.samples(config.recorder.tz),
        consumption.observed_days(),
        consumption.full_days(),
        &consumption.months(),
        Grouping::Month,
        config.recorder.tz,
        config.recorder.outage_threshold_seconds,
    )
}

/// One line saying what the recorder really covered.
fn coverage_line(coverage: &Coverage, tz: Tz) -> String {
    let span = match coverage.local_dates(tz) {
        (Some(first), Some(last)) => format!("{first} to {last}"),
        _ => "unknown span".to_string(),
    };
    format!(
        "covers {span} ({} days): {} days measured ({} of them full days), {} outages over {} h",
        coverage.span_days,
        coverage.observed_days,
        coverage.full_days,
        coverage.outages.len(),
        coverage.outage_threshold_seconds / 3_600
    )
}
