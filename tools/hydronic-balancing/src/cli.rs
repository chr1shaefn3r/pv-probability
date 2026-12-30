//! Command line surface for `hydronic-balancing`.

use std::path::PathBuf;

use anyhow::{Result, ensure};
use clap::Parser;

use ha_recorder::{RecorderArgs, RecorderConfig};

/// How far apart, in kelvin against their targets, rooms may settle and still count as
/// balanced, unless told otherwise.
pub const DEFAULT_TOLERANCE: f64 = 0.5;

/// How far a room's daily means may stray over the days a run is read over for the room to
/// count as settled, in kelvin.
pub const DEFAULT_SETTLED_WITHIN: f64 = 0.4;

/// How many whole days a run is read over at least.
pub const DEFAULT_SETTLED_DAYS: usize = 3;

/// How far every room must have come towards where it settles for a run to count towards
/// the Heizkurve and how the valves act, as a share.
pub const DEFAULT_MIN_SETTLED: f64 = 0.8;

/// Double-check a hydronic balancing done by hand: how warm every room settled against
/// its target in every run with all valves open, what to throttle, and where the
/// Heizkurve should go.
#[derive(Debug, Clone, Parser)]
#[command(name = "hydronic-balancing", version, about, long_about = None)]
pub struct Args {
    /// The database, the table, the dates: the options every tool shares.
    #[command(flatten)]
    pub recorder: RecorderArgs,

    /// Outside thermometer, e.g. sensor.outdoor_temperature.
    #[arg(
        long,
        value_name = "ENTITY_ID",
        required_unless_present = "list_entities"
    )]
    pub outside_entity: Option<String>,

    /// TOML file naming every floor, the rooms on it and each room's thermometers - the one
    /// heating-energy reads.
    #[arg(long, value_name = "FILE", required_unless_present = "list_entities")]
    pub rooms: Option<PathBuf>,

    /// TOML file recording every run of the balancing: its days, the Heizkurve the
    /// boiler ran on, every room's target and what was changed.
    ///
    /// See runs.example.toml beside this tool's README.
    #[arg(long, value_name = "FILE", required_unless_present = "list_entities")]
    pub runs: Option<PathBuf>,

    /// How far apart rooms may settle against their targets and still count as balanced,
    /// in kelvin; also how far the coldest may sit from its target before the
    /// Heizkurve should move.
    ///
    /// Cheap thermometers are accurate to a few tenths of a degree, so going much below
    /// 0.3 asks more of them than they can tell.
    #[arg(long, value_name = "KELVIN", default_value_t = DEFAULT_TOLERANCE)]
    pub tolerance: f64,

    /// How far a room's daily means may stray over the days a run is read over for the room
    /// to count as settled, in kelvin.
    ///
    /// A run is read over its last days on which every room's daily mean stayed within
    /// this - the days before are the house still moving - or else over its last
    /// --settled-days days. A room whose means strayed further is read by how it was slowing:
    /// how far it still had to go, and what share of the way it had come.
    #[arg(long, value_name = "KELVIN", default_value_t = DEFAULT_SETTLED_WITHIN)]
    pub settled_within: f64,

    /// How many whole days a run is read over at least.
    ///
    /// Old solid walls hold days of heat, and a heated floor's screed more, so a room can
    /// creep on a little each day long after the valves were opened: three days show such
    /// a creep where two can hide it. 2 for a light house in a hurry, 4 for a very heavy one.
    #[arg(long, value_name = "N", default_value_t = DEFAULT_SETTLED_DAYS)]
    pub settled_days: usize,

    /// How far every room must have come towards where it settles for a run to count
    /// towards the Heizkurve and how the valves act: 0.8 for 80% of the way.
    ///
    /// A run short of it is read all the same: it says how settled it is, and what it says
    /// so far.
    #[arg(long, value_name = "F", default_value_t = DEFAULT_MIN_SETTLED)]
    pub min_settled: f64,

    /// How much of a day a thermometer must have covered for the day to count.
    #[arg(long, value_name = "F", default_value_t = 0.9)]
    pub min_day_coverage: f64,

    /// Limit the rayon worker threads; defaults to one per core.
    #[arg(long, value_name = "N")]
    pub threads: Option<usize>,

    /// Where to write the HTML report.
    #[arg(
        long,
        short,
        value_name = "FILE",
        default_value = "hydronic-balancing.html"
    )]
    pub out: PathBuf,

    /// Print timings and row counts while working, and what was done to the rooms' readings.
    ///
    /// That is every thermostat offset taken out of them, and on how many days only some of a
    /// room's thermometers covered enough of the day. The report says both in any case.
    #[arg(long, short, action = clap::ArgAction::Count)]
    pub verbose: u8,
}

/// Arguments after validation.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub recorder: RecorderConfig,
    pub tolerance: f64,
    pub settled_within: f64,
    pub settled_days: usize,
    pub min_settled: f64,
    pub min_day_coverage: f64,
}

