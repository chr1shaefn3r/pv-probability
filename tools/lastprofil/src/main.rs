//! Write a house's own load profile as the CSV a German solar calculator takes in place of
//! the standard profile H0, from a Home Assistant recorder database.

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
use ha_report::format_percent;

use lastprofil::cli::{Args, Config, Entities};
use lastprofil::csv;
use lastprofil::hours::{Consumption, Meters, SensorHours, sensor_hours};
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

    let consumption = Consumption::measure(&read_meters(&args, &config)?);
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
    fs::write(&args.csv, csv::write(&profile))
        .with_context(|| format!("failed to write {}", args.csv.display()))?;

    println!(
        "wrote {}: {} hours of {}, {:.0} kWh in all",
        args.csv.display(),
        profile.slots.len(),
        profile.year,
        profile.total_kwh()
    );
    println!("consumption is {}", config.entities.balance());
    println!("{}", filled_line(&profile));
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
    if let Some(coverage) = describe_coverage(&consumption, &config) {
        println!("{}", coverage_line(&coverage, tz));
    }
    Ok(())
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

/// Read every sensor on a connection of its own, in parallel, and average it by the hour.
fn read_meters(args: &Args, config: &Config) -> Result<Meters> {
    let sensors: Vec<Result<SensorHours>> = config
        .entities
        .all()
        .par_iter()
        .map(|entity| read_sensor(args, config, entity))
        .collect();
    let mut sensors = sensors.into_iter().collect::<Result<Vec<_>>>()?.into_iter();
    let mut next = || sensors.next().expect("one sensor read per entity");
    Ok(match config.entities {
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
    })
}

fn read_sensor(args: &Args, config: &Config, entity: &str) -> Result<SensorHours> {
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
    Ok(sensor_hours(&loaded.samples, config.recorder.tz))
}

fn describe_coverage(consumption: &Consumption, config: &Config) -> Option<Coverage> {
    Coverage::describe(
        &consumption.samples(config.recorder.tz),
        consumption.observed_days(),
        consumption.full_days(),
        &consumption.months(),
        Grouping::Month,
        config.recorder.tz,
        config.recorder.gap_threshold_seconds,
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
        coverage.gaps.len(),
        coverage.gap_threshold_seconds / 3_600
    )
}
