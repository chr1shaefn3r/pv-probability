//! The runs file: the balancing's record, one run after the other.
//!
//! Every run is a stretch of days on which the conditions held - every valve open, the
//! doors shut, no night setback - with the Heizkurve (heating curve) the boiler ran on,
//! every room's target and what was changed before it:
//!
//! ```toml
//! [targets]
//! default = 20
//! "Living room" = 21
//! Bathroom = 22
//!
//! [[run]]
//! first_day = 2025-01-06
//! last_day = 2025-01-10
//! heizkurve = { neigung = 1.4, niveau = 0 }
//! comment = "Every thermostat head off, every valve insert fully open, as found."
//!
//! [[run]]
//! first_day = 2025-01-13
//! last_day = 2025-01-17
//! heizkurve = { neigung = 1.4, niveau = -2 }
//! targets = { Bedroom = 18 }
//! comment = "Niveau 0 to -2. Bedroom insert 6 to 3."
//! ```
//!
//! `[targets]` holds for every run, and a run's own `targets` for that run alone. A room
//! is named alone, or within its floor where two floors have one of the same name -
//! `"First floor" = { Bathroom = 22 }` - and `default` stands for every room not named.
//! The most specific entry wins; of two equally specific, the run's own.
//!
//! The last run may leave out its `last_day`: it is still going, and is read up to the
//! last day on record.
//!
//! The curve is set for the coldest room against its target: the lowest curve that heats
//! every room. A room whose radiator is too small for the curve wanted - an old radiator on
//! a low supply temperature - would push it up for every room, so the file may list it:
//!
//! ```toml
//! undersupplied = ["Bathroom"]
//! ```
//!
//! at the top of the file, before `[targets]`. The curve is then set for the others, and the
//! report says how far short the room stays.
//! A run's own `undersupplied` replaces the file's for that run - after a bigger radiator
//! went in, say. A room is named alone, or as `"First floor / Bathroom"` where two floors
//! have one of that name.
//!
//! A run may say where every valve and floor loop was set, for the report to suggest where
//! to set them next:
//!
//! ```toml
//! valve = "RA-N 15"
//!
//! [[run]]
//! settings = { "Living room" = "N", Bedroom = 4, Kitchen = 1.5 }
//! ```
//!
//! A radiator's valve by its presetting, 1 to 7 in half steps or `"N"`, and a floor loop
//! by its flow in l/min, as the rooms file's `heating` says the room is heated. A run names
//! the ones it changed; every other room keeps the setting of the run before. `valve`, at
//! the top of the file, is the valve body the presettings are read by - [`Valve`].

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use serde::Deserialize;
use toml::Value;

use ha_rooms::rooms::{Heating, House};

use crate::curve::{self, DEFAULT_RAUMSOLL, Heizkurve};
use crate::valves::{FLOWS, Setting, Valve};

/// The targets a room may have, in °C.
pub const TARGETS: std::ops::RangeInclusive<f64> = 10.0..=30.0;

/// Every run, in the order they were made.
#[derive(Debug, Clone, PartialEq)]
pub struct Runs {
    pub runs: Vec<Run>,
    /// The radiators' valve body, which their presettings are read by.
    pub valve: Valve,
}

/// One run of the balancing.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// Its place in the file, from 1.
    pub number: usize,
    pub first_day: NaiveDate,
    /// The last day the conditions held, or `None` for a run still going.
    pub last_day: Option<NaiveDate>,
    pub heizkurve: Heizkurve,
    /// Whether the file gave the Raumsoll, rather than leaving the factory setting.
    pub raumsoll_given: bool,
    /// Every room's target in °C, in the rooms file's order.
    pub targets: Vec<f64>,
    /// The rooms the curve is not raised for, as their radiators are too small for it, by
    /// their place in the rooms file's order.
    pub undersupplied: Vec<usize>,
    /// Where every room's valve or floor loop was set, in the rooms file's order: `None`
    /// for one no run so far has given.
    pub settings: Vec<Option<Setting>>,
    /// The rooms whose setting the run changed, with where it was set before.
    pub changed: Vec<(usize, Setting)>,
    /// What was changed before the run, and anything else worth keeping, as written.
    pub comment: String,
}

