//! The rooms file as written, and what the run says about it.
//!
//! The file starts with where it came from - the command that wrote it - and what was
//! left out of it, so it can be read on its own later. It holds no date: written again
//! from unchanged registries, it comes out the same, and the run says it is unchanged.
//!
//! Its first line marks it as this tool's. A file at the same place without that mark was
//! written some other way - by hand, perhaps - and is not written over without `--force`.

use std::fmt::Write as _;
use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result, ensure};

use ha_rooms::rooms::Heating;

use crate::select::{LeftOut, Rooms};

/// How every file this tool writes begins.
pub const MARK: &str = "# Written by rooms-from-ha";

/// The rooms file: where it came from, what was left out, then the house.
pub fn contents(rooms: &Rooms, command: &str) -> String {
    let mut text = format!(
        "{MARK} from Home Assistant's floors, areas and thermometers:\n#\n#   {}\n#\n\
         # Change the rooms in Home Assistant and run it again, rather than editing this file:\n\
         # the next run writes over it.\n",
        comment(command)
    );
    if !rooms.left_out.is_empty() {
        text.push_str("#\n# Left out:\n");
        for item in &rooms.left_out {
            let _ = writeln!(text, "#   {}", comment(&left_out(item)));
        }
    }
    text.push('\n');
    text.push_str(&rooms.house.to_toml());
    text
}

/// Text that stays on its comment line, whatever an area's name holds.
fn comment(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

fn left_out(item: &LeftOut) -> String {
    format!("{}: {}", item.what, item.why)
}

/// What became of the file at `--out`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    Created,
    Replaced,
    Unchanged,
}

