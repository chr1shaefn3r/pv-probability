//! Command line surface for `lastprofil`.

use std::path::PathBuf;

use anyhow::{Result, ensure};
use clap::Parser;

use ha_recorder::{RecorderArgs, RecorderConfig};

/// The year the calculator's template is written for.
pub const TEMPLATE_YEAR: i32 = 2020;

/// Write a house's own hourly load profile (Lastprofil) as the CSV a German solar
/// calculator takes in place of the standard profile H0, from the power sensors a Home
/// Assistant recorder database already holds.
#[derive(Debug, Clone, Parser)]
#[command(name = "lastprofil", version, about, long_about = None, allow_negative_numbers = true)]
pub struct Args {
    /// The database, the table, the dates: the options every tool shares.
    #[command(flatten)]
    pub recorder: RecorderArgs,

    /// Power sensor that measures everything the house uses, e.g. sensor.house_power.
    ///
    /// Without one, the grid meter says the same: give --import-entity, and with solar
    /// power --export-entity and --solar-entity as well.
    #[arg(long, value_name = "ENTITY_ID", conflicts_with_all = ["import_entity", "export_entity", "solar_entity"])]
    pub consumption_entity: Option<String>,

    /// Power sensor for the import from the grid, e.g. sensor.grid_import_power.
    #[arg(
        long,
        value_name = "ENTITY_ID",
        required_unless_present_any = ["consumption_entity", "list_entities"]
    )]
    pub import_entity: Option<String>,

    /// Power sensor for the export into the grid, e.g. sensor.grid_export_power.
    #[arg(long, value_name = "ENTITY_ID", requires = "solar_entity")]
    pub export_entity: Option<String>,

    /// Power sensor for what the solar array makes, e.g. sensor.solar_power.
    #[arg(long, value_name = "ENTITY_ID", requires = "export_entity")]
    pub solar_entity: Option<String>,

    /// The calendar year the calculator expects the hours of.
    #[arg(long, value_name = "YYYY", default_value_t = TEMPLATE_YEAR)]
    pub year: i32,

    /// Limit the rayon worker threads; defaults to one per core.
    #[arg(long, value_name = "N")]
    pub threads: Option<usize>,

    /// Where to write the profile the calculator takes.
    #[arg(long, value_name = "FILE", default_value = "lastprofil.csv")]
    pub csv: PathBuf,

    /// Where to write the HTML report that compares it with H0.
    #[arg(long, short, value_name = "FILE", default_value = "lastprofil.html")]
    pub out: PathBuf,

    /// Print timings and row counts while working.
    #[arg(long, short, action = clap::ArgAction::Count)]
    pub verbose: u8,
}

/// The sensors a house's consumption is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entities {
    House(String),
    Grid {
        import: String,
    },
    Solar {
        import: String,
        export: String,
        solar: String,
    },
}

impl Entities {
    /// Every sensor to read, in the order the balance names them.
    pub fn all(&self) -> Vec<&str> {
        match self {
            Entities::House(entity) | Entities::Grid { import: entity } => vec![entity],
            Entities::Solar {
                import,
                export,
                solar,
            } => vec![import, solar, export],
        }
    }

    /// How the consumption follows from them, as a sum.
    pub fn balance(&self) -> String {
        match self {
            Entities::House(entity) | Entities::Grid { import: entity } => entity.clone(),
            Entities::Solar {
                import,
                export,
                solar,
            } => format!("{import} + {solar} - {export}"),
        }
    }
}

/// Arguments after validation.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub recorder: RecorderConfig,
    pub entities: Entities,
}

impl Args {
    /// Check everything clap cannot express, and resolve what depends on a timezone.
    pub fn resolve(&self) -> Result<Config> {
        ensure!(
            (1_000..=9_999).contains(&self.year),
            "--year must have four digits, got {}",
            self.year
        );
        ensure!(
            self.csv != self.out,
            "--csv and --out must be two different files, got {} for both",
            self.csv.display()
        );
        if let Some(threads) = self.threads {
            ensure!(threads > 0, "--threads must be at least 1");
        }
        Ok(Config {
            recorder: self.recorder.resolve()?,
            entities: self.entities(),
        })
    }