impl Run {
    pub fn label(&self) -> String {
        format!("Run {}", self.number)
    }
}

/// The file as written, before it is checked.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    targets: Option<toml::Table>,
    undersupplied: Option<Vec<String>>,
    valve: Option<String>,
    #[serde(default)]
    run: Vec<RunEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunEntry {
    first_day: Option<Value>,
    last_day: Option<Value>,
    heizkurve: Option<HeizkurveEntry>,
    targets: Option<toml::Table>,
    undersupplied: Option<Vec<String>>,
    settings: Option<toml::Table>,
    #[serde(default)]
    comment: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HeizkurveEntry {
    neigung: Option<f64>,
    niveau: Option<f64>,
    raumsoll: Option<f64>,
}

/// One targets table, checked against the house.
#[derive(Debug, Default)]
struct Targets {
    default: Option<f64>,
    /// By room name, for every room of that name.
    rooms: Vec<(String, f64)>,
    /// By floor and room name.
    floors: Vec<(String, String, f64)>,
}

impl Targets {
    fn room(&self, name: &str) -> Option<f64> {
        self.rooms
            .iter()
            .find(|(room, _)| room == name)
            .map(|(_, target)| *target)
    }

    fn on_floor(&self, floor: &str, name: &str) -> Option<f64> {
        self.floors
            .iter()
            .find(|(on, room, _)| on == floor && room == name)
            .map(|(_, _, target)| *target)
    }
}

impl Runs {
    /// Read and check a runs file against the house it balances.
    pub fn read(path: &Path, house: &House) -> Result<Runs> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read the runs file {}", path.display()))?;
        Runs::parse(&text, house).with_context(|| format!("in the runs file {}", path.display()))
    }

    /// Parse and check the contents of a runs file.
    pub fn parse(text: &str, house: &House) -> Result<Runs> {
        let file: File = toml::from_str(text).context("not a valid runs file")?;
        ensure!(
            !file.run.is_empty(),
            "it names no runs; start one with [[run]] and give it its first_day, last_day and \
             heizkurve = {{ neigung = ..., niveau = ... }}"
        );
        let shared = match &file.targets {
            Some(table) => targets(table, house, "[targets]")?,
            None => Targets::default(),
        };
        let shared_undersupplied = match &file.undersupplied {
            Some(names) => rooms_named(names, house, "undersupplied")?,
            None => Vec::new(),
        };
        let valve = match &file.valve {
            Some(name) => Valve::parse(name).with_context(|| {
                format!(
                    "valve is {name:?}; the presettings are read for a Danfoss {}",
                    Valve::names()
                )
            })?,
            None => Valve::default(),
        };
        let mut settings: Vec<Option<Setting>> = vec![None; house.room_count()];

        let mut runs: Vec<Run> = Vec::with_capacity(file.run.len());
        let count = file.run.len();
        for (index, entry) in file.run.into_iter().enumerate() {
            let number = index + 1;
            let label = format!("run {number}");
            let first_day = match &entry.first_day {
                Some(value) => date(value, &format!("{label}'s first_day"))?,
                None => bail!("{label} has no first_day; give the day its conditions were set up"),
            };
            let last_day = entry
                .last_day
                .as_ref()
                .map(|value| date(value, &format!("{label}'s last_day")))
                .transpose()?;
            if let Some(last_day) = last_day {
                ensure!(
                    last_day >= first_day,
                    "{label} ends on {last_day}, before it starts on {first_day}"
                );
            } else {
                ensure!(
                    number == count,
                    "{label} has no last_day, so it would still be going; only the last run \
                     may leave it out"
                );
            }
            if let Some(previous) = runs.last() {
                let previous_end = previous.last_day.expect("only the last run is open");
                ensure!(
                    first_day > previous_end,
                    "{label} starts on {first_day}, before run {} ended on {previous_end}; list \
                     the runs in the order they were made, each after the last",
                    previous.number
                );
            }

            let Some(heizkurve) = entry.heizkurve else {
                bail!(
                    "{label} has no heizkurve; give the curve the boiler ran on as heizkurve = \
                     {{ neigung = ..., niveau = ... }}"
                );
            };
            let (Some(neigung), Some(niveau)) = (heizkurve.neigung, heizkurve.niveau) else {
                bail!("{label}'s heizkurve needs both its neigung and its niveau");
            };
            let raumsoll = heizkurve.raumsoll.unwrap_or(DEFAULT_RAUMSOLL);
            for (key, value, range, unit) in [
                ("neigung", neigung, curve::NEIGUNG, ""),
                ("niveau", niveau, curve::NIVEAU, " K"),
                ("raumsoll", raumsoll, curve::RAUMSOLL, " °C"),
            ] {
                ensure!(
                    value.is_finite() && range.contains(&value),
                    "{label}'s heizkurve has a {key} of {value}; a Vitotronic's runs from {}{unit} \
                     to {}{unit}",
                    range.start(),
                    range.end()
                );
            }

            let own = match &entry.targets {
                Some(table) => targets(table, house, &format!("{label}'s targets"))?,
                None => Targets::default(),
            };
            let mut room_targets = Vec::with_capacity(house.room_count());
            for (floor, room) in house.rooms() {
                let target = own
                    .on_floor(&floor.name, &room.name)
                    .or_else(|| shared.on_floor(&floor.name, &room.name))
                    .or_else(|| own.room(&room.name))
                    .or_else(|| shared.room(&room.name))
                    .or(own.default)
                    .or(shared.default);
                let Some(target) = target else {
                    bail!(
                        "{label} has no target for {} / {}; give [targets] a default, or the \
                         room one of its own",
                        floor.name,
                        room.name
                    );
                };
                room_targets.push(target);
            }

            let undersupplied = match &entry.undersupplied {
                Some(names) => rooms_named(names, house, &format!("{label}'s undersupplied"))?,
                None => shared_undersupplied.clone(),
            };

            let mut changed = Vec::new();
            if let Some(table) = &entry.settings {
                for (room, setting) in room_settings(table, house, &format!("{label}'s settings"))?
                {
                    if let Some(before) = settings[room].filter(|before| *before != setting) {
                        changed.push((room, before));
                    }
                    settings[room] = Some(setting);
                }
                changed.sort_by_key(|(room, _)| *room);
            }

            runs.push(Run {
                number,
                first_day,
                last_day,
                heizkurve: Heizkurve {
                    neigung,
                    niveau,
                    raumsoll,
                },
                raumsoll_given: heizkurve.raumsoll.is_some(),
                targets: room_targets,
                undersupplied,
                settings: settings.clone(),
                changed,
                comment: entry.comment.trim().to_string(),
            });
        }
        Ok(Runs { runs, valve })
    }
}

