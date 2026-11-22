//! A rooms file written from the floors and areas Home Assistant already has.
//!
//! Home Assistant knows which floor every area is on and which area every thermometer is
//! in; the recorder knows which of them it keeps hourly statistics for, and what they
//! read. Together they give the rooms file nearly whole:
//!
//! * **Every area with a thermometer is a room**, on its floor, in Home Assistant's
//!   order. Areas on no floor - all of them, before Home Assistant had floors - are
//!   gathered on one floor at the end.
//! * **A room's thermometers** are the area's temperature sensor, where one is chosen for
//!   it in Home Assistant; otherwise every thermometer in the area, counted by their mean.
//! * **What is not a room's air is left out**, and the file says so where it was found:
//!   the outside thermometer, an entity disabled or hidden in Home Assistant, a diagnostic
//!   one - most often a device's own temperature - and one whose hours average colder or
//!   warmer than any room is kept, or are below freezing too often for a heated room: a
//!   fridge, a boiler, a balcony.
//! * **The floor areas are left to fill in**, because Home Assistant has none.
//!
//! The file is checked as the rooms file is checked before anything is written, so it
//! always reads back.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use anyhow::{Context, Result};
use chrono::NaiveDate;
use chrono_tz::Tz;
use rusqlite::Connection;

use ha_recorder::Quantity;
use ha_recorder::source::{catalog, schema};
use ha_recorder::timeutil::{day_to_date, local_day};

use crate::registry::{Area, Entity, Registry};
use crate::report::format_celsius;
use crate::rooms::House;

/// A thermometer whose hours average below this, in °C, is not a room's air: a fridge's.
pub const COLDEST_ROOM: f64 = 8.0;
/// ... nor one whose hours average above this: a boiler's, a hot water tank's.
pub const WARMEST_ROOM: f64 = 35.0;
/// A thermometer below freezing for more than this share of its hours is outdoors, or in
/// a space nobody heats.
pub const MOST_FREEZING: f64 = 0.02;

/// What the recorder holds of one thermometer.
#[derive(Debug, Clone, PartialEq)]
pub struct Thermometer {
    pub id: String,
    /// The local dates of its first and last hour.
    pub first: Option<NaiveDate>,
    pub last: Option<NaiveDate>,
    /// The mean of its hourly means, in °C.
    pub mean: Option<f64>,
    /// The share of its hours whose mean was below 0 °C.
    pub freezing: f64,
}

/// Every thermometer the recorder keeps hourly statistics for, with what its hours read.
pub fn thermometers(conn: &Connection, tz: Tz) -> Result<Vec<Thermometer>> {
    let date = |ts: Option<i64>| ts.and_then(|ts| day_to_date(local_day(ts, tz)));
    catalog::list_statistics(conn, None)?
        .into_iter()
        // An entity's id: imported statistics are spelled domain:name, and are no entity.
        .filter(|candidate| {
            candidate.is_readable_as(Quantity::Temperature)
                && candidate.statistic_id.contains('.')
                && !candidate.statistic_id.contains(':')
        })
        .map(|candidate| {
            let conversion = candidate
                .unit
                .as_deref()
                .and_then(|unit| Quantity::Temperature.conversion(unit))
                .unwrap_or(ha_recorder::Conversion::IDENTITY);
            let (mean, freezing) = match schema::find_statistic(conn, &candidate.statistic_id)? {
                Some(meta) => {
                    // 0 °C in the unit it is recorded in.
                    let zero = -conversion.offset / conversion.scale;
                    let (mean, below, hours): (Option<f64>, i64, i64) = conn
                        .query_row(
                            "SELECT AVG(mean), COALESCE(SUM(mean < ?2), 0), COUNT(mean) \
                             FROM statistics WHERE metadata_id = ?1",
                            rusqlite::params![meta.metadata_id, zero],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                        )
                        .with_context(|| {
                            format!("reading what {} recorded", candidate.statistic_id)
                        })?;
                    (
                        mean.map(|mean| conversion.apply(mean)),
                        if hours > 0 {
                            below as f64 / hours as f64
                        } else {
                            0.0
                        },
                    )
                }
                None => (None, 0.0),
            };
            Ok(Thermometer {
                first: date(candidate.first_ts),
                last: date(candidate.last_ts),
                id: candidate.statistic_id,
                mean,
                freezing,
            })
        })
        .collect()
}

