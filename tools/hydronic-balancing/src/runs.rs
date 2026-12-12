//! The runs file: the balancing's record, one run after the other.
//!
//! Every run is a stretch of days on which the conditions held - every valve open, the
//! doors shut, no night setback - with the heating curve the boiler ran on, every room's
//! target and what was changed before it:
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
//! A Vitotronic with more than one heating circuit - the radiators on its direct circuit,
//! say, and the underfloor heating on a mixer circuit - has a curve for each. The file
//! then lists the circuits and the rooms each heats, and every run gives each circuit's
//! curve by its name:
//!
//! ```toml
//! [[circuit]]
//! name = "Radiators"
//!
//! [[circuit]]
//! name = "Underfloor"
//! rooms = ["Kitchen", "Bathroom"]
//!
//! [[run]]
//! first_day = 2025-01-06
//! heizkurve.Radiators = { neigung = 1.4, niveau = 0 }
//! heizkurve.Underfloor = { neigung = 0.8, niveau = 0 }
//! ```
//!
//! A circuit that leaves out its `rooms` heats every room no other circuit lists. Without
//! any `[[circuit]]`, one circuit heats every room.

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use serde::Deserialize;
use toml::Value;

use ha_rooms::rooms::House;

use crate::curve::{self, DEFAULT_RAUMSOLL, Heizkurve};

/// The targets a room may have, in °C.
pub const TARGETS: std::ops::RangeInclusive<f64> = 10.0..=30.0;

/// The name the one circuit of a file that lists none goes by.
pub const ONE_CIRCUIT: &str = "Heating circuit";

/// The heating circuits and every run, in the order they were made.
#[derive(Debug, Clone, PartialEq)]
pub struct Runs {
    /// The boiler's heating circuits, each with a curve of its own: one holding every
    /// room, unless the file lists them.
    pub circuits: Vec<Circuit>,
    pub runs: Vec<Run>,
}

/// One heating circuit: a curve of its own, and the rooms it heats.
#[derive(Debug, Clone, PartialEq)]
pub struct Circuit {
    pub name: String,
    /// Its rooms, by their place in the rooms file's order.
    pub rooms: Vec<usize>,
}

/// One run of the balancing.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// Its place in the file, from 1.
    pub number: usize,
    pub first_day: NaiveDate,
    /// The last day the conditions held, or `None` for a run still going.
    pub last_day: Option<NaiveDate>,
    /// The curve every circuit ran on, in the circuits' order.
    pub heizkurven: Vec<Heizkurve>,
    /// Whether the file gave each circuit's Raumsoll, rather than leaving the factory
    /// setting.
    pub raumsoll_given: Vec<bool>,
    /// Every room's target in °C, in the rooms file's order.
    pub targets: Vec<f64>,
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
    #[serde(default)]
    circuit: Vec<CircuitEntry>,
    #[serde(default)]
    run: Vec<RunEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CircuitEntry {
    name: String,
    rooms: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunEntry {
    first_day: Option<Value>,
    last_day: Option<Value>,
    heizkurve: Option<toml::Table>,
    targets: Option<toml::Table>,
    #[serde(default)]
    comment: String,
}

/// What a heizkurve takes.
const CURVE_KEYS: [&str; 3] = ["neigung", "niveau", "raumsoll"];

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
        let shared = match &file.targets {
            Some(table) => targets(table, house, "[targets]")?,
            None => Targets::default(),
        };
        let listed = !file.circuit.is_empty();
        let circuits = circuits(file.circuit, house)?;
        ensure!(
            !file.run.is_empty(),
            "it names no runs; start one with [[run]] and give it its first_day, last_day and \
             {}",
            curve_hint(&circuits, listed)
        );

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
                    "{label} has no heizkurve; give the curve the boiler ran on as {}",
                    curve_hint(&circuits, listed)
                );
            };
            let curves = heizkurven(&heizkurve, &circuits, listed, &label)?;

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

            runs.push(Run {
                number,
                first_day,
                last_day,
                heizkurven: curves.iter().map(|(curve, _)| *curve).collect(),
                raumsoll_given: curves.iter().map(|(_, given)| *given).collect(),
                targets: room_targets,
                comment: entry.comment.trim().to_string(),
            });
        }
        Ok(Runs { circuits, runs })
    }
}