/// Rooms as a list names them - `Kitchen`, or `First floor / Bathroom` where two floors
/// have one of that name - as their places in the rooms file's order, in that order.
fn rooms_named(names: &[String], house: &House, whose: &str) -> Result<Vec<usize>> {
    let mut found: Vec<usize> = Vec::with_capacity(names.len());
    for name in names {
        let room = room_named(name, house).with_context(|| format!("{whose} names {name:?}"))?;
        if !found.contains(&room) {
            found.push(room);
        }
    }
    found.sort_unstable();
    Ok(found)
}

/// A room by its name alone, or by its floor and name, as its place in the rooms file's
/// order.
fn room_named(name: &str, house: &House) -> Result<usize> {
    let name = name.trim();
    if let Some(index) = house
        .rooms()
        .position(|(floor, room)| format!("{} / {}", floor.name, room.name) == name)
    {
        return Ok(index);
    }
    let found: Vec<(usize, &str)> = house
        .rooms()
        .enumerate()
        .filter(|(_, (_, room))| room.name == name)
        .map(|(index, (floor, _))| (index, floor.name.as_str()))
        .collect();
    match found.as_slice() {
        [(index, _)] => Ok(*index),
        [] => {
            let mut names: Vec<&str> = house.rooms().map(|(_, room)| room.name.as_str()).collect();
            names.dedup();
            bail!(
                "the rooms file has no room of that name; its rooms are {}",
                names.join(", ")
            )
        }
        several => bail!(
            "there is one on {}; name it with its floor, as \"{} / {name}\"",
            several
                .iter()
                .map(|(_, floor)| *floor)
                .collect::<Vec<_>>()
                .join(" and on "),
            several[0].1
        ),
    }
}