/// The house as Home Assistant has it, before it is written out.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    /// Every floor with an area on it, in Home Assistant's order, and the areas on no
    /// floor last.
    pub floors: Vec<FloorPlan>,
    /// Thermometers the recorder keeps that are in no area, and so in no room.
    pub unplaced: Vec<Pick>,
    /// Whether the outside thermometer was named, and so is not among the unplaced.
    pub outside_known: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FloorPlan {
    pub name: String,
    /// Whether it is a floor in Home Assistant, rather than the areas on none gathered.
    pub is_floor: bool,
    pub areas: Vec<AreaPlan>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AreaPlan {
    pub name: String,
    /// Its thermometers, which make it a room; none, and it is no room.
    pub sensors: Vec<Pick>,
    /// The thermometers found in it that do not count, and why.
    pub left_out: Vec<(Pick, Reason)>,
}

/// One thermometer, as the file names it.
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    pub entity_id: String,
    /// The name Home Assistant shows for it.
    pub name: Option<String>,
    /// What the recorder holds of it, if anything.
    pub recorded: Option<Thermometer>,
}

/// Why a thermometer in an area is not one of its room's.
#[derive(Debug, Clone, PartialEq)]
pub enum Reason {
    Outside,
    /// An entity of this category: `diagnostic` or `config`.
    Category(String),
    Disabled,
    Hidden,
    /// The area has another chosen as its temperature sensor.
    NotChosen(String),
    NoStatistics,
    /// Its hours average this, in °C, below [`COLDEST_ROOM`].
    Cold(f64),
    /// ... or above [`WARMEST_ROOM`].
    Warm(f64),
    /// This share of its hours were below freezing, more than [`MOST_FREEZING`].
    Freezing(f64),
}

impl Reason {
    pub fn sentence(&self) -> String {
        match self {
            Reason::Outside => "the outside thermometer".to_string(),
            Reason::Category(category) if category == "diagnostic" => {
                "a diagnostic entity, most likely its device's own temperature".to_string()
            }
            Reason::Category(category) if category == "config" => {
                "a configuration entity".to_string()
            }
            Reason::Category(category) => format!("an entity of the category {category}"),
            Reason::Disabled => "disabled in Home Assistant".to_string(),
            Reason::Hidden => "hidden in Home Assistant".to_string(),
            Reason::NotChosen(chosen) => {
                format!("the area's temperature sensor in Home Assistant is {chosen}")
            }
            Reason::NoStatistics => "no hourly statistics in the database, which keeps them \
                                     for a sensor with state_class: measurement"
                .to_string(),
            Reason::Cold(mean) => {
                format!(
                    "{} on average, colder than a room is kept",
                    format_celsius(*mean)
                )
            }
            Reason::Warm(mean) => {
                format!(
                    "{} on average, warmer than a room is kept",
                    format_celsius(*mean)
                )
            }
            Reason::Freezing(share) => format!(
                "below freezing for {:.0}% of its hours, outdoors or not heated",
                share * 100.0
            ),
        }
    }
}

/// Why what a thermometer recorded is no room's air, if it is not.
fn implausible(thermometer: &Thermometer) -> Option<Reason> {
    match thermometer.mean {
        Some(mean) if mean < COLDEST_ROOM => Some(Reason::Cold(mean)),
        Some(mean) if mean > WARMEST_ROOM => Some(Reason::Warm(mean)),
        _ if thermometer.freezing > MOST_FREEZING => Some(Reason::Freezing(thermometer.freezing)),
        _ => None,
    }
}