/// The circuits the file lists, checked against the house: every room on one of them.
fn circuits(entries: Vec<CircuitEntry>, house: &House) -> Result<Vec<Circuit>> {
    let count = house.room_count();
    if entries.is_empty() {
        return Ok(vec![Circuit {
            name: ONE_CIRCUIT.to_string(),
            rooms: (0..count).collect(),
        }]);
    }
    let labels: Vec<String> = house
        .rooms()
        .map(|(floor, room)| format!("{} / {}", floor.name, room.name))
        .collect();
    let mut circuits: Vec<Circuit> = Vec::with_capacity(entries.len());
    let mut owner: Vec<Option<usize>> = vec![None; count];
    let mut rest: Option<usize> = None;
    for (index, entry) in entries.into_iter().enumerate() {
        let name = entry.name.trim().to_string();
        ensure!(!name.is_empty(), "a circuit has an empty name");
        ensure!(
            !circuits.iter().any(|circuit| circuit.name == name),
            "the circuit {name:?} appears twice"
        );
        ensure!(
            !CURVE_KEYS.contains(&name.as_str()),
            "a circuit is called {name:?}, which a heizkurve takes as its own key; call it \
             something else"
        );
        match entry.rooms {
            None => {
                if let Some(other) = rest {
                    bail!(
                        "the circuits {:?} and {name:?} both leave out their rooms; only one may \
                         take every room the others do not list",
                        circuits[other].name
                    );
                }
                rest = Some(index);
            }
            Some(rooms) => {
                ensure!(
                    !rooms.is_empty(),
                    "the circuit {name:?} lists no rooms; list them, or leave out rooms to give \
                     it every room the others do not list"
                );
                for room in rooms {
                    let found = room_named(&room, house)
                        .with_context(|| format!("the circuit {name:?} lists {room:?}"))?;
                    if let Some(other) = owner[found] {
                        bail!(
                            "{} is on both the circuit {:?} and {name:?}; a room is heated by one",
                            labels[found],
                            circuits[other].name
                        );
                    }
                    owner[found] = Some(index);
                }
            }
        }
        circuits.push(Circuit {
            name,
            rooms: Vec::new(),
        });
    }
    for (room, owner) in owner.iter().enumerate() {
        let Some(circuit) = owner.or(rest) else {
            bail!(
                "{} is on no circuit; list it under one, or leave out one circuit's rooms to \
                 give it every room the others do not list",
                labels[room]
            );
        };
        circuits[circuit].rooms.push(room);
    }
    for circuit in &circuits {
        ensure!(
            !circuit.rooms.is_empty(),
            "the circuit {:?} has no rooms left: the other circuits list them all",
            circuit.name
        );
    }
    Ok(circuits)
}