/// A run's settings table: every room it names, by its place in the rooms file's order,
/// with where its valve or floor loop was set.
fn room_settings(table: &toml::Table, house: &House, whose: &str) -> Result<Vec<(usize, Setting)>> {
    let heatings: Vec<Heating> = house.rooms().map(|(_, room)| room.heating).collect();
    let mut found = Vec::with_capacity(table.len());
    for (name, value) in table {
        let room = room_named(name, house).with_context(|| format!("{whose} names {name:?}"))?;
        let what = format!("{whose}: {name}");
        let number = match value {
            Value::Integer(whole) => Some(*whole as f64),
            Value::Float(number) => Some(*number),
            _ => None,
        };
        let setting = match heatings[room] {
            Heating::Radiator => match (value, number) {
                (Value::String(text), _) if text.trim().eq_ignore_ascii_case("n") => Setting::Open,
                (_, Some(presetting))
                    if (1.0..=7.0).contains(&presetting) && (presetting * 2.0).fract() == 0.0 =>
                {
                    Setting::Preset(presetting)
                }
                _ => bail!(
                    "{what} is {value}; a radiator valve is preset from 1 to 7 in half steps, or \
                     \"N\" for none - a floor loop's flow would need heating = \"underfloor\" \
                     in the rooms file"
                ),
            },
            Heating::Underfloor => match number {
                Some(flow) if flow.is_finite() && FLOWS.contains(&flow) => Setting::Flow(flow),
                _ => bail!(
                    "{what} is {value}; the room is heated from the floor, so give its loop's \
                     flow in l/min, between {} and {}",
                    FLOWS.start(),
                    FLOWS.end()
                ),
            },
        };
        if let Some((_, before)) = found.iter().find(|(known, _)| *known == room) {
            bail!("{what}: the room is named twice, as {before} and {setting}");
        }
        found.push((room, setting));
    }
    Ok(found)
}

/// A date as the file gives it: a TOML date, `2025-01-06`, or the same in quotes.
fn date(value: &Value, what: &str) -> Result<NaiveDate> {
    let date = match value {
        Value::Datetime(datetime) if datetime.time.is_none() && datetime.offset.is_none() => {
            datetime.date.and_then(|date| {
                NaiveDate::from_ymd_opt(
                    i32::from(date.year),
                    u32::from(date.month),
                    u32::from(date.day),
                )
            })
        }
        Value::String(text) => NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").ok(),
        _ => None,
    };
    date.with_context(|| format!("{what} must be a day like 2025-01-06, not {value}"))
}