/// The house from Home Assistant's floors and areas, with the thermometers the recorder
/// keeps in its rooms. `outside` is the outside thermometer, which is in no room.
pub fn suggest(
    registry: &Registry,
    thermometers: &[Thermometer],
    outside: Option<&str>,
) -> Suggestion {
    let recorded: HashMap<&str, &Thermometer> = thermometers
        .iter()
        .map(|thermometer| (thermometer.id.as_str(), thermometer))
        .collect();
    let entities: HashMap<&str, &Entity> = registry
        .entities
        .iter()
        .map(|entity| (entity.entity_id.as_str(), entity))
        .collect();
    let pick = |id: &str| Pick {
        entity_id: id.to_string(),
        name: entities
            .get(id)
            .and_then(|entity| registry.display_name(entity)),
        recorded: recorded.get(id).map(|thermometer| (*thermometer).clone()),
    };

    // An area's chosen temperature sensor is its room's, wherever it is itself - if the
    // recorder keeps it and it is not the outside one.
    let chosen: HashMap<&str, &str> = registry
        .areas
        .iter()
        .filter_map(|area| {
            let id = area.temperature_entity_id.as_deref()?;
            let usable = recorded.contains_key(id)
                && Some(id) != outside
                && !entities.get(id).is_some_and(|entity| entity.disabled);
            usable.then_some((area.id.as_str(), id))
        })
        .collect();
    let claimed: HashSet<&str> = chosen.values().copied().collect();

    // Every sensor in an area that the recorder keeps as a thermometer, or that Home
    // Assistant calls one, in Home Assistant's order.
    let mut in_area: HashMap<&str, Vec<&Entity>> = HashMap::new();
    for entity in &registry.entities {
        let id = entity.entity_id.as_str();
        let thermometer =
            recorded.contains_key(id) || entity.device_class.as_deref() == Some("temperature");
        if !id.starts_with("sensor.") || !thermometer || claimed.contains(id) {
            continue;
        }
        if let Some(area) = registry.area_of(entity) {
            in_area.entry(area).or_default().push(entity);
        }
    }

    let plan = |area: &Area| -> AreaPlan {
        let chosen = chosen.get(area.id.as_str()).copied();
        let mut sensors: Vec<Pick> = chosen.into_iter().map(pick).collect();
        let mut left_out = Vec::new();
        for entity in in_area.get(area.id.as_str()).into_iter().flatten() {
            let id = entity.entity_id.as_str();
            let reason = if Some(id) == outside {
                Reason::Outside
            } else if let Some(thermometer) = recorded.get(id) {
                if entity.disabled {
                    Reason::Disabled
                } else if let Some(category) = &entity.category {
                    Reason::Category(category.clone())
                } else if entity.hidden {
                    Reason::Hidden
                } else if let Some(reason) = implausible(thermometer) {
                    reason
                } else if let Some(chosen) = chosen {
                    Reason::NotChosen(chosen.to_string())
                } else {
                    sensors.push(pick(id));
                    continue;
                }
            } else if entity.disabled || entity.hidden || entity.category.is_some() {
                // Not kept, and not meant to be read: nothing to say about it.
                continue;
            } else {
                Reason::NoStatistics
            };
            left_out.push((pick(id), reason));
        }
        AreaPlan {
            name: area.name.trim().to_string(),
            sensors,
            left_out,
        }
    };

    let floor_ids: HashSet<&str> = registry.floors.iter().map(|f| f.id.as_str()).collect();
    let mut floors: Vec<FloorPlan> = registry
        .floors
        .iter()
        .map(|floor| FloorPlan {
            name: floor.name.trim().to_string(),
            is_floor: true,
            areas: registry
                .areas
                .iter()
                .filter(|area| area.floor_id.as_deref() == Some(floor.id.as_str()))
                .map(plan)
                .collect(),
        })
        .filter(|floor| !floor.areas.is_empty())
        .collect();
    let loose: Vec<AreaPlan> = registry
        .areas
        .iter()
        .filter(|area| {
            area.floor_id
                .as_deref()
                .is_none_or(|floor| !floor_ids.contains(floor))
        })
        .map(plan)
        .collect();
    if !loose.is_empty() {
        let mut name = if registry.floors.is_empty() {
            "House".to_string()
        } else {
            "Other areas".to_string()
        };
        while floors.iter().any(|floor| floor.name == name) {
            name.push_str(" (on no floor)");
        }
        floors.push(FloorPlan {
            name,
            is_floor: false,
            areas: loose,
        });
    }

    let placed: HashSet<&str> = floors
        .iter()
        .flat_map(|floor| &floor.areas)
        .flat_map(|area| {
            area.sensors
                .iter()
                .chain(area.left_out.iter().map(|(pick, _)| pick))
        })
        .map(|pick| pick.entity_id.as_str())
        .collect();
    let unplaced = thermometers
        .iter()
        .filter(|thermometer| {
            let id = thermometer.id.as_str();
            !placed.contains(id)
                && Some(id) != outside
                && !entities
                    .get(id)
                    .is_some_and(|entity| entity.disabled || entity.category.is_some())
        })
        .map(|thermometer| pick(&thermometer.id))
        .collect();
    Suggestion {
        floors,
        unplaced,
        outside_known: outside.is_some(),
    }
}

