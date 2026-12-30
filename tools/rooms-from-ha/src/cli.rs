//! Command line surface for `rooms-from-ha`.

use std::path::PathBuf;

use anyhow::{Result, ensure};
use clap::Parser;

use crate::select::Choices;

/// Write the rooms file heating-energy and hydronic-balancing read from what Home Assistant
/// already knows: its floors, the areas on them, the thermometers in every area, and each
/// area's floor area.
#[derive(Debug, Clone, Parser)]
// A negative area is accepted by the parser so that its message, rather than clap's, says
// what an area must be.
#[command(name = "rooms-from-ha", version, about, long_about = None, allow_negative_numbers = true)]
pub struct Args {
    /// A copy of Home Assistant's registries: core.area_registry, core.floor_registry,
    /// core.device_registry, core.entity_registry, core.label_registry and
    /// core.restore_state, copied out of /config/.storage into one folder.
    #[arg(long, value_name = "DIR")]
    pub storage: PathBuf,

    /// A copy of the recorder database. A thermometer it holds no hourly temperature means
    /// of is left out, as the heating tools could not read it.
    #[arg(long, value_name = "FILE")]
    pub db: Option<PathBuf>,

    /// Leave an area out, by its name or id, such as an unheated garage. Repeat for several.
    #[arg(long, value_name = "AREA")]
    pub skip_area: Vec<String>,

    /// Leave a thermometer out, by its entity id, such as a heating pipe's. Repeat for
    /// several.
    #[arg(long, value_name = "ENTITY_ID")]
    pub skip_sensor: Vec<String>,

    /// The label marking an area heated from the floor, by its name or id [default:
    /// "Underfloor heating"].
    #[arg(long, value_name = "LABEL")]
    pub underfloor_label: Option<String>,

    /// The floor area the heating heats, in m², where some heated rooms have no
    /// thermometer. The rooms' floor areas added up otherwise.
    #[arg(long, value_name = "M2")]
    pub heated_area: Option<f64>,

    /// All the floor area, heated or not, in m², for heating-energy's annual benchmark.
    #[arg(long, value_name = "M2")]
    pub total_area: Option<f64>,

    /// Where to write the rooms file; - writes it to standard output.
    #[arg(long, short, value_name = "FILE", default_value = "rooms.toml")]
    pub out: PathBuf,

    /// Replace a file at --out that this tool did not write, such as one written by hand.
    #[arg(long)]
    pub force: bool,

    /// Also say which thermometers in a room were passed over, and why.
    #[arg(long, short, action = clap::ArgAction::Count)]
    pub verbose: u8,
}

impl Args {
    /// What the command line adds to Home Assistant's rooms, checked.
    pub fn choices(&self) -> Result<Choices> {
        for (name, area) in [
            ("--heated-area", self.heated_area),
            ("--total-area", self.total_area),
        ] {
            if let Some(area) = area {
                ensure!(
                    area.is_finite() && area > 0.0,
                    "{name} must be a floor area in square metres above zero, got {area}"
                );
            }
        }
        Ok(Choices {
            skip_areas: self.skip_area.clone(),
            skip_sensors: self.skip_sensor.clone(),
            underfloor_label: self.underfloor_label.clone(),
            heated_area: self.heated_area,
            total_area: self.total_area,
        })
    }

    /// Whether the file goes to standard output rather than to a file.
    pub fn to_stdout(&self) -> bool {
        self.out.as_os_str() == "-"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use ha_testdb::names::{option_mismatches, out_of_line};

    fn parse(args: &[&str]) -> Args {
        Args::try_parse_from(std::iter::once("rooms-from-ha").chain(args.iter().copied())).unwrap()
    }

    #[test]
    fn skips_repeat_and_areas_must_be_floor_areas() {
        let args = parse(&[
            "--storage",
            "s",
            "--skip-area",
            "Garage",
            "--skip-area",
            "Attic",
            "--total-area",
            "190",
        ]);
        let choices = args.choices().unwrap();
        assert_eq!(choices.skip_areas, ["Garage", "Attic"]);
        assert_eq!(choices.total_area, Some(190.0));
        assert_eq!(args.out, PathBuf::from("rooms.toml"));
        assert!(!args.to_stdout());
        for bad in ["0", "-5", "nan"] {
            let error = parse(&["--storage", "s", "--heated-area", bad])
                .choices()
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("--heated-area must be a floor area"),
                "{error}"
            );
        }
        assert!(parse(&["--storage", "s", "-o", "-"]).to_stdout());
        assert!(
            Args::try_parse_from(["rooms-from-ha"]).is_err(),
            "--storage is needed"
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