/// A room as a circuit names it - `Kitchen`, or `First floor / Bathroom` where two floors
/// have one of that name - as its place in the rooms file's order.
fn room_named(name: &str, house: &House) -> Result<usize> {
    let name = name.trim();
    let labelled = house
        .rooms()
        .position(|(floor, room)| format!("{} / {}", floor.name, room.name) == name);
    if let Some(index) = labelled {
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

/// How a run gives its curves, for an error message.
fn curve_hint(circuits: &[Circuit], listed: bool) -> String {
    if listed {
        circuits
            .iter()
            .map(|circuit| format!("heizkurve.{} = {{ ... }}", key(&circuit.name)))
            .collect::<Vec<_>>()
            .join(" and ")
    } else {
        "heizkurve = { neigung = ..., niveau = ... }".to_string()
    }
}

/// A circuit's name as a TOML key: bare where it may be, quoted otherwise.
fn key(name: &str) -> String {
    if name
        .chars()
        .all(|char| char.is_ascii_alphanumeric() || char == '_' || char == '-')
    {
        name.to_string()
    } else {
        format!("{name:?}")
    }
}

/// A run's curves, one per circuit in their order, and whether each gave its Raumsoll.
fn heizkurven(
    table: &toml::Table,
    circuits: &[Circuit],
    listed: bool,
    label: &str,
) -> Result<Vec<(Heizkurve, bool)>> {
    let one_curve = !listed || table.keys().any(|key| CURVE_KEYS.contains(&key.as_str()));
    if one_curve {
        ensure!(
            circuits.len() == 1,
            "{label}'s heizkurve gives one curve, but the file lists {} heating circuits; give \
             each its own, as {}",
            circuits.len(),
            curve_hint(circuits, listed)
        );
        return Ok(vec![heizkurve(table, &format!("{label}'s heizkurve"))?]);
    }
    for name in table.keys() {
        ensure!(
            circuits.iter().any(|circuit| &circuit.name == name),
            "{label}'s heizkurve names a circuit {name:?}, but the file's circuits are {}",
            circuits
                .iter()
                .map(|circuit| format!("{:?}", circuit.name))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    circuits
        .iter()
        .map(|circuit| match table.get(&circuit.name) {
            Some(Value::Table(curve)) => {
                heizkurve(curve, &format!("{label}'s heizkurve for {}", circuit.name))
            }
            Some(other) => bail!(
                "{label}'s heizkurve for {} is {other}; give it as heizkurve.{} = {{ neigung = \
                 ..., niveau = ... }}",
                circuit.name,
                key(&circuit.name)
            ),
            None => bail!(
                "{label} has no heizkurve for the circuit {:?}; give it as heizkurve.{} = {{ \
                 neigung = ..., niveau = ... }}",
                circuit.name,
                key(&circuit.name)
            ),
        })
        .collect()
}

/// One curve, checked against what a Vitotronic can be set to; and whether it gave its
/// Raumsoll.
fn heizkurve(table: &toml::Table, what: &str) -> Result<(Heizkurve, bool)> {
    for key in table.keys() {
        ensure!(
            CURVE_KEYS.contains(&key.as_str()),
            "{what} has an unknown key {key:?}; it takes neigung, niveau and raumsoll"
        );
    }
    let number = |key: &str| -> Result<Option<f64>> {
        match table.get(key) {
            None => Ok(None),
            Some(Value::Integer(whole)) => Ok(Some(*whole as f64)),
            Some(Value::Float(value)) => Ok(Some(*value)),
            Some(other) => bail!("{what} has a {key} of {other}; give it as a number"),
        }
    };
    let (Some(neigung), Some(niveau)) = (number("neigung")?, number("niveau")?) else {
        bail!("{what} needs both its neigung and its niveau");
    };
    let given = number("raumsoll")?;
    let raumsoll = given.unwrap_or(DEFAULT_RAUMSOLL);
    for (key, value, range, unit) in [
        ("neigung", neigung, curve::NEIGUNG, ""),
        ("niveau", niveau, curve::NIVEAU, " K"),
        ("raumsoll", raumsoll, curve::RAUMSOLL, " °C"),
    ] {
        ensure!(
            value.is_finite() && range.contains(&value),
            "{what} has a {key} of {value}; a Vitotronic's runs from {}{unit} to {}{unit}",
            range.start(),
            range.end()
        );
    }
    Ok((
        Heizkurve {
            neigung,
            niveau,
            raumsoll,
        },
        given.is_some(),
    ))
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
              { name = "Bathroom", sensor = "sensor.bath_down" },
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
            first.heizkurven,
            [Heizkurve {
                neigung: 1.4,
                niveau: 0.0,
                raumsoll: 20.0
            }]
        );
        assert_eq!(
            first.raumsoll_given,
            [false],
            "the factory setting stands in"
        );
        assert_eq!(runs.circuits.len(), 1, "one circuit heats every room");
        assert_eq!(runs.circuits[0].rooms, [0, 1, 2, 3]);
        assert_eq!(first.comment, "All open.\nAs found.");
        let second = &runs.runs[1];
        assert_eq!(second.last_day, None, "still going");
        assert_eq!(second.heizkurven[0].raumsoll, 21.0);
        assert_eq!(second.raumsoll_given, [true]);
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
                "unknown key \"slope\"",
            ),
            (
                "[targets]\ndefault = 20\n[[run]]\nfirst_day = 2025-01-06\nheizkurve = { neigung = \"steep\", niveau = 0 }\n",
                "give it as a number",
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

    const CIRCUITS: &str = "[targets]\ndefault = 20\n\n[[circuit]]\nname = \"Radiators\"\n\n\
                            [[circuit]]\nname = \"Mixer circuit\"\n\
                            rooms = [\"Bedroom\", \"Ground floor / Bathroom\"]\n";

    #[test]
    fn every_circuit_has_its_rooms_and_every_run_its_curve_for_each() {
        let runs = parse(&format!(
            "{CIRCUITS}\n[[run]]\nfirst_day = 2025-01-06\n\
             heizkurve.Radiators = {{ neigung = 1.4, niveau = 0 }}\n\
             heizkurve.\"Mixer circuit\" = {{ neigung = 0.6, niveau = 2, raumsoll = 21 }}\n"
        ))
        .unwrap();
        // Living room, Bathroom downstairs, Bedroom, Bathroom upstairs.
        assert_eq!(runs.circuits[0].name, "Radiators");
        assert_eq!(
            runs.circuits[0].rooms,
            [0, 3],
            "every room the other does not list"
        );
        assert_eq!(runs.circuits[1].rooms, [1, 2]);
        let run = &runs.runs[0];
        assert_eq!(run.heizkurven[0].neigung, 1.4);
        assert_eq!(
            run.heizkurven[1],
            Heizkurve {
                neigung: 0.6,
                niveau: 2.0,
                raumsoll: 21.0
            }
        );
        assert_eq!(run.raumsoll_given, [false, true]);
    }

    #[test]
    fn circuit_mistakes_are_named() {
        let run = |curves: &str| format!("{CIRCUITS}[[run]]\nfirst_day = 2025-01-06\n{curves}");
        let cases = [
            (
                run("heizkurve = { neigung = 1.4, niveau = 0 }\n"),
                "gives one curve, but the file lists 2 heating circuits; give each its own, as \
                 heizkurve.Radiators = { ... } and heizkurve.\"Mixer circuit\" = { ... }",
            ),
            (
                run("heizkurve.Radiators = { neigung = 1.4, niveau = 0 }\n"),
                "run 1 has no heizkurve for the circuit \"Mixer circuit\"",
            ),
            (
                run("heizkurve.Radiators = { neigung = 1.4, niveau = 0 }\n\
                     heizkurve.\"Mixer circuit\" = { neigung = 0.6, niveau = 0 }\n\
                     heizkurve.Attic = { neigung = 1, niveau = 0 }\n"),
                "names a circuit \"Attic\", but the file's circuits are \"Radiators\", \
                 \"Mixer circuit\"",
            ),
            (
                run("heizkurve.Radiators = { neigung = 1.4, niveau = 0 }\n\
                     heizkurve.\"Mixer circuit\" = { neigung = 9, niveau = 0 }\n"),
                "run 1's heizkurve for Mixer circuit has a neigung of 9",
            ),
            (
                "[targets]\ndefault = 20\n[[circuit]]\nname = \"A\"\nrooms = [\"Bathroom\"]\n"
                    .to_string(),
                "there is one on Ground floor and on First floor; name it with its floor, as \
                 \"Ground floor / Bathroom\"",
            ),
            (
                "[targets]\ndefault = 20\n[[circuit]]\nname = \"A\"\nrooms = [\"Kitchen\"]\n"
                    .to_string(),
                "the circuit \"A\" lists \"Kitchen\"",
            ),
            (
                "[targets]\ndefault = 20\n[[circuit]]\nname = \"A\"\n[[circuit]]\nname = \"B\"\n"
                    .to_string(),
                "the circuits \"A\" and \"B\" both leave out their rooms",
            ),
            (
                "[targets]\ndefault = 20\n[[circuit]]\nname = \"A\"\nrooms = [\"Bedroom\"]\n"
                    .to_string(),
                "Ground floor / Living room is on no circuit",
            ),
            (
                "[targets]\ndefault = 20\n[[circuit]]\nname = \"A\"\nrooms = [\"Bedroom\"]\n\
                 [[circuit]]\nname = \"B\"\nrooms = [\"Bedroom\"]\n"
                    .to_string(),
                "First floor / Bedroom is on both the circuit \"A\" and \"B\"",
            ),
            (
                "[targets]\ndefault = 20\n[[circuit]]\nname = \"A\"\n[[circuit]]\nname = \"A\"\n\
                 rooms = [\"Bedroom\"]\n"
                    .to_string(),
                "the circuit \"A\" appears twice",
            ),
        ];
        for (text, expected) in cases {
            let message = error(&text);
            assert!(
                message.contains(expected),
                "{expected:?} not in {message:?}"
            );
        }
    }

    #[test]
    fn a_missing_file_says_which() {
        let error = Runs::read(Path::new("/nonexistent/balancing.toml"), &house()).unwrap_err();
        assert!(format!("{error:#}").contains("/nonexistent/balancing.toml"));
    }
}