impl Suggestion {
    /// The areas that are rooms, with their floors.
    fn rooms(&self) -> impl Iterator<Item = (&FloorPlan, &AreaPlan)> {
        self.floors.iter().flat_map(|floor| {
            floor
                .areas
                .iter()
                .filter(|area| !area.sensors.is_empty())
                .map(move |area| (floor, area))
        })
    }

    pub fn room_count(&self) -> usize {
        self.rooms().count()
    }

    /// One line on what the file holds, for the terminal.
    pub fn summary(&self) -> String {
        let rooms = self.room_count();
        let floors = self
            .floors
            .iter()
            .filter(|floor| floor.areas.iter().any(|area| !area.sensors.is_empty()))
            .count();
        let sensors: usize = self.rooms().map(|(_, area)| area.sensors.len()).sum();
        let left_out: usize = self
            .floors
            .iter()
            .flat_map(|floor| &floor.areas)
            .map(|area| area.left_out.len())
            .sum();
        let mut line = format!(
            "{} on {}, with {}",
            plural(rooms, "room"),
            plural(floors, "floor"),
            plural(sensors, "thermometer")
        );
        let mut aside = Vec::new();
        if left_out > 0 {
            aside.push(format!("{} left out", plural(left_out, "thermometer")));
        }
        if !self.unplaced.is_empty() {
            aside.push(if left_out > 0 {
                format!("{} in no area", self.unplaced.len())
            } else {
                format!("{} in no area", plural(self.unplaced.len(), "thermometer"))
            });
        }
        if !aside.is_empty() {
            write!(
                line,
                "; {}, the file says which and why",
                aside.join(" and ")
            )
            .unwrap();
        }
        line
    }

    /// The rooms file, with what was left out and why as comments where it was found.
    pub fn render(&self, written: NaiveDate) -> String {
        let mut out = String::new();
        writeln!(
            out,
            "# The house, for heating-energy: written on {written} from Home Assistant's floors\n\
             # and areas. Every area with a thermometer the recorder keeps hourly statistics for\n\
             # is a room on its floor, in Home Assistant's order; what was left out, and why, is\n\
             # noted where it was found. Look it over:\n\
             #\n\
             # * A room with several thermometers is counted by their mean. Take out any that\n\
             #   does not measure the room's air - or choose the area's temperature sensor in\n\
             #   Home Assistant, and write the file again.\n\
             # * Home Assistant knows no floor areas. Give each room its own in m², as\n\
             #   area = 18.5, for the heat loss, a degree warmer and the annual benchmark; and\n\
             #   the house its total_area for the benchmark over all the floor.\n\
             #\n\
             # The tool's README says more about every key, under \"The rooms file\".\n\
             \n\
             # [house]\n\
             # total_area =    # m², all the floor, heated or not\n\
             # heated_area =   # m², if heated rooms are missing below: the rooms' areas otherwise"
        )
        .unwrap();

        for floor in &self.floors {
            let place = if floor.is_floor {
                format!("on {}", comment(&floor.name))
            } else {
                "on no floor".to_string()
            };
            let (rooms, others): (Vec<&AreaPlan>, Vec<&AreaPlan>) = floor
                .areas
                .iter()
                .partition(|area| !area.sensors.is_empty());
            // "Also on Ground floor" after its rooms, "On Attic" where it has none.
            let others_place = if rooms.is_empty() {
                let mut chars = place.chars();
                chars.next();
                format!("O{}", chars.as_str())
            } else {
                format!("Also {place}")
            };
            blank_line(&mut out);
            if !rooms.is_empty() {
                writeln!(out, "[[floor]]\nname = {}\n", quote(&floor.name)).unwrap();
                for room in &rooms {
                    writeln!(out, "[[floor.rooms]]\nname = {}", quote(&room.name)).unwrap();
                    match &room.sensors[..] {
                        [one] => writeln!(
                            out,
                            "sensor = {}  # {}",
                            quote(&one.entity_id),
                            describe(one)
                        )
                        .unwrap(),
                        several => {
                            let width = several
                                .iter()
                                .map(|pick| quote(&pick.entity_id).chars().count() + 1)
                                .max()
                                .unwrap_or(0);
                            out.push_str("sensors = [\n");
                            for pick in several {
                                writeln!(
                                    out,
                                    "  {:width$}  # {}",
                                    format!("{},", quote(&pick.entity_id)),
                                    describe(pick)
                                )
                                .unwrap();
                            }
                            out.push_str("]\n");
                        }
                    }
                    out.push_str("# area =\n");
                    for (pick, reason) in &room.left_out {
                        writeln!(out, "# left out: {}", left_out(pick, reason)).unwrap();
                    }
                    out.push('\n');
                }
            }
            let bare: Vec<String> = others
                .iter()
                .filter(|area| area.left_out.is_empty())
                .map(|area| comment(&area.name))
                .collect();
            if !bare.is_empty() {
                writeln!(
                    out,
                    "# {others_place}, with no thermometer to read: {}",
                    bare.join(", ")
                )
                .unwrap();
            }
            for area in others.iter().filter(|area| !area.left_out.is_empty()) {
                for (pick, reason) in &area.left_out {
                    writeln!(
                        out,
                        "# {}, {place}: left out {}",
                        comment(&area.name),
                        left_out(pick, reason)
                    )
                    .unwrap();
                }
            }
        }
        if !self.unplaced.is_empty() {
            blank_line(&mut out);
            writeln!(
                out,
                "# In no area in Home Assistant, and so in no room{}:",
                if self.outside_known {
                    ""
                } else {
                    " - the outside thermometer may be one of them"
                }
            )
            .unwrap();
            let width = self
                .unplaced
                .iter()
                .map(|pick| pick.entity_id.chars().count())
                .max()
                .unwrap_or(0);
            for pick in &self.unplaced {
                writeln!(
                    out,
                    "#   {:width$}  {}",
                    comment(&pick.entity_id),
                    describe(pick)
                )
                .unwrap();
            }
        }
        // One blank line at most at the end.
        while out.ends_with("\n\n") {
            out.pop();
        }
        out
    }