/// Write the rooms file, unless a file there was not written by this tool.
pub fn write(path: &Path, text: &str, force: bool) -> Result<Written> {
    let written = match std::fs::read_to_string(path) {
        Ok(existing) if existing == text => return Ok(Written::Unchanged),
        Ok(existing) => {
            ensure!(
                force || existing.starts_with(MARK),
                "{} was not written by rooms-from-ha - by hand, perhaps - so it is left as it \
                 is; write somewhere else with -o, or give --force to replace it",
                path.display()
            );
            Written::Replaced
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Written::Created,
        Err(error) => {
            return Err(error).with_context(|| format!("failed to read {}", path.display()));
        }
    };
    std::fs::write(path, text).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(written)
}

/// The command line as typed, each word quoted for a shell where it needs to be.
pub fn command_line(words: impl IntoIterator<Item = String>) -> String {
    std::iter::once("rooms-from-ha".to_string())
        .chain(words.into_iter().map(|word| shell_word(&word)))
        .collect::<Vec<_>>()
        .join(" ")
}

fn shell_word(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|character| character.is_alphanumeric() || "-_./=:,+@%".contains(character));
    if plain {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// A room as the summary shows it: its name, thermometers, floor area and heating.
type Row<'a> = (&'a str, String, String, &'a str);

/// Every room, what it is read from, and what was left out - for the terminal.
pub fn summary(rooms: &Rooms, verbose: bool) -> String {
    let house = &rooms.house;
    let rows: Vec<Row<'_>> = house
        .rooms()
        .map(|(_, room)| {
            (
                room.name.as_str(),
                room.sensors.join(" + "),
                room.area.map_or_else(
                    || "no floor area".to_string(),
                    |area| format!("{} m²", square_metres(area)),
                ),
                match room.heating {
                    Heating::Underfloor => "  underfloor",
                    Heating::Radiator => "",
                },
            )
        })
        .collect();
    let names = widest(rows.iter().map(|row| row.0));
    let sensors = widest(rows.iter().map(|row| row.1.as_str()));
    let areas = widest(rows.iter().map(|row| row.2.as_str()));

    let mut text = String::new();
    let mut rows = rows.iter();
    for floor in &house.floors {
        let _ = writeln!(text, "{}", floor.name);
        for (name, sensor, area, heating) in rows.by_ref().take(floor.rooms.len()) {
            let _ = writeln!(
                text,
                "  {name}{}  {sensor}{}  {}{area}{heating}",
                pad(name, names),
                pad(sensor, sensors),
                pad(area, areas),
            );
        }
    }
    for (heading, items) in [
        ("left out", &rooms.left_out),
        ("passed over", &rooms.passed_over),
    ] {
        if items.is_empty() || (heading == "passed over" && !verbose) {
            continue;
        }
        let _ = writeln!(text, "{heading}:");
        for item in items {
            let _ = writeln!(text, "  {}", left_out(item));
        }
    }
    text
}

/// How many characters the widest of these takes.
fn widest<'a>(cells: impl Iterator<Item = &'a str>) -> usize {
    cells.map(|cell| cell.chars().count()).max().unwrap_or(0)
}

fn pad(text: &str, width: usize) -> String {
    " ".repeat(width.saturating_sub(text.chars().count()))
}

/// `32` or `32.5`: as the rooms file writes a floor area.
fn square_metres(area: f64) -> String {
    if area.fract() == 0.0 {
        format!("{area:.0}")
    } else {
        format!("{area}")
    }
}

/// One line on what was written: floors, rooms, thermometers and floor areas.
pub fn counts(rooms: &Rooms) -> String {
    let house = &rooms.house;
    let floors = house.floors.len();
    let room_count = house.room_count();
    let thermometers = house.sensors().count();
    let with_area = house
        .rooms()
        .filter(|(_, room)| room.area.is_some())
        .count();
    let plural = |count: usize, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    format!(
        "{}, {}, {}; {}",
        plural(floors, "floor", "floors"),
        plural(room_count, "room", "rooms"),
        plural(thermometers, "thermometer", "thermometers"),
        match with_area {
            0 => "no floor areas".to_string(),
            all if all == room_count => "every room with its floor area".to_string(),
            some => format!("{some} of the rooms with a floor area"),
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ha_rooms::rooms::House;

    fn rooms() -> Rooms {
        let house = House::parse(
            r#"
            [[floor]]
            name = "Ground floor"
            rooms = [
              { name = "Living room", sensors = ["sensor.sofa", "sensor.desk"], area = 32 },
              { name = "Kitchen", sensor = "sensor.kitchen", area = 14.5, heating = "underfloor" },
            ]
            [[floor]]
            name = "First floor"
            rooms = [{ name = "Bad", sensor = "sensor.bad" }]
            "#,
        )
        .unwrap();
        Rooms {
            house,
            left_out: vec![LeftOut {
                what: "Garage\nnext line".into(),
                why: "no thermometer".into(),
            }],
            passed_over: vec![LeftOut {
                what: "Kitchen / sensor.plug".into(),
                why: "a diagnostic entity".into(),
            }],
        }
    }

    #[test]
    fn the_file_says_where_it_came_from_and_reads_back_as_the_house() {
        let rooms = rooms();
        let text = contents(&rooms, "rooms-from-ha --storage ha-storage");
        assert!(text.starts_with(MARK), "{text}");
        assert!(
            text.contains("#   rooms-from-ha --storage ha-storage\n"),
            "{text}"
        );
        assert!(
            text.contains("#   Garage next line: no thermometer\n"),
            "{text}"
        );
        assert_eq!(House::parse(&text).unwrap(), rooms.house);
    }

    #[test]
    fn the_summary_lines_up_every_room() {
        let summary = summary(&rooms(), false);
        assert_eq!(
            summary,
            "Ground floor\n\
             \x20 Living room  sensor.sofa + sensor.desk          32 m²\n\
             \x20 Kitchen      sensor.kitchen                   14.5 m²  underfloor\n\
             First floor\n\
             \x20 Bad          sensor.bad                 no floor area\n\
             left out:\n\
             \x20 Garage\nnext line: no thermometer\n"
        );
        assert!(super::summary(&rooms(), true).contains("passed over:\n  Kitchen / sensor.plug"));
        assert_eq!(
            counts(&rooms()),
            "2 floors, 3 rooms, 4 thermometers; 2 of the rooms with a floor area"
        );
    }

    #[test]
    fn a_command_line_is_quoted_where_a_shell_needs_it() {
        assert_eq!(
            command_line(
                [
                    "--storage",
                    "ha storage",
                    "--skip-area",
                    "Kid's room",
                    "--total-area=190",
                    ""
                ]
                .map(String::from)
            ),
            "rooms-from-ha --storage 'ha storage' --skip-area 'Kid'\\''s room' --total-area=190 ''"
        );
    }

    #[test]
    fn a_file_written_some_other_way_is_not_written_over() {
        let dir = std::env::temp_dir().join(format!("rooms-from-ha-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rooms.toml");
        let ours = format!("{MARK} from Home Assistant\n");
        let result = (|| -> Result<()> {
            assert_eq!(write(&path, &ours, false)?, Written::Created);
            assert_eq!(write(&path, &ours, false)?, Written::Unchanged);
            assert_eq!(
                write(&path, &format!("{ours}# more\n"), false)?,
                Written::Replaced
            );
            std::fs::write(&path, "[[floor]]\n")?;
            let error = write(&path, &ours, false).unwrap_err();
            assert!(error.to_string().contains("give --force"), "{error}");
            assert_eq!(std::fs::read_to_string(&path)?, "[[floor]]\n");
            assert_eq!(write(&path, &ours, true)?, Written::Replaced);
            assert_eq!(std::fs::read_to_string(&path)?, ours);
            Ok(())
        })();
        std::fs::remove_dir_all(&dir).unwrap();
        result.unwrap();
    }
}