    /// The sensors given; clap has made sure that they are one of the three sets. In
    /// listing mode there may be none, and the listing is the whole run.
    fn entities(&self) -> Entities {
        if let Some(entity) = &self.consumption_entity {
            return Entities::House(entity.clone());
        }
        let import = self.import_entity.clone().unwrap_or_default();
        match (&self.export_entity, &self.solar_entity) {
            (Some(export), Some(solar)) => Entities::Solar {
                import,
                export: export.clone(),
                solar: solar.clone(),
            },
            _ => Entities::Grid { import },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use clap::CommandFactory;
    use ha_testdb::names::{option_mismatches, out_of_line};

    fn parse(argv: &[&str]) -> Result<Args, clap::Error> {
        let mut all = vec!["lastprofil", "--db", "ha.db"];
        all.extend_from_slice(argv);
        Args::try_parse_from(all)
    }

    fn entities(argv: &[&str]) -> Entities {
        parse(argv)
            .expect("arguments parse")
            .resolve()
            .expect("arguments resolve")
            .entities
    }

    #[test]
    fn defaults_are_the_documented_ones() {
        let args = parse(&["--consumption-entity", "sensor.house"]).unwrap();
        assert_eq!(args.year, 2020);
        assert_eq!(args.csv, PathBuf::from("lastprofil.csv"));
        assert_eq!(args.out, PathBuf::from("lastprofil.html"));
        assert_eq!(args.threads, None);
    }

    #[test]
    fn one_sensor_for_the_whole_house_is_enough() {
        let entities = entities(&["--consumption-entity", "sensor.house"]);
        assert_eq!(entities, Entities::House("sensor.house".to_string()));
        assert_eq!(entities.all(), ["sensor.house"]);
        assert_eq!(entities.balance(), "sensor.house");
    }

    #[test]
    fn so_is_the_import_of_a_house_without_solar_power() {
        let entities = entities(&["--import-entity", "sensor.import"]);
        assert_eq!(entities.all(), ["sensor.import"]);
        assert_eq!(entities.balance(), "sensor.import");
    }

    #[test]
    fn a_house_with_solar_power_needs_all_three_meters() {
        let entities = entities(&[
            "--import-entity",
            "sensor.import",
            "--export-entity",
            "sensor.export",
            "--solar-entity",
            "sensor.solar",
        ]);
        assert_eq!(
            entities.all(),
            ["sensor.import", "sensor.solar", "sensor.export"]
        );
        assert_eq!(
            entities.balance(),
            "sensor.import + sensor.solar - sensor.export"
        );

        let import = ["--import-entity", "sensor.import"];
        for (flag, other) in [("--export-entity", "solar"), ("--solar-entity", "export")] {
            let mut argv = import.to_vec();
            argv.extend([flag, "sensor.x"]);
            let error = parse(&argv).unwrap_err().to_string();
            assert!(error.contains(&format!("--{other}-entity")), "{error}");
        }
        assert!(
            parse(&["--export-entity", "sensor.e", "--solar-entity", "sensor.s"]).is_err(),
            "without the import nothing adds up"
        );
    }

    #[test]
    fn the_whole_house_and_its_meters_are_alternatives() {
        assert!(parse(&[]).is_err());
        assert!(
            parse(&[
                "--consumption-entity",
                "sensor.house",
                "--import-entity",
                "sensor.import"
            ])
            .is_err()
        );
        assert!(parse(&["--list-entities"]).is_ok(), "none needed to list");
    }

    #[test]
    fn rejects_impossible_numbers() {
        let resolve = |argv: &[&str]| {
            let mut all = vec!["--consumption-entity", "sensor.house"];
            all.extend_from_slice(argv);
            parse(&all).expect("arguments parse").resolve()
        };
        assert!(resolve(&["--year", "2024"]).is_ok());
        assert!(resolve(&["--year", "20"]).is_err(), "not a year");
        assert!(resolve(&["--year", "20200"]).is_err());
        assert!(resolve(&["--threads", "0"]).is_err());
        assert!(resolve(&["--max-gap", "0"]).is_err());
        assert!(
            resolve(&["--csv", "x", "--out", "x"]).is_err(),
            "one would overwrite the other"
        );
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
