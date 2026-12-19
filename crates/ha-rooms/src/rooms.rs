//! The house: its floors, the rooms on each, and the thermometers in every room.
//!
//! Far too many pairs to type as command line arguments, so they live in a TOML file:
//!
//! ```toml
//! [[floor]]
//! name = "Ground floor"
//! rooms = [
//!   { name = "Living room", sensor = "sensor.living_room_temperature" },
//!   { name = "Kitchen", sensor = "sensor.kitchen_temperature" },
//! ]
//!
//! [[floor]]
//! name = "First floor"
//! rooms = [
//!   { name = "Bedroom", sensor = "sensor.bedroom_temperature" },
//! ]
//! ```
//!
//! A room with more than one thermometer lists them all, and is counted by their mean:
//!
//! ```toml
//! rooms = [
//!   { name = "Living room", sensors = ["sensor.sofa_temperature", "sensor.desk_temperature"] },
//! ]
//! ```
//!
//! A room's floor area, in square metres, weighs it in the house's temperature, which the
//! heat loss coefficient is worked out from:
//!
//! ```toml
//! rooms = [
//!   { name = "Living room", sensor = "sensor.living_room_temperature", area = 32.5 },
//! ]
//! ```
//!
//! A room heated from the floor rather than by radiators says so, for hydronic-balancing:
//! it gives off heat nearly in step with the water, and is balanced at its loop on the
//! manifold:
//!
//! ```toml
//! rooms = [
//!   { name = "Bathroom", sensor = "sensor.bathroom_temperature", heating = "underfloor" },
//! ]
//! ```
//!
//! The annual benchmark divides a year's heating energy by the floor area it heats - the
//! rooms' areas added up, unless the house says otherwise - and by all the floor, heated
//! or not, if the house gives it:
//!
//! ```toml
//! [house]
//! heated_area = 140
//! total_area = 190
//! ```
//!
//! Floors and rooms keep the order the file gives them, which is the order the report
//! shows them in.
//!
//! [`House::to_toml`] writes a house back out in the same shape, for the tool that makes
//! the file from what Home Assistant already knows about the rooms.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

/// Every floor of the house, top to bottom or bottom to top - whichever the file chose.
#[derive(Debug, Clone, PartialEq)]
pub struct House {
    pub floors: Vec<Floor>,
    /// The floor area the heating heats, in m², if the file gives it rather than leaving it
    /// to the rooms' areas.
    pub heated_area: Option<f64>,
    /// All the floor area, heated or not, in m², if the file gives it.
    pub total_area: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Floor {
    pub name: String,
    pub rooms: Vec<Room>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Room {
    pub name: String,
    /// The room's thermometers, as Home Assistant entity or statistic ids: one or more,
    /// in the file's order.
    pub sensors: Vec<String>,
    /// Its floor area in square metres, if the file gives it.
    pub area: Option<f64>,
    /// How it is heated.
    pub heating: Heating,
}

/// How a room is heated: what gives off the heat the water brings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Heating {
    /// Radiators: quick to follow the water, set at their valves.
    #[default]
    Radiator,
    /// Pipes in the floor: slow to follow the water, as the screed holds days of heat,
    /// and set at their loops on the manifold.
    Underfloor,
}

impl Heating {
    /// `radiator`, `underfloor`: as the rooms file writes it.
    pub fn name(self) -> &'static str {
        match self {
            Heating::Radiator => "radiator",
            Heating::Underfloor => "underfloor",
        }
    }
}