/// Check one targets table against the house.
fn targets(table: &toml::Table, house: &House, whose: &str) -> Result<Targets> {
    let mut targets = Targets::default();
    let room_names = || {
        let mut names: Vec<&str> = house.rooms().map(|(_, room)| room.name.as_str()).collect();
        names.dedup();
        names.join(", ")
    };
    for (key, value) in table {
        ensure!(
            key != "undersupplied" && key != "valve",
            "{whose} holds {key}: write it at the top of the file, before [targets] - below a \
             table, TOML counts it as one of the table's keys"
        );
        if let Value::Table(rooms) = value {
            let Some(floor) = house.floors.iter().find(|floor| &floor.name == key) else {
                bail!(
                    "{whose} has a table {key:?}, but the rooms file has no floor of that name; \
                     its floors are {}",
                    house
                        .floors
                        .iter()
                        .map(|floor| floor.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            };
            for (name, value) in rooms {
                ensure!(
                    floor.rooms.iter().any(|room| &room.name == name),
                    "{whose} names {key:?} / {name:?}, but {key:?} has no room of that name; its \
                     rooms are {}",
                    floor
                        .rooms
                        .iter()
                        .map(|room| room.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                let target = temperature(value, &format!("{whose}: {key} / {name}"))?;
                targets.floors.push((key.clone(), name.clone(), target));
            }
            continue;
        }
        let target = temperature(value, &format!("{whose}: {key}"))?;
        if key == "default" {
            targets.default = Some(target);
        } else {
            ensure!(
                house.rooms().any(|(_, room)| &room.name == key),
                "{whose} names {key:?}, but the rooms file has no room of that name; its rooms are \
                 {}",
                room_names()
            );
            targets.rooms.push((key.clone(), target));
        }
    }
    Ok(targets)
}

/// A target temperature, in °C.
fn temperature(value: &Value, what: &str) -> Result<f64> {
    let celsius = match value {
        Value::Integer(whole) => *whole as f64,
        Value::Float(celsius) => *celsius,
        other => bail!("{what} is {other}; give the room's target in °C"),
    };
    ensure!(
        celsius.is_finite() && TARGETS.contains(&celsius),
        "{what} is {celsius} °C; a room's target lies between {} and {} °C",
        TARGETS.start(),
        TARGETS.end()
    );
    Ok(celsius)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn house() -> House {
        House::parse(
            r#"
            [[floor]]
            name = "Ground floor"
            rooms = [
              { name = "Living room", sensor = "sensor.living" },
              { name = "Bathroom", sensor = "sensor.bath_down", heating = "underfloor" },
            ]
            [[floor]]
            name = "First floor"
            rooms = [
              { name = "Bedroom", sensor = "sensor.bedroom" },
              { name = "Bathroom", sensor = "sensor.bath_up" },
            ]
            "#,
        )
        .unwrap()
    }

    const RUN: &str = "[[run]]\nfirst_day = 2025-01-06\nlast_day = 2025-01-10\n\
                       heizkurve = { neigung = 1.4, niveau = 0 }\n";

    fn parse(text: &str) -> Result<Runs> {
        Runs::parse(text, &house())
    }

    fn error(text: &str) -> String {
        format!("{:#}", parse(text).unwrap_err())
    }

    #[test]
    fn a_run_has_its_days_its_curve_and_its_comment() {
        let runs = parse(&format!(
            "[targets]\ndefault = 20\n{RUN}comment = \"\"\"\nAll open.\nAs found.\n\"\"\"\n\
             [[run]]\nfirst_day = \"2025-01-13\"\nheizkurve = {{ neigung = 1.2, niveau = -2, \
             raumsoll = 21 }}\n"
        ))
        .unwrap();
        assert_eq!(runs.runs.len(), 2);
        let first = &runs.runs[0];
        assert_eq!(first.number, 1);
        assert_eq!(first.label(), "Run 1");
        assert_eq!(
            first.first_day,
            NaiveDate::from_ymd_opt(2025, 1, 6).unwrap()
        );
        assert_eq!(first.last_day, NaiveDate::from_ymd_opt(2025, 1, 10));
        assert_eq!(
            first.heizkurve,
            Heizkurve {
                neigung: 1.4,
                niveau: 0.0,
                raumsoll: 20.0
            }
        );
        assert!(!first.raumsoll_given, "the factory setting stands in");
        assert_eq!(first.comment, "All open.\nAs found.");
        let second = &runs.runs[1];
        assert_eq!(second.last_day, None, "still going");
        assert_eq!(second.heizkurve.raumsoll, 21.0);
        assert!(second.raumsoll_given);
    }

    #[test]
    fn the_most_specific_target_wins_and_a_runs_own_beats_the_files() {
        let runs = parse(&format!(
            "[targets]\ndefault = 20\nBathroom = 22\n\"First floor\" = {{ Bathroom = 23 }}\n\
             {RUN}\n[[run]]\nfirst_day = 2025-01-13\nlast_day = 2025-01-14\n\
             heizkurve = {{ neigung = 1.4, niveau = 0 }}\n\
             targets = {{ default = 19, Bathroom = 24, Bedroom = 18 }}\n"
        ))
        .unwrap();
        // Living room, Bathroom downstairs, Bedroom, Bathroom upstairs.
        assert_eq!(runs.runs[0].targets, [20.0, 22.0, 20.0, 23.0]);
        // The run's default and its rooms beat the file's; the bathroom upstairs, named
        // with its floor in the file, is more specific than either.
        assert_eq!(runs.runs[1].targets, [19.0, 24.0, 18.0, 23.0]);
    }

    #[test]
    fn every_room_needs_a_target() {
        let message = error(&format!("[targets]\nBathroom = 22\n{RUN}"));
        assert!(
            message.contains("run 1 has no target for Ground floor / Living room"),
            "{message}"
        );
    }

    #[test]
    fn mistakes_are_named() {
        let cases = [
            ("", "names no runs"),
            (
                "[targets]\ndefault = 20\nKitchen = 20\n[[run]]",
                "no room of that name",
            ),
            (
                "[targets]\nAttic = { Den = 18 }\n[[run]]\n",
                "no floor of that name",
            ),
            (
                "[targets]\n\"First floor\" = { Kitchen = 18 }\n[[run]]\n",
                "has no room of that name",
            ),
            ("[targets]\ndefault = 45\n[[run]]\n", "between 10 and 30"),
            (
                "[targets]\ndefault = \"warm\"\n[[run]]\n",
                "give the room's target in °C",
            ),
            (
                "[targets]\ndefault = 20\n[[run]]\nlast_day = 2025-01-10\n",
                "run 1 has no first_day",
            ),
            (
                "[targets]\ndefault = 20\n[[run]]\nfirst_day = 2025-01-06\n",
                "run 1 has no heizkurve",
            ),
            (
                "[targets]\ndefault = 20\n[[run]]\nfirst_day = 2025-01-06\nheizkurve = { neigung = 1.4 }\n",
                "needs both its neigung and its niveau",
            ),
            (
                "[targets]\ndefault = 20\n[[run]]\nfirst_day = 2025-01-06\nheizkurve = { neigung = 14, niveau = 0 }\n",
                "a neigung of 14; a Vitotronic's runs from 0.2 to 3.5",
            ),
            (
                "[targets]\ndefault = 20\n[[run]]\nfirst_day = 2025-01-06\nheizkurve = { neigung = 1.4, niveau = 0, slope = 2 }\n",
                "unknown field",
            ),
            (
                "[targets]\ndefault = 20\n[[run]]\nfirst_day = 2025-01-06T08:00:00\nheizkurve = { neigung = 1.4, niveau = 0 }\n",
                "must be a day like 2025-01-06",
            ),
            (
                "[targets]\ndefault = 20\n[[run]]\nfirst_day = 2025-01-06\nlast_day = 2025-01-02\nheizkurve = { neigung = 1.4, niveau = 0 }\n",
                "ends on 2025-01-02, before it starts",
            ),
        ];
        for (text, expected) in cases {
            let message = error(text);
            assert!(
                message.contains(expected),
                "{expected:?} not in {message:?}"
            );
        }
    }

    #[test]
    fn runs_come_one_after_the_other_and_only_the_last_may_be_open() {
        let open_first = error(
            "[targets]\ndefault = 20\n[[run]]\nfirst_day = 2025-01-06\n\
             heizkurve = { neigung = 1.4, niveau = 0 }\n\
             [[run]]\nfirst_day = 2025-01-13\nheizkurve = { neigung = 1.4, niveau = 0 }\n",
        );
        assert!(open_first.contains("only the last run"), "{open_first}");
        let overlapping = error(&format!(
            "[targets]\ndefault = 20\n{RUN}[[run]]\nfirst_day = 2025-01-10\n\
             heizkurve = {{ neigung = 1.4, niveau = 0 }}\n"
        ));
        assert!(
            overlapping.contains("run 2 starts on 2025-01-10, before run 1 ended on 2025-01-10"),
            "{overlapping}"
        );
    }

    #[test]
    fn rooms_listed_as_undersupplied_hold_for_every_run_unless_one_says_otherwise() {
        let runs = parse(&format!(
            "undersupplied = [\"Bedroom\", \"Ground floor / Bathroom\"]\n[targets]\ndefault = 20\n\
             {RUN}\n[[run]]\nfirst_day = 2025-01-13\nheizkurve = {{ neigung = 1.4, niveau = 0 }}\n\
             undersupplied = []\n"
        ))
        .unwrap();
        // Living room, Bathroom downstairs, Bedroom, Bathroom upstairs.
        assert_eq!(runs.runs[0].undersupplied, [1, 2]);
        assert!(
            runs.runs[1].undersupplied.is_empty(),
            "a bigger radiator went in"
        );
        let ambiguous = error(&format!(
            "undersupplied = [\"Bathroom\"]\n[targets]\ndefault = 20\n{RUN}"
        ));
        assert!(
            ambiguous.contains("undersupplied names \"Bathroom\"")
                && ambiguous.contains("as \"Ground floor / Bathroom\""),
            "{ambiguous}"
        );
        let unknown = error(&format!(
            "undersupplied = [\"Attic\"]\n[targets]\ndefault = 20\n{RUN}"
        ));
        assert!(unknown.contains("no room of that name"), "{unknown}");
        // Written below [targets], TOML reads it as one of the targets.
        let misplaced = error(&format!(
            "[targets]\ndefault = 20\nundersupplied = [\"Bedroom\"]\n{RUN}"
        ));
        assert!(misplaced.contains("before [targets]"), "{misplaced}");
    }

    #[test]
    fn settings_carry_over_from_run_to_run_and_say_what_changed() {
        let runs = parse(&format!(
            "valve = \"RA-N 10\"\n[targets]\ndefault = 20\n{RUN}\
             settings = {{ \"Living room\" = \"N\", \"Ground floor / Bathroom\" = 1.5, Bedroom = 6 }}\n\
             [[run]]\nfirst_day = 2025-01-13\nlast_day = 2025-01-14\n\
             heizkurve = {{ neigung = 1.4, niveau = 0 }}\n\
             settings = {{ Bedroom = 4.5, \"Living room\" = \"n\" }}\n\
             [[run]]\nfirst_day = 2025-01-16\nheizkurve = {{ neigung = 1.4, niveau = 0 }}\n"
        ))
        .unwrap();
        assert_eq!(runs.valve, Valve::RaN10);
        // Living room, Bathroom downstairs, Bedroom, Bathroom upstairs.
        let first = &runs.runs[0];
        assert_eq!(
            first.settings,
            [
                Some(Setting::Open),
                Some(Setting::Flow(1.5)),
                Some(Setting::Preset(6.0)),
                None
            ]
        );
        assert!(first.changed.is_empty(), "nothing before it");
        let second = &runs.runs[1];
        assert_eq!(second.settings[2], Some(Setting::Preset(4.5)));
        assert_eq!(second.settings[1], Some(Setting::Flow(1.5)), "carried over");
        // The living room was named again, at the same setting: no change.
        assert_eq!(second.changed, [(2, Setting::Preset(6.0))]);
        assert_eq!(runs.runs[2].settings, second.settings);
        assert!(runs.runs[2].changed.is_empty());
        assert_eq!(
            parse(&format!("[targets]\ndefault = 20\n{RUN}"))
                .unwrap()
                .valve,
            Valve::RaN15
        );
    }

    #[test]
    fn settings_suit_how_the_room_is_heated() {
        let with = |settings: &str| {
            error(&format!(
                "[targets]\ndefault = 20\n{RUN}settings = {{ {settings} }}\n"
            ))
        };
        let cases = [
            ("Bedroom = 4.3", "preset from 1 to 7 in half steps"),
            ("Bedroom = 8", "preset from 1 to 7 in half steps"),
            ("Bedroom = \"open\"", "preset from 1 to 7 in half steps"),
            (
                "\"Ground floor / Bathroom\" = \"N\"",
                "give its loop's flow in l/min",
            ),
            (
                "\"Ground floor / Bathroom\" = 0",
                "give its loop's flow in l/min",
            ),
            ("Attic = 3", "no room of that name"),
            ("Bathroom = 3", "name it with its floor"),
            (
                "Bedroom = 4, \"First floor / Bedroom\" = 5",
                "named twice, as 4 and 5",
            ),
        ];
        for (settings, expected) in cases {
            let message = with(settings);
            assert!(
                message.contains(expected),
                "{expected:?} not in {message:?}"
            );
        }
        let unknown = error(&format!("valve = \"RA-U\"\n[targets]\ndefault = 20\n{RUN}"));
        assert!(
            unknown.contains("RA-N 10, RA-N 15, RA-N 20, RA-N 25"),
            "{unknown}"
        );
        let misplaced = error(&format!(
            "[targets]\ndefault = 20\nvalve = \"RA-N 10\"\n{RUN}"
        ));
        assert!(misplaced.contains("holds valve"), "{misplaced}");
    }

    #[test]
    fn a_missing_file_says_which() {
        let error = Runs::read(Path::new("/nonexistent/runs.toml"), &house()).unwrap_err();
        assert!(format!("{error:#}").contains("/nonexistent/runs.toml"));
    }
}