    /// The rooms file, checked as `--rooms` would check it.
    pub fn house(&self, written: NaiveDate) -> Result<(String, House)> {
        let text = self.render(written);
        let house = House::parse(&text).context("the rooms file written does not read back")?;
        Ok((text, house))
    }
}

/// End what is written so far with one blank line.
fn blank_line(out: &mut String) {
    while !out.ends_with("\n\n") {
        out.push('\n');
    }
}

/// A thermometer's name, the dates it covers and what it reads on average.
fn describe(pick: &Pick) -> String {
    let mut parts = Vec::new();
    if let Some(recorded) = &pick.recorded {
        if let (Some(first), Some(last)) = (recorded.first, recorded.last) {
            parts.push(format!("{first} to {last}"));
        }
        if let Some(mean) = recorded.mean {
            parts.push(format!("{} on average", format_celsius(mean)));
        }
    }
    let facts = parts.join(", ");
    comment(&match (&pick.name, facts.is_empty()) {
        (Some(name), false) => format!("{name}: {facts}"),
        (Some(name), true) => name.clone(),
        (None, _) => facts,
    })
}

fn left_out(pick: &Pick, reason: &Reason) -> String {
    comment(&match &pick.name {
        Some(name) => format!("{} ({name}) - {}", pick.entity_id, reason.sentence()),
        None => format!("{} - {}", pick.entity_id, reason.sentence()),
    })
}