/// The file as written, before it is checked.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    house: Option<HouseEntry>,
    #[serde(default)]
    floor: Vec<FloorEntry>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct HouseEntry {
    heated_area: Option<f64>,
    total_area: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FloorEntry {
    name: String,
    #[serde(default)]
    rooms: Vec<RoomEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoomEntry {
    name: String,
    /// The one thermometer of a room that has one...
    sensor: Option<String>,
    /// ... or every thermometer of a room that has several.
    sensors: Option<Vec<String>>,
    /// Floor area in square metres.
    area: Option<f64>,
    /// `radiator` (the default) or `underfloor`.
    heating: Option<Heating>,
}

impl House {
    /// Read and check a rooms file.
    pub fn read(path: &Path) -> Result<House> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read the rooms file {}", path.display()))?;
        House::parse(&text).with_context(|| format!("in the rooms file {}", path.display()))
    }

    /// Parse and check the contents of a rooms file.
    pub fn parse(text: &str) -> Result<House> {
        let file: File = toml::from_str(text).context("not a valid rooms file")?;
        ensure!(
            !file.floor.is_empty(),
            "it names no floors; start one with [[floor]] and give it a name and its rooms"
        );

        let mut floors = Vec::with_capacity(file.floor.len());
        let mut owners: HashMap<String, String> = HashMap::new();
        for entry in file.floor {
            let floor_name = entry.name.trim().to_string();
            ensure!(!floor_name.is_empty(), "a floor has an empty name");
            ensure!(
                !floors.iter().any(|floor: &Floor| floor.name == floor_name),
                "the floor {floor_name:?} appears twice"
            );
            ensure!(
                !entry.rooms.is_empty(),
                "the floor {floor_name:?} has no rooms; list them as rooms = [{{ name = ..., \
                 sensor = ... }}]"
            );

            let mut rooms: Vec<Room> = Vec::with_capacity(entry.rooms.len());
            for room in entry.rooms {
                let name = room.name.trim().to_string();
                let label = format!("{floor_name} / {name}");
                ensure!(
                    !name.is_empty(),
                    "a room on {floor_name:?} has an empty name"
                );
                ensure!(
                    !rooms.iter().any(|other| other.name == name),
                    "{floor_name:?} has two rooms called {name:?}"
                );
                let sensors = match (room.sensor, room.sensors) {
                    (Some(sensor), None) => vec![sensor],
                    (None, Some(sensors)) => {
                        ensure!(
                            !sensors.is_empty(),
                            "the room {label:?} lists no sensors; give it at least one"
                        );
                        sensors
                    }
                    (None, None) => bail!(
                        "the room {label:?} has no sensor; give it one with sensor = ..., or \
                         several with sensors = [...]"
                    ),
                    (Some(_), Some(_)) => bail!(
                        "the room {label:?} has both sensor and sensors; list all its \
                         thermometers under sensors"
                    ),
                };
                let mut own: Vec<String> = Vec::with_capacity(sensors.len());
                for sensor in sensors {
                    let sensor = sensor.trim().to_string();
                    ensure!(!sensor.is_empty(), "the room {label:?} has an empty sensor");
                    ensure!(
                        !own.contains(&sensor),
                        "{sensor} is listed twice for {label:?}"
                    );
                    if let Some(owner) = owners.get(&sensor) {
                        bail!(
                            "{sensor} is the thermometer of both {owner:?} and {label:?}; list \
                             an open-plan space once, as one room"
                        );
                    }
                    owners.insert(sensor.clone(), label.clone());
                    own.push(sensor);
                }
                if let Some(area) = room.area {
                    ensure!(
                        area.is_finite() && area > 0.0,
                        "the room {label:?} has an area of {area}; give its floor area in square \
                         metres, above zero"
                    );
                }
                rooms.push(Room {
                    name,
                    sensors: own,
                    area: room.area,
                    heating: room.heating.unwrap_or_default(),
                });
            }
            floors.push(Floor {
                name: floor_name,
                rooms,
            });
        }
        let house = file.house.unwrap_or_default();
        for (key, area) in [
            ("heated_area", house.heated_area),
            ("total_area", house.total_area),
        ] {
            if let Some(area) = area {
                ensure!(
                    area.is_finite() && area > 0.0,
                    "the house has a {key} of {area}; give it in square metres, above zero"
                );
            }
        }
        let house = House {
            floors,
            heated_area: house.heated_area,
            total_area: house.total_area,
        };
        if let (Some(total), Some(heated)) = (house.total_area, house.heated_area()) {
            ensure!(
                total >= heated,
                "the house's total_area of {total} m² is less than the {heated} m² it heats{}; \
                 total_area is all the floor, heated or not",
                if house.heated_area.is_none() {
                    ", the rooms' areas added up"
                } else {
                    ""
                }
            );
        }
        Ok(house)
    }

    /// Every room with its floor, in the file's order.
    pub fn rooms(&self) -> impl Iterator<Item = (&Floor, &Room)> {
        self.floors
            .iter()
            .flat_map(|floor| floor.rooms.iter().map(move |room| (floor, room)))
    }

    pub fn room_count(&self) -> usize {
        self.floors.iter().map(|floor| floor.rooms.len()).sum()
    }

    /// The floor area of the rooms that give one, in m².
    pub fn area(&self) -> f64 {
        self.rooms().filter_map(|(_, room)| room.area).sum()
    }

    /// The floor area the heating heats, in m²: the house's own heated_area, or else the
    /// rooms' areas added up, if any give one.
    pub fn heated_area(&self) -> Option<f64> {
        self.heated_area.or_else(|| {
            let rooms = self.area();
            (rooms > 0.0).then_some(rooms)
        })
    }

    /// Every thermometer of every room, with its room, in the file's order.
    pub fn sensors(&self) -> impl Iterator<Item = (&Floor, &Room, &str)> {
        self.rooms().flat_map(|(floor, room)| {
            room.sensors
                .iter()
                .map(move |sensor| (floor, room, sensor.as_str()))
        })
    }

    /// The house as a rooms file, written the way the README writes one: a room per line,
    /// `sensor` for one thermometer and `sensors` for several, and only what differs from
    /// the defaults. [`House::parse`] reads it back as the same house.
    pub fn to_toml(&self) -> String {
        let mut text = String::new();
        if self.heated_area.is_some() || self.total_area.is_some() {
            text.push_str("[house]\n");
            for (key, area) in [
                ("heated_area", self.heated_area),
                ("total_area", self.total_area),
            ] {
                if let Some(area) = area {
                    text.push_str(&format!("{key} = {}\n", toml_number(area)));
                }
            }
            text.push('\n');
        }
        for (index, floor) in self.floors.iter().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            text.push_str(&format!(
                "[[floor]]\nname = {}\nrooms = [\n",
                toml_string(&floor.name)
            ));
            for room in &floor.rooms {
                let mut fields = vec![format!("name = {}", toml_string(&room.name))];
                match room.sensors.as_slice() {
                    [sensor] => fields.push(format!("sensor = {}", toml_string(sensor))),
                    sensors => fields.push(format!(
                        "sensors = [{}]",
                        sensors
                            .iter()
                            .map(|sensor| toml_string(sensor))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                }
                if let Some(area) = room.area {
                    fields.push(format!("area = {}", toml_number(area)));
                }
                if room.heating != Heating::default() {
                    fields.push(format!("heating = {}", toml_string(room.heating.name())));
                }
                text.push_str(&format!("  {{ {} }},\n", fields.join(", ")));
            }
            text.push_str("]\n");
        }
        text
    }
}

/// A TOML basic string: quoted, with quotes, backslashes and control characters escaped.
fn toml_string(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            '\r' => quoted.push_str("\\r"),
            character if character.is_control() => {
                quoted.push_str(&format!("\\u{:04X}", u32::from(character)))
            }
            character => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

/// A floor area as TOML writes it: `32` for a whole number, `32.5` otherwise.
fn toml_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        // Display never writes an exponent; a whole number this large still needs a point
        // to stay a float rather than overflow an integer.
        let text = format!("{value}");
        if text.contains('.') {
            text
        } else {
            format!("{text}.0")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"
        [[floor]]
        name = "Ground floor"
        rooms = [
          { name = "Living room", sensor = "sensor.living_room_temperature" },
          { name = "Kitchen", sensor = "sensor.kitchen_temperature" },
        ]

        [[floor]]
        name = "First floor"
        rooms = [
          { name = "Bedroom", sensor = "sensor.bedroom_temperature" },
        ]
    "#;

    fn error(text: &str) -> String {
        format!("{:#}", House::parse(text).unwrap_err())
    }

    #[test]
    fn reads_floors_and_rooms_in_the_files_order() {
        let house = House::parse(EXAMPLE).unwrap();
        assert_eq!(house.floors.len(), 2);
        assert_eq!(house.floors[0].name, "Ground floor");
        assert_eq!(house.room_count(), 3);
        let rooms: Vec<(&str, &str, &str)> = house
            .sensors()
            .map(|(floor, room, sensor)| (floor.name.as_str(), room.name.as_str(), sensor))
            .collect();
        assert_eq!(
            rooms,
            [
                (
                    "Ground floor",
                    "Living room",
                    "sensor.living_room_temperature"
                ),
                ("Ground floor", "Kitchen", "sensor.kitchen_temperature"),
                ("First floor", "Bedroom", "sensor.bedroom_temperature"),
            ]
        );
    }

    #[test]
    fn a_room_may_give_its_floor_area() {
        let house = House::parse(
            r#"
            [[floor]]
            name = "Ground floor"
            rooms = [
              { name = "Living room", sensor = "sensor.a", area = 32.5 },
              { name = "Hall", sensor = "sensor.b" },
            ]
            "#,
        )
        .unwrap();
        let areas: Vec<Option<f64>> = house.rooms().map(|(_, room)| room.area).collect();
        assert_eq!(areas, [Some(32.5), None]);
        assert_eq!(house.area(), 32.5);
        for area in ["0", "-4", "nan"] {
            let error = House::parse(&format!(
                "[[floor]]\nname = \"Ground floor\"\nrooms = [{{ name = \"Hall\", sensor = \
                 \"sensor.b\", area = {area} }}]"
            ))
            .unwrap_err();
            assert!(
                format!("{error:#}").contains("give its floor area in square metres"),
                "{error:#}"
            );
        }
    }

    #[test]
    fn the_house_may_give_its_heated_and_its_total_floor_area() {
        let rooms = r#"
            [[floor]]
            name = "Ground floor"
            rooms = [{ name = "Living room", sensor = "sensor.a", area = 30 }]
        "#;
        let house = House::parse(rooms).unwrap();
        assert_eq!((house.heated_area(), house.total_area), (Some(30.0), None));
        let house = House::parse(&format!("[house]\ntotal_area = 120\n{rooms}")).unwrap();
        assert_eq!(
            (house.heated_area(), house.total_area),
            (Some(30.0), Some(120.0))
        );
        let house = House::parse(&format!(
            "[house]\nheated_area = 95\ntotal_area = 120\n{rooms}"
        ))
        .unwrap();
        assert_eq!(
            house.heated_area(),
            Some(95.0),
            "the house's own over the rooms'"
        );
        for (house, message) in [
            (
                "total_area = 20",
                "less than the 30 m² it heats, the rooms' areas added up",
            ),
            ("heated_area = 0", "give it in square metres, above zero"),
            ("floor_area = 90", "unknown field"),
        ] {
            let error = House::parse(&format!("[house]\n{house}\n{rooms}")).unwrap_err();
            assert!(format!("{error:#}").contains(message), "{error:#}");
        }
    }

    #[test]
    fn the_same_room_name_may_appear_on_two_floors() {
        let house = House::parse(
            r#"
            [[floor]]
            name = "Ground floor"
            rooms = [{ name = "Bathroom", sensor = "sensor.a" }]
            [[floor]]
            name = "First floor"
            rooms = [{ name = "Bathroom", sensor = "sensor.b" }]
            "#,
        )
        .unwrap();
        assert_eq!(house.room_count(), 2);
    }

    #[test]
    fn mistakes_are_named() {
        assert!(error("").contains("names no floors"));
        assert!(error("[[floor]]\nname = \"Attic\"").contains("\"Attic\" has no rooms"));
        assert!(
            error("[[floor]]\nname = \"A\"\nrooms = [{ name = \"X\" }]").contains("sensor"),
            "a room without a sensor: {}",
            error("[[floor]]\nname = \"A\"\nrooms = [{ name = \"X\" }]")
        );
        assert!(
            error(
                "[[floor]]\nname = \"A\"\nrooms = [{ name = \"X\", sensor = \"s.x\", size = 3 }]"
            )
            .contains("size"),
            "unknown keys are refused rather than ignored"
        );
        assert!(
            error(
                "[[floor]]\nname = \"A\"\nrooms = [{ name = \"X\", sensor = \"s.x\" }, \
                 { name = \"X\", sensor = \"s.y\" }]"
            )
            .contains("two rooms called \"X\"")
        );
        assert!(
            error(
                "[[floor]]\nname = \"A\"\nrooms = [{ name = \"X\", sensor = \"s.x\" }]\n\
                 [[floor]]\nname = \"A\"\nrooms = [{ name = \"Y\", sensor = \"s.y\" }]"
            )
            .contains("\"A\" appears twice")
        );
        let shared = error(
            "[[floor]]\nname = \"A\"\nrooms = [{ name = \"X\", sensor = \"s.x\" }, \
             { name = \"Y\", sensor = \"s.x\" }]",
        );
        assert!(
            shared.contains("s.x is the thermometer of both \"A / X\" and \"A / Y\""),
            "{shared}"
        );
        assert!(error("[[floor]]\nname = \"  \"\nrooms = []").contains("empty name"));
    }

    #[test]
    fn a_room_heated_from_the_floor_says_so() {
        let house = House::parse(
            "[[floor]]\nname = \"A\"\nrooms = [{ name = \"X\", sensor = \"s.x\" }, \
             { name = \"Y\", sensor = \"s.y\", heating = \"underfloor\" }, \
             { name = \"Z\", sensor = \"s.z\", heating = \"radiator\" }]",
        )
        .unwrap();
        let heating: Vec<Heating> = house.rooms().map(|(_, room)| room.heating).collect();
        assert_eq!(
            heating,
            [Heating::Radiator, Heating::Underfloor, Heating::Radiator]
        );
        assert_eq!(Heating::Underfloor.name(), "underfloor");
        let message = error(
            "[[floor]]\nname = \"A\"\nrooms = [{ name = \"X\", sensor = \"s.x\", heating = \"stove\" }]",
        );
        assert!(
            message.contains("radiator") && message.contains("underfloor"),
            "{message}"
        );
    }

    #[test]
    fn a_room_may_have_several_thermometers() {
        let house = House::parse(
            r#"
            [[floor]]
            name = "Ground floor"
            rooms = [
              { name = "Living room", sensors = [" sensor.sofa ", "sensor.desk"] },
              { name = "Kitchen", sensor = "sensor.kitchen" },
            ]
            "#,
        )
        .unwrap();
        assert_eq!(house.room_count(), 2);
        assert_eq!(
            house.floors[0].rooms[0].sensors,
            ["sensor.sofa", "sensor.desk"]
        );
        assert_eq!(house.floors[0].rooms[1].sensors, ["sensor.kitchen"]);
        let all: Vec<(&str, &str)> = house
            .sensors()
            .map(|(_, room, sensor)| (room.name.as_str(), sensor))
            .collect();
        assert_eq!(
            all,
            [
                ("Living room", "sensor.sofa"),
                ("Living room", "sensor.desk"),
                ("Kitchen", "sensor.kitchen")
            ]
        );
    }

    #[test]
    fn several_thermometers_are_checked_like_one() {
        let room = |entry: &str| {
            format!(
                "{:#}",
                House::parse(&format!(
                    "[[floor]]\nname = \"A\"\nrooms = [{{ name = \"X\"{entry} }}, \
                     {{ name = \"Y\", sensor = \"s.y\" }}]"
                ))
                .unwrap_err()
            )
        };
        assert!(room(", sensors = []").contains("lists no sensors"));
        assert!(
            room(", sensor = \"s.x\", sensors = [\"s.z\"]").contains("both sensor and sensors")
        );
        assert!(room("").contains("has no sensor"));
        assert!(
            room(", sensors = [\"s.x\", \" s.x\"]").contains("s.x is listed twice for \"A / X\"")
        );
        assert!(room(", sensors = [\"s.x\", \"\"]").contains("empty sensor"));
        assert!(
            room(", sensors = [\"s.x\", \"s.y\"]")
                .contains("s.y is the thermometer of both \"A / X\" and \"A / Y\""),
            "{}",
            room(", sensors = [\"s.x\", \"s.y\"]")
        );
    }

    #[test]
    fn a_house_written_out_reads_back_the_same() {
        let houses = [
            EXAMPLE.to_string(),
            r#"
            [house]
            heated_area = 95.25
            total_area = 120

            [[floor]]
            name = "Erdgeschoss \"EG\" \\ Küche"
            rooms = [
              { name = "Wohn\tzimmer", sensors = ["sensor.a", "sensor.b"], area = 32.5 },
              { name = "Bad", sensor = "sensor.c", heating = "underfloor" },
              { name = "Flur", sensor = "sensor.d", area = 1e16 },
            ]
            "#
            .to_string(),
        ];
        for text in houses {
            let house = House::parse(&text).unwrap();
            let written = house.to_toml();
            assert_eq!(House::parse(&written).unwrap(), house, "{written}");
        }
    }

    #[test]
    fn a_written_house_looks_like_the_readme() {
        let house = House::parse(
            r#"
            [house]
            total_area = 120
            [[floor]]
            name = "Ground floor"
            rooms = [
              { name = "Living room", sensors = ["sensor.a", "sensor.b"], area = 32.0 },
              { name = "Kitchen", sensor = "sensor.c", area = 14.5, heating = "underfloor" },
            ]
            [[floor]]
            name = "First floor"
            rooms = [{ name = "Bedroom", sensor = "sensor.d", heating = "radiator" }]
            "#,
        )
        .unwrap();
        assert_eq!(
            house.to_toml(),
            "[house]\ntotal_area = 120\n\n\
             [[floor]]\nname = \"Ground floor\"\nrooms = [\n  \
             { name = \"Living room\", sensors = [\"sensor.a\", \"sensor.b\"], area = 32 },\n  \
             { name = \"Kitchen\", sensor = \"sensor.c\", area = 14.5, heating = \"underfloor\" },\n\
             ]\n\n\
             [[floor]]\nname = \"First floor\"\nrooms = [\n  \
             { name = \"Bedroom\", sensor = \"sensor.d\" },\n\
             ]\n"
        );
    }

    #[test]
    fn a_missing_file_says_which() {
        let error = House::read(Path::new("/nonexistent/rooms.toml")).unwrap_err();
        assert!(format!("{error:#}").contains("/nonexistent/rooms.toml"));
    }
}