impl Args {
    /// The outside thermometer. Only absent in listing mode, which clap enforces.
    pub fn outside_entity(&self) -> &str {
        self.outside_entity.as_deref().unwrap_or_default()
    }

    /// Check everything clap cannot express, and resolve what depends on a timezone.
    pub fn resolve(&self) -> Result<Config> {
        for (name, value) in [
            ("--tolerance", self.tolerance),
            ("--settled-within", self.settled_within),
        ] {
            ensure!(
                value.is_finite() && value > 0.0 && value <= 3.0,
                "{name} must be a number of kelvin above 0 and at most 3, got {value}"
            );
        }
        ensure!(
            self.min_settled.is_finite() && self.min_settled > 0.0 && self.min_settled <= 1.0,
            "--min-settled must be a share greater than 0 and at most 1, 0.8 for 80%, got {}",
            self.min_settled
        );
        ensure!(
            self.min_day_coverage.is_finite()
                && self.min_day_coverage > 0.0
                && self.min_day_coverage <= 1.0,
            "--min-day-coverage must be greater than 0 and at most 1, got {}",
            self.min_day_coverage
        );
        ensure!(
            (2..=10).contains(&self.settled_days),
            "--settled-days must be from 2 to 10, got {}: one day cannot agree with itself",
            self.settled_days
        );
        if let Some(threads) = self.threads {
            ensure!(threads > 0, "--threads must be at least 1");
        }
        Ok(Config {
            recorder: self.recorder.resolve()?,
            tolerance: self.tolerance,
            settled_within: self.settled_within,
            settled_days: self.settled_days,
            min_settled: self.min_settled,
            min_day_coverage: self.min_day_coverage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use clap::CommandFactory;
    use ha_testdb::names::{option_mismatches, out_of_line};

    fn parse(argv: &[&str]) -> Result<Args, clap::Error> {
        let mut all = vec!["hydronic-balancing"];
        all.extend_from_slice(argv);
        Args::try_parse_from(all)
    }

    fn args(extra: &[&str]) -> Args {
        let mut argv = vec![
            "--db",
            "ha.db",
            "--outside-entity",
            "sensor.outdoor_temperature",
            "--rooms",
            "rooms.toml",
            "--runs",
            "runs.toml",
        ];
        argv.extend_from_slice(extra);
        parse(&argv).expect("arguments parse")
    }

    #[test]
    fn defaults_are_the_documented_ones() {
        let args = args(&[]);
        assert_eq!(args.tolerance, 0.5);
        assert_eq!(args.settled_within, 0.4);
        assert_eq!(args.settled_days, 3);
        assert_eq!(args.min_settled, 0.8);
        assert_eq!(args.min_day_coverage, 0.9);
        assert_eq!(args.out, PathBuf::from("hydronic-balancing.html"));
        assert_eq!(args.runs, Some(PathBuf::from("runs.toml")));
        assert!(args.resolve().is_ok());
    }

    #[test]
    fn the_thermometer_and_both_files_are_required_unless_listing() {
        assert!(parse(&["--db", "ha.db"]).is_err());
        assert!(
            parse(&[
                "--db",
                "ha.db",
                "--outside-entity",
                "sensor.outdoor_temperature",
                "--rooms",
                "rooms.toml"
            ])
            .is_err(),
            "the runs file too"
        );
        let listing = parse(&["--db", "ha.db", "--list-entities", "temp"]).unwrap();
        assert_eq!(listing.outside_entity(), "");
    }

    #[test]
    fn rejects_impossible_numbers() {
        assert!(args(&["--tolerance", "0"]).resolve().is_err());
        assert!(args(&["--tolerance", "nan"]).resolve().is_err());
        assert!(args(&["--settled-within", "5"]).resolve().is_err());
        assert!(args(&["--settled-days", "1"]).resolve().is_err());
        assert!(args(&["--settled-days", "4"]).resolve().is_ok());
        assert!(args(&["--min-settled", "0"]).resolve().is_err());
        assert!(
            args(&["--min-settled", "80"]).resolve().is_err(),
            "a share, not a percent"
        );
        assert!(args(&["--min-settled", "1"]).resolve().is_ok());
        assert!(args(&["--min-settled", "0.5"]).resolve().is_ok());
        assert!(args(&["--min-day-coverage", "0"]).resolve().is_err());
        assert!(args(&["--threads", "0"]).resolve().is_err());
        assert!(args(&["--tolerance", "0.3"]).resolve().is_ok());
    }

    #[test]
    fn the_readme_lists_the_options_as_the_help_does() {
        let help = Args::command().render_help().to_string();
        let readme = include_str!("../README.md");
        assert_eq!(option_mismatches(&help, "Options:", readme), [""; 0]);
    }

    #[test]
    fn the_help_and_the_readme_use_the_names_of_the_dictionary() {
        let help = Args::command().render_long_help().to_string();
        assert_eq!(out_of_line(&help), [""; 0]);
        assert_eq!(out_of_line(include_str!("../README.md")), [""; 0]);
    }
}