/// Text that has to stay on its comment's line.
fn comment(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// A TOML basic string.
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => write!(out, "\\u{:04X}", c as u32).unwrap(),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use chrono_tz::Tz::UTC;
    use ha_testdb::{self as testdb, OUTSIDE_ENTITY, Outages, ROOMS};

    fn demo_registry() -> Registry {
        let files: HashMap<&str, String> = testdb::demo_registry().into_iter().collect();
        Registry::parse(
            Some(&files["core.floor_registry"]),
            &files["core.area_registry"],
            &files["core.device_registry"],
            &files["core.entity_registry"],
        )
        .unwrap()
    }

    fn written() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 22).unwrap()
    }

    /// A thermometer the recorder keeps, reading `mean` on average.
    fn kept(id: &str, mean: f64, freezing: f64) -> Thermometer {
        Thermometer {
            id: id.to_string(),
            first: NaiveDate::from_ymd_opt(2024, 1, 1),
            last: NaiveDate::from_ymd_opt(2024, 12, 31),
            mean: Some(mean),
            freezing,
        }
    }

    #[test]
    fn the_demo_house_comes_out_as_its_example_file_has_it() {
        let conn =
            testdb::synthetic_temperature_database("2024-01-01 00:00:00", 365, 7, &Outages::none());
        let thermometers = thermometers(&conn, UTC).unwrap();
        assert_eq!(thermometers.len(), ROOMS.len() + 1);
        let outside = thermometers
            .iter()
            .find(|thermometer| thermometer.id == OUTSIDE_ENTITY)
            .unwrap();
        assert!(
            outside.freezing > MOST_FREEZING,
            "the synthetic winter freezes: {}",
            outside.freezing
        );

        let example = House::parse(include_str!("../rooms.example.toml")).unwrap();
        let layout = |house: &House| -> Vec<(String, String, Vec<String>)> {
            house
                .rooms()
                .map(|(floor, room)| (floor.name.clone(), room.name.clone(), room.sensors.clone()))
                .collect()
        };
        for outside in [Some(OUTSIDE_ENTITY), None] {
            let suggestion = suggest(&demo_registry(), &thermometers, outside);
            let (text, house) = suggestion.house(written()).unwrap();
            assert_eq!(layout(&house), layout(&example), "{text}");
            assert_eq!(
                house.heated_area(),
                None,
                "Home Assistant knows no floor areas"
            );
            assert!(
                text.contains("# Also on Ground floor, with no thermometer to read: Hallway"),
                "{text}"
            );
            let garden = if outside.is_some() {
                "# Garden, on no floor: left out sensor.outdoor_temperature (Garden thermometer \
                 Temperature) - the outside thermometer"
            } else {
                "# Garden, on no floor: left out sensor.outdoor_temperature (Garden thermometer \
                 Temperature) - below freezing for"
            };
            assert!(text.contains(garden), "{text}");
            assert!(
                !text.contains("[[floor]]\nname = \"Other areas\""),
                "the garden is no room: {text}"
            );
        }
    }

    /// A kitchen with a thermometer, a fridge's and a plug's own, an office whose thermostat
    /// is chosen over a thermometer by the window, a hall with one the recorder does not
    /// keep, and a balcony in no area.
    fn kitchen() -> (Registry, Vec<Thermometer>) {
        let registry = Registry::parse(
            Some(r#"{"data": {"floors": [{"floor_id": "eg", "name": "Erdgeschoss"}]}}"#),
            r#"{"data": {"areas": [
                {"id": "kuche", "name": "Küche \"neu\"", "floor_id": "eg"},
                {"id": "buro", "name": "Büro", "floor_id": "eg", "temperature_entity_id": "sensor.thermostat"},
                {"id": "flur", "name": "Flur", "floor_id": "eg"},
                {"id": "keller", "name": "Keller", "floor_id": "uk"}
            ]}}"#,
            r#"{"data": {"devices": [
                {"id": "plug", "area_id": "kuche", "name": "Steckdose"},
                {"id": "trv", "area_id": "flur", "name": "Thermostat Büro"}
            ]}}"#,
            r#"{"data": {"entities": [
                {"entity_id": "sensor.kuche", "area_id": "kuche", "original_name": "Küche"},
                {"entity_id": "sensor.kuhlschrank", "area_id": "kuche"},
                {"entity_id": "sensor.plug_temperature", "device_id": "plug", "entity_category": "diagnostic",
                 "has_entity_name": true, "original_name": "Gerätetemperatur"},
                {"entity_id": "sensor.versteckt", "area_id": "kuche", "hidden_by": "user"},
                {"entity_id": "sensor.alt", "area_id": "kuche", "disabled_by": "user"},
                {"entity_id": "sensor.fenster", "area_id": "buro"},
                {"entity_id": "sensor.thermostat", "device_id": "trv"},
                {"entity_id": "sensor.flur", "area_id": "flur", "original_device_class": "temperature"},
                {"entity_id": "sensor.flur_feuchte", "area_id": "flur", "original_device_class": "humidity"},
                {"entity_id": "sensor.heizung_vorlauf", "area_id": "keller"},
                {"entity_id": "sensor.balkon"}
            ]}}"#,
        )
        .unwrap();
        let thermometers = vec![
            kept("sensor.kuche", 20.5, 0.0),
            kept("sensor.kuhlschrank", 5.1, 0.0),
            kept("sensor.plug_temperature", 24.0, 0.0),
            kept("sensor.versteckt", 20.0, 0.0),
            kept("sensor.alt", 20.0, 0.0),
            kept("sensor.fenster", 19.0, 0.0),
            kept("sensor.thermostat", 21.0, 0.0),
            kept("sensor.heizung_vorlauf", 48.0, 0.0),
            kept("sensor.balkon", 10.9, 0.08),
            kept("sensor.yaml_only", 21.0, 0.0),
        ];
        (registry, thermometers)
    }

    #[test]
    fn what_is_not_a_rooms_air_is_left_out_and_said_why() {
        let (registry, thermometers) = kitchen();
        let suggestion = suggest(&registry, &thermometers, None);
        let floors: Vec<&str> = suggestion.floors.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            floors,
            ["Erdgeschoss", "Other areas"],
            "an area on a floor Home Assistant no longer has is on none"
        );

        let areas = &suggestion.floors[0].areas;
        let ids = |picks: &[Pick]| -> Vec<String> {
            picks.iter().map(|pick| pick.entity_id.clone()).collect()
        };
        assert_eq!(ids(&areas[0].sensors), ["sensor.kuche"]);
        let reasons: Vec<(&str, &Reason)> = areas[0]
            .left_out
            .iter()
            .map(|(pick, reason)| (pick.entity_id.as_str(), reason))
            .collect();
        assert_eq!(
            reasons,
            [
                ("sensor.kuhlschrank", &Reason::Cold(5.1)),
                (
                    "sensor.plug_temperature",
                    &Reason::Category("diagnostic".to_string())
                ),
                ("sensor.versteckt", &Reason::Hidden),
                ("sensor.alt", &Reason::Disabled),
            ]
        );
        assert_eq!(
            ids(&areas[1].sensors),
            ["sensor.thermostat"],
            "the area's own choice, though its device hangs in the hall"
        );
        assert_eq!(
            areas[1].left_out,
            [(
                Pick {
                    entity_id: "sensor.fenster".to_string(),
                    name: None,
                    recorded: Some(kept("sensor.fenster", 19.0, 0.0)),
                },
                Reason::NotChosen("sensor.thermostat".to_string())
            )]
        );
        assert!(areas[2].sensors.is_empty());
        assert_eq!(
            areas[2].left_out[0].1,
            Reason::NoStatistics,
            "a thermometer the recorder does not keep; the humidity sensor beside it is none"
        );
        assert_eq!(areas[2].left_out.len(), 1);
        assert_eq!(
            suggestion.floors[1].areas[0].left_out[0].1,
            Reason::Warm(48.0)
        );
        assert_eq!(
            ids(&suggestion.unplaced),
            ["sensor.balkon", "sensor.yaml_only"],
            "in no area, with or without an entry in the registry"
        );
        assert_eq!(
            suggestion.summary(),
            "2 rooms on 1 floor, with 2 thermometers; 7 thermometers left out and 2 in no area, \
             the file says which and why"
        );
    }

    #[test]
    fn the_file_reads_back_and_says_it_all_where_it_was_found() {
        let (registry, thermometers) = kitchen();
        let (text, house) = suggest(&registry, &thermometers, Some("sensor.balkon"))
            .house(written())
            .unwrap();
        assert_eq!(house.floors.len(), 1, "{text}");
        assert_eq!(house.floors[0].rooms[0].name, "Küche \"neu\"");
        for line in [
            "# The house, for heating-energy: written on 2026-11-22",
            "[[floor]]\nname = \"Erdgeschoss\"\n",
            "[[floor.rooms]]\nname = \"Küche \\\"neu\\\"\"\nsensor = \"sensor.kuche\"  # Küche: \
             2024-01-01 to 2024-12-31, 20.5 °C on average\n# area =\n# left out: \
             sensor.kuhlschrank - 5.1 °C on average, colder than a room is kept\n",
            "# left out: sensor.plug_temperature (Steckdose Gerätetemperatur) - a diagnostic \
             entity, most likely its device's own temperature\n",
            "# left out: sensor.fenster - the area's temperature sensor in Home Assistant is \
             sensor.thermostat\n",
            "# Flur, on Erdgeschoss: left out sensor.flur - no hourly statistics in the database",
            "# Keller, on no floor: left out sensor.heizung_vorlauf - 48 °C on average, warmer \
             than a room is kept",
            "# In no area in Home Assistant, and so in no room:\n#   sensor.yaml_only  \
             2024-01-01 to 2024-12-31, 21 °C on average",
        ] {
            assert!(text.contains(line), "{line}\nnot in\n{text}");
        }
        assert!(
            !text.contains("sensor.balkon"),
            "the outside is in no room: {text}"
        );
        assert!(
            !text.contains("[[floor]]\nname = \"Other areas\""),
            "{text}"
        );
    }

    #[test]
    fn several_thermometers_are_listed_and_aligned() {
        let (registry, mut thermometers) = kitchen();
        thermometers.retain(|thermometer| thermometer.id != "sensor.thermostat");
        let (text, house) = suggest(&registry, &thermometers, None)
            .house(written())
            .unwrap();
        assert_eq!(
            house.floors[0].rooms[1].sensors,
            ["sensor.fenster"],
            "a chosen sensor the recorder does not keep chooses nothing"
        );
        let mut registry = registry;
        registry.areas[1].temperature_entity_id = None;
        thermometers.push(kept("sensor.thermostat", 21.0, 0.0));
        let (text_two, house) = suggest(&registry, &thermometers, None)
            .house(written())
            .unwrap();
        assert_ne!(text, text_two);
        assert_eq!(house.floors[0].rooms.len(), 3, "{text_two}");
        let flur = &house.floors[0].rooms[2];
        assert_eq!(
            (flur.name.as_str(), &flur.sensors[..]),
            ("Flur", &["sensor.thermostat".to_string()][..]),
            "{text_two}"
        );
    }

    #[test]
    fn areas_without_floors_make_one_house() {
        let registry = Registry::parse(
            None,
            r#"{"data": {"areas": [{"id": "a", "name": "Wohnzimmer"}, {"id": "b", "name": "Bad"}]}}"#,
            r#"{"data": {"devices": []}}"#,
            r#"{"data": {"entities": [
                {"entity_id": "sensor.b", "area_id": "b"},
                {"entity_id": "sensor.a", "area_id": "a"}
            ]}}"#,
        )
        .unwrap();
        let thermometers = [kept("sensor.a", 21.0, 0.0), kept("sensor.b", 23.0, 0.0)];
        let (text, house) = suggest(&registry, &thermometers, None)
            .house(written())
            .unwrap();
        assert_eq!(house.floors.len(), 1);
        assert_eq!(house.floors[0].name, "House", "{text}");
        let rooms: Vec<&str> = house.floors[0]
            .rooms
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(rooms, ["Wohnzimmer", "Bad"], "in the areas' order");
    }

    #[test]
    fn no_room_to_read_is_said() {
        let registry = Registry::parse(
            None,
            r#"{"data": {"areas": [{"id": "a", "name": "Garten"}]}}"#,
            r#"{"data": {"devices": []}}"#,
            r#"{"data": {"entities": [{"entity_id": "sensor.out", "area_id": "a"}]}}"#,
        )
        .unwrap();
        let suggestion = suggest(&registry, &[kept("sensor.out", 10.0, 0.1)], None);
        assert_eq!(suggestion.room_count(), 0);
        let error = suggestion.house(written()).unwrap_err();
        assert!(
            format!("{error:#}").contains("names no floors"),
            "{error:#}"
        );
        assert!(
            suggestion
                .render(written())
                .contains("# Garten, on no floor: left out sensor.out - below freezing for 10%")
        );
    }

    #[test]
    fn names_are_quoted_for_toml() {
        assert_eq!(quote("Küche"), "\"Küche\"");
        assert_eq!(quote(r#"a "b" \c"#), r#""a \"b\" \\c""#);
        assert_eq!(quote("x\ny\u{1}"), "\"x\\ny\\u0001\"");
        assert_eq!(comment("two\nlines"), "two lines");
    }
}
