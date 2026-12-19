//! From Home Assistant's floors and areas to the house the heating tools read.
//!
//! * **A floor is a floor**, and **an area on it is a room**, in the order Home Assistant
//!   lists them. An area on no floor is left out: floors are for the storeys of a house,
//!   and what is on none is usually outside - the garden, the drive. A Home Assistant with
//!   no floors at all puts every area on one, called Home.
//! * **A room's thermometer** is the area's temperature sensor, if one was chosen for it in
//!   Home Assistant; otherwise every thermometer in the area, the room then being their
//!   mean. A thermometer is an enabled `sensor` of device class temperature, in the area
//!   itself or on a device in it; one about its device rather than the room - a smart plug's
//!   chip, marked diagnostic - is passed over. One chosen as another area's temperature
//!   belongs to that area alone.
//! * **A room's floor area** is the value of a Number helper in it, given in m² or ft².
//! * **A room heated from the floor** carries a label, `Underfloor heating` unless told
//!   otherwise.
//!
//! An area without a thermometer is left out and said so, as is every area and sensor the
//! command line skips. Anything that would make the file wrong rather than shorter stops
//! the run instead, naming what to change in Home Assistant.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail, ensure};

use ha_rooms::rooms::{Floor, Heating, House, Room};

use crate::recorded::Recorded;
use crate::registry::{Area, Entity, Registries};

/// The label that marks an area heated from the floor, unless the command line names one.
pub const DEFAULT_UNDERFLOOR_LABEL: &str = "Underfloor heating";

/// The one floor every area goes on when Home Assistant has none.
pub const HOME_FLOOR: &str = "Home";

/// Square feet in a square metre's terms.
const SQUARE_FOOT: f64 = 0.092_903_04;

/// What the command line adds to, or takes from, what Home Assistant says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Choices {
    /// Areas to leave out, by name or id.
    pub skip_areas: Vec<String>,
    /// Thermometers to leave out, by entity id.
    pub skip_sensors: Vec<String>,
    /// The label of an area heated from the floor, by name or id; the default if none.
    pub underfloor_label: Option<String>,
    pub heated_area: Option<f64>,
    pub total_area: Option<f64>,
}

/// The house, and how each of its rooms came about.
#[derive(Debug, Clone, PartialEq)]
pub struct Rooms {
    pub house: House,
    /// Every area and thermometer left out, and why.
    pub left_out: Vec<LeftOut>,
    /// Thermometers in a room that were not counted in it, and why.
    pub passed_over: Vec<LeftOut>,
}

/// Something left out of the file: an area, or `area / sensor`, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct LeftOut {
    pub what: String,
    pub why: String,
}

impl LeftOut {
    fn new(what: impl Into<String>, why: impl Into<String>) -> Self {
        LeftOut {
            what: what.into(),
            why: why.into(),
        }
    }
}

/// Names compared as Home Assistant compares them: case and surrounding space aside.
fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// The house Home Assistant's registries describe, with the command line's changes.
///
/// Given the recorder's statistics, every thermometer the heating tools could not read
/// is left out too.
pub fn rooms(
    registries: &Registries,
    choices: &Choices,
    recorded: Option<&Recorded>,
) -> Result<Rooms> {
    let skipped_areas = skipped_areas(registries, &choices.skip_areas)?;
    let skipped_sensors = skipped_sensors(registries, &choices.skip_sensors)?;
    let underfloor = underfloor_labels(registries, choices.underfloor_label.as_deref())?;
    let mut left_out = Vec::new();
    let mut passed_over = Vec::new();

    // Every floor with its areas, and the areas on none.
    let mut placed: Vec<(String, Vec<&Area>)> = Vec::new();
    if registries.floors.is_empty() {
        placed.push((HOME_FLOOR.to_string(), registries.areas.iter().collect()));
    } else {
        for floor in &registries.floors {
            let areas = registries
                .areas
                .iter()
                .filter(|area| area.floor_id.as_deref() == Some(floor.floor_id.as_str()))
                .collect();
            placed.push((floor.name.trim().to_string(), areas));
        }
    }
    let on_no_floor: Vec<&Area> = if registries.floors.is_empty() {
        Vec::new()
    } else {
        registries
            .areas
            .iter()
            .filter(|area| {
                !area.floor_id.as_deref().is_some_and(|floor| {
                    registries
                        .floors
                        .iter()
                        .any(|known| known.floor_id == floor)
                })
            })
            .collect()
    };
    let rooms_to_be: Vec<&Area> = placed
        .iter()
        .flat_map(|(_, areas)| areas.iter().copied())
        .filter(|area| !skipped_areas.contains(area.id.as_str()))
        .collect();

    // A thermometer chosen as an area's temperature belongs to that area.
    let mut claimed: HashMap<&str, &Area> = HashMap::new();
    for area in &rooms_to_be {
        if let Some(sensor) = area.temperature_entity_id.as_deref()
            && !skipped_sensors.contains(sensor)
            && let Some(other) = claimed.insert(sensor, area)
        {
            bail!(
                "{sensor} is the temperature sensor of both {:?} and {:?} in Home Assistant; a \
                 thermometer belongs to one room, so choose another for one of them, or leave \
                 one out with --skip-area",
                other.name.trim(),
                area.name.trim()
            );
        }
    }

    // Every thermometer, by the area it is in.
    let mut thermometers: HashMap<&str, Vec<&Entity>> = HashMap::new();
    for entity in &registries.entities {
        if entity.domain() != "sensor" || entity.effective_device_class() != Some("temperature") {
            continue;
        }
        let Some(area) = registries.area_of(entity) else {
            continue;
        };
        thermometers.entry(area).or_default().push(entity);
    }

    let mut floors = Vec::new();
    for (floor_name, areas) in &placed {
        let mut rooms = Vec::new();
        for area in areas {
            let name = area.name.trim();
            if skipped_areas.contains(area.id.as_str()) {
                left_out.push(LeftOut::new(name, "--skip-area"));
                continue;
            }
            let label = |sensor: &str| format!("{name} / {sensor}");

            let candidates: Vec<&str> = match area.temperature_entity_id.as_deref() {
                Some(sensor) if !skipped_sensors.contains(sensor) => {
                    for other in thermometers.get(area.id.as_str()).into_iter().flatten() {
                        if other.entity_id != sensor {
                            passed_over.push(LeftOut::new(
                                label(&other.entity_id),
                                format!("the area's temperature sensor is {sensor}"),
                            ));
                        }
                    }
                    vec![sensor]
                }
                _ => {
                    let mut candidates = Vec::new();
                    for entity in thermometers.get(area.id.as_str()).into_iter().flatten() {
                        let sensor = entity.entity_id.as_str();
                        if skipped_sensors.contains(sensor) {
                            left_out.push(LeftOut::new(label(sensor), "--skip-sensor"));
                        } else if entity.disabled_by.is_some() {
                            passed_over.push(LeftOut::new(label(sensor), "disabled"));
                        } else if let Some(category) = &entity.entity_category {
                            passed_over.push(LeftOut::new(
                                label(sensor),
                                format!(
                                    "a {category} entity, about its device rather than \
                                         the room"
                                ),
                            ));
                        } else if let Some(owner) =
                            claimed.get(sensor).filter(|owner| owner.id != area.id)
                        {
                            passed_over.push(LeftOut::new(
                                label(sensor),
                                format!("the temperature sensor of {}", owner.name.trim()),
                            ));
                        } else {
                            candidates.push(sensor);
                        }
                    }
                    candidates
                }
            };

            let had_any = !candidates.is_empty();
            let mut sensors = Vec::with_capacity(candidates.len());
            for sensor in candidates {
                match recorded.and_then(|recorded| recorded.problem(sensor)) {
                    Some(problem) => left_out.push(LeftOut::new(label(sensor), problem)),
                    None => sensors.push(sensor.to_string()),
                }
            }
            if sensors.is_empty() {
                left_out.push(LeftOut::new(
                    name,
                    if had_any {
                        "none of its thermometers is in the database"
                    } else {
                        "no thermometer"
                    },
                ));
                continue;
            }

            let heating = if area
                .labels
                .iter()
                .any(|label| underfloor.contains(label.as_str()))
            {
                Heating::Underfloor
            } else {
                Heating::Radiator
            };
            rooms.push(Room {
                name: name.to_string(),
                sensors,
                area: floor_area(registries, area)?,
                heating,
            });
        }
        if !rooms.is_empty() {
            floors.push(Floor {
                name: floor_name.clone(),
                rooms,
            });
        }
    }

    for area in on_no_floor {
        left_out.push(LeftOut::new(
            area.name.trim(),
            if skipped_areas.contains(area.id.as_str()) {
                "--skip-area"
            } else {
                "on no floor"
            },
        ));
    }

    if floors.is_empty() {
        let mut message =
            "none of Home Assistant's areas has a thermometer to make a room of".to_string();
        for item in &left_out {
            message.push_str(&format!("\n  {}: {}", item.what, item.why));
        }
        bail!(message);
    }

    let house = House {
        floors,
        heated_area: choices.heated_area,
        total_area: choices.total_area,
    };
    // What the heating tools will read is what they would make of the file: check it
    // as they would.
    let house = House::parse(&house.to_toml())
        .context("Home Assistant's rooms do not make a rooms file")?;
    Ok(Rooms {
        house,
        left_out,
        passed_over,
    })
}

fn skipped_areas<'a>(registries: &'a Registries, names: &[String]) -> Result<HashSet<&'a str>> {
    let mut skipped = HashSet::new();
    for wanted in names {
        let found: Vec<&str> = registries
            .areas
            .iter()
            .filter(|area| same_name(&area.name, wanted) || area.id == wanted.trim())
            .map(|area| area.id.as_str())
            .collect();
        ensure!(
            !found.is_empty(),
            "--skip-area {wanted:?} names no area; Home Assistant's areas are {}",
            registries
                .areas
                .iter()
                .map(|area| area.name.trim())
                .collect::<Vec<_>>()
                .join(", ")
        );
        skipped.extend(found);
    }
    Ok(skipped)
}

fn skipped_sensors<'a>(registries: &Registries, sensors: &'a [String]) -> Result<HashSet<&'a str>> {
    let mut skipped = HashSet::new();
    for sensor in sensors {
        let sensor = sensor.trim();
        let known = registries.entity(sensor).is_some()
            || registries
                .areas
                .iter()
                .any(|area| area.temperature_entity_id.as_deref() == Some(sensor));
        ensure!(
            known,
            "--skip-sensor {sensor} is no entity Home Assistant knows; give its entity id, such \
             as sensor.kitchen_temperature"
        );
        skipped.insert(sensor);
    }
    Ok(skipped)
}

/// The ids of the label marking an area heated from the floor.
fn underfloor_labels<'a>(
    registries: &'a Registries,
    wanted: Option<&'a str>,
) -> Result<HashSet<&'a str>> {
    let name = wanted.unwrap_or(DEFAULT_UNDERFLOOR_LABEL);
    let mut ids: HashSet<&str> = registries
        .labels
        .iter()
        .filter(|label| same_name(&label.name, name) || label.label_id == name.trim())
        .map(|label| label.label_id.as_str())
        .collect();
    // Without a label registry an area's label can only be matched by its id.
    ids.insert(name.trim());
    if wanted.is_some() {
        let used = registries
            .areas
            .iter()
            .any(|area| area.labels.iter().any(|label| ids.contains(label.as_str())));
        let known = registries
            .labels
            .iter()
            .any(|label| ids.contains(label.label_id.as_str()));
        ensure!(
            used || known,
            "--underfloor-label {name:?} names no label{}",
            if registries.labels.is_empty() {
                String::new()
            } else {
                format!(
                    "; Home Assistant's labels are {}",
                    registries
                        .labels
                        .iter()
                        .map(|label| label.name.trim())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        );
    }
    Ok(ids)
}

/// Whether a unit is one a floor area can be given in.
fn is_area_unit(unit: &str) -> bool {
    matches!(unit.trim(), "m²" | "m2" | "ft²" | "ft2")
}

/// The area's floor area in m², from the Number helper in it, if it has one.
fn floor_area(registries: &Registries, area: &Area) -> Result<Option<f64>> {
    let name = area.name.trim();
    let helpers: Vec<&Entity> = registries
        .entities
        .iter()
        .filter(|entity| {
            entity.domain() == "input_number"
                && entity.disabled_by.is_none()
                && registries.area_of(entity) == Some(area.id.as_str())
                && (entity.effective_device_class() == Some("area")
                    || entity
                        .unit_of_measurement
                        .as_deref()
                        .is_some_and(is_area_unit))
        })
        .collect();
    let helper = match helpers.as_slice() {
        [] => return Ok(None),
        [helper] => *helper,
        several => bail!(
            "{name:?} has {} floor areas in Home Assistant, {}; keep one Number helper in m² in \
             each area",
            several.len(),
            several
                .iter()
                .map(|helper| helper.entity_id.as_str())
                .collect::<Vec<_>>()
                .join(" and ")
        ),
    };
    let id = &helper.entity_id;
    let Some(restored) = &registries.restored else {
        bail!(
            "{id} gives the floor area of {name:?}, and Home Assistant keeps its value in \
             core.restore_state; copy /config/.storage/core.restore_state into {}",
            registries.dir.display()
        );
    };
    let Some(state) = restored.get(id) else {
        bail!(
            "{} holds no value for {id}, the floor area of {name:?}; Home Assistant saves it \
             every 15 minutes and when it stops, so copy the file again in a while",
            registries.path(crate::registry::RESTORE_STATE).display()
        );
    };
    let value: f64 = match state.state.trim().parse::<f64>() {
        Ok(value) if value.is_finite() => value,
        _ => bail!(
            "{id}, the floor area of {name:?}, is {:?} rather than a number",
            state.state
        ),
    };
    let unit = state
        .unit
        .as_deref()
        .or(helper.unit_of_measurement.as_deref())
        .map(str::trim);
    let square_metres = match unit {
        Some("m²" | "m2") => value,
        Some("ft²" | "ft2") => value * SQUARE_FOOT,
        Some(other) => {
            bail!("{id}, the floor area of {name:?}, is in {other}; give it in m² or ft²")
        }
        None => bail!("{id}, the floor area of {name:?}, has no unit; give it m²"),
    };
    ensure!(
        square_metres > 0.0,
        "{id}, the floor area of {name:?}, is {value}; give it in square metres, above zero"
    );
    // A hundredth of a square metre is closer than any room is measured.
    Ok(Some((square_metres * 100.0).round() / 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{Device, Floor as HaFloor, Label, Restored};
    use ha_recorder::source::catalog::{Candidate, StatisticKind};

    fn area(id: &str, name: &str, floor: Option<&str>) -> Area {
        Area {
            id: id.into(),
            name: name.into(),
            floor_id: floor.map(Into::into),
            labels: Vec::new(),
            temperature_entity_id: None,
        }
    }

    fn thermometer(entity_id: &str, area: &str) -> Entity {
        Entity {
            entity_id: entity_id.into(),
            area_id: Some(area.into()),
            original_device_class: Some("temperature".into()),
            unit_of_measurement: Some("°C".into()),
            ..Entity::default()
        }
    }

    fn helper(entity_id: &str, area: &str, unit: &str) -> Entity {
        Entity {
            entity_id: entity_id.into(),
            area_id: Some(area.into()),
            unit_of_measurement: Some(unit.into()),
            ..Entity::default()
        }
    }

    /// Two floors, a hall on none, and one thermometer in each room.
    fn registries() -> Registries {
        Registries {
            floors: vec![
                HaFloor {
                    floor_id: "eg".into(),
                    name: "Ground floor".into(),
                },
                HaFloor {
                    floor_id: "og".into(),
                    name: "First floor".into(),
                },
            ],
            areas: vec![
                area("bath", "Bathroom", Some("og")),
                area("garden", "Garden", None),
                area("kitchen", "Kitchen", Some("eg")),
                area("living", "Living room", Some("eg")),
            ],
            entities: vec![
                thermometer("sensor.living", "living"),
                thermometer("sensor.kitchen", "kitchen"),
                thermometer("sensor.bath", "bath"),
                thermometer("sensor.outside", "garden"),
            ],
            restored: Some(HashMap::new()),
            ..Registries::default()
        }
    }

    fn read(registries: &Registries) -> Rooms {
        rooms(registries, &Choices::default(), None).unwrap()
    }

    fn error(registries: &Registries, choices: &Choices) -> String {
        format!("{:#}", rooms(registries, choices, None).unwrap_err())
    }

    fn layout(house: &House) -> Vec<(String, String, Vec<String>)> {
        house
            .rooms()
            .map(|(floor, room)| (floor.name.clone(), room.name.clone(), room.sensors.clone()))
            .collect()
    }

    fn row(floor: &str, room: &str, sensors: &[&str]) -> (String, String, Vec<String>) {
        (
            floor.into(),
            room.into(),
            sensors.iter().map(|sensor| sensor.to_string()).collect(),
        )
    }

    #[test]
    fn floors_and_areas_become_floors_and_rooms_in_home_assistants_order() {
        let rooms = read(&registries());
        assert_eq!(
            layout(&rooms.house),
            [
                row("Ground floor", "Kitchen", &["sensor.kitchen"]),
                row("Ground floor", "Living room", &["sensor.living"]),
                row("First floor", "Bathroom", &["sensor.bath"]),
            ]
        );
        assert_eq!(rooms.left_out, [LeftOut::new("Garden", "on no floor")]);
    }

    #[test]
    fn without_floors_every_area_is_on_one() {
        let mut registries = registries();
        registries.floors.clear();
        let rooms = read(&registries);
        assert_eq!(rooms.house.floors.len(), 1);
        assert_eq!(rooms.house.floors[0].name, HOME_FLOOR);
        assert_eq!(
            rooms.house.room_count(),
            4,
            "the garden too, as nothing says"
        );
        let skip = Choices {
            skip_areas: vec!["garden".into()],
            ..Choices::default()
        };
        let rooms = rooms_with(&registries, &skip);
        assert_eq!(rooms.house.room_count(), 3);
        assert_eq!(rooms.left_out, [LeftOut::new("Garden", "--skip-area")]);
    }

    fn rooms_with(registries: &Registries, choices: &Choices) -> Rooms {
        rooms(registries, choices, None).unwrap()
    }

    #[test]
    fn an_entity_is_in_its_devices_area() {
        let mut registries = registries();
        registries.devices.insert(
            "trv".into(),
            Device {
                id: "trv".into(),
                area_id: Some("living".into()),
                parent_device_id: None,
            },
        );
        registries.entities.push(Entity {
            area_id: None,
            device_id: Some("trv".into()),
            ..thermometer("sensor.trv", "unused")
        });
        let rooms = read(&registries);
        assert_eq!(
            rooms.house.floors[0].rooms[1].sensors,
            ["sensor.living", "sensor.trv"],
            "both, the room their mean"
        );
    }

    #[test]
    fn only_a_rooms_own_thermometers_count() {
        let mut registries = registries();
        let mut chip = thermometer("sensor.plug_device_temperature", "living");
        chip.entity_category = Some("diagnostic".into());
        let mut disabled = thermometer("sensor.old", "living");
        disabled.disabled_by = Some("user".into());
        let mut climate = thermometer("climate.living", "living");
        climate.original_device_class = None;
        let mut humidity = thermometer("sensor.living_humidity", "living");
        humidity.original_device_class = Some("humidity".into());
        let mut relabelled = thermometer("sensor.probe", "living");
        relabelled.original_device_class = Some("voltage".into());
        relabelled.device_class = Some("temperature".into());
        registries
            .entities
            .extend([chip, disabled, climate, humidity, relabelled]);
        let rooms = read(&registries);
        assert_eq!(
            rooms.house.floors[0].rooms[1].sensors,
            ["sensor.living", "sensor.probe"]
        );
        let passed: Vec<&str> = rooms
            .passed_over
            .iter()
            .map(|item| item.what.as_str())
            .collect();
        assert_eq!(
            passed,
            [
                "Living room / sensor.plug_device_temperature",
                "Living room / sensor.old"
            ]
        );
        assert!(rooms.passed_over[0].why.contains("diagnostic"));
    }

    #[test]
    fn the_areas_chosen_temperature_sensor_is_the_room() {
        let mut registries = registries();
        registries
            .entities
            .push(thermometer("sensor.flow_temperature", "kitchen"));
        // A kitchen with two thermometers, one of them chosen as its temperature.
        registries.areas[2].temperature_entity_id = Some("sensor.kitchen".into());
        let rooms = read(&registries);
        assert_eq!(rooms.house.floors[0].rooms[0].sensors, ["sensor.kitchen"]);
        assert_eq!(
            rooms.passed_over,
            [LeftOut::new(
                "Kitchen / sensor.flow_temperature",
                "the area's temperature sensor is sensor.kitchen"
            )]
        );
    }

    #[test]
    fn a_thermometer_chosen_for_another_area_counts_there_alone() {
        let mut registries = registries();
        registries.areas[2].temperature_entity_id = Some("sensor.living".into());
        registries
            .entities
            .push(thermometer("sensor.sofa", "living"));
        let rooms = read(&registries);
        assert_eq!(
            layout(&rooms.house)[..2],
            [
                row("Ground floor", "Kitchen", &["sensor.living"]),
                row("Ground floor", "Living room", &["sensor.sofa"]),
            ]
        );
        assert!(rooms.passed_over.contains(&LeftOut::new(
            "Living room / sensor.living",
            "the temperature sensor of Kitchen"
        )));

        // Chosen by two rooms, it cannot be in both.
        registries.areas[3].temperature_entity_id = Some("sensor.living".into());
        let message = error(&registries, &Choices::default());
        assert!(
            message.contains(
                "sensor.living is the temperature sensor of both \"Kitchen\" and \"Living room\""
            ),
            "{message}"
        );
    }

    #[test]
    fn an_area_without_a_thermometer_is_left_out() {
        let mut registries = registries();
        registries.areas.push(area("garage", "Garage", Some("eg")));
        let rooms = read(&registries);
        assert_eq!(rooms.house.room_count(), 3);
        assert!(
            rooms
                .left_out
                .contains(&LeftOut::new("Garage", "no thermometer"))
        );
    }

    #[test]
    fn skipped_areas_and_sensors_are_left_out_and_typos_are_not_guessed() {
        let registries = registries();
        let rooms = rooms_with(
            &registries,
            &Choices {
                skip_areas: vec![" living ROOM ".into()],
                skip_sensors: vec!["sensor.bath".into()],
                ..Choices::default()
            },
        );
        assert_eq!(
            layout(&rooms.house),
            [row("Ground floor", "Kitchen", &["sensor.kitchen"])]
        );
        assert_eq!(
            rooms.left_out,
            [
                LeftOut::new("Living room", "--skip-area"),
                LeftOut::new("Bathroom / sensor.bath", "--skip-sensor"),
                LeftOut::new("Bathroom", "no thermometer"),
                LeftOut::new("Garden", "on no floor"),
            ]
        );

        let message = error(
            &registries,
            &Choices {
                skip_areas: vec!["Lounge".into()],
                ..Choices::default()
            },
        );
        assert!(
            message.contains(
                "--skip-area \"Lounge\" names no area; Home Assistant's areas are Bathroom, \
                 Garden, Kitchen, Living room"
            ),
            "{message}"
        );
        let message = error(
            &registries,
            &Choices {
                skip_sensors: vec!["sensor.nope".into()],
                ..Choices::default()
            },
        );
        assert!(
            message.contains("--skip-sensor sensor.nope is no entity"),
            "{message}"
        );
    }

    #[test]
    fn a_label_marks_a_room_heated_from_the_floor() {
        let mut registries = registries();
        registries.labels = vec![
            Label {
                label_id: "underfloor_heating".into(),
                name: "Underfloor heating".into(),
            },
            Label {
                label_id: "fbh".into(),
                name: "Fußbodenheizung".into(),
            },
        ];
        registries.areas[0].labels = vec!["underfloor_heating".into()];
        registries.areas[2].labels = vec!["fbh".into()];
        let heating = |rooms: &Rooms| -> Vec<Heating> {
            rooms.house.rooms().map(|(_, room)| room.heating).collect()
        };
        assert_eq!(
            heating(&read(&registries)),
            [Heating::Radiator, Heating::Radiator, Heating::Underfloor]
        );
        let german = Choices {
            underfloor_label: Some("FUSSBODENHEIZUNG".into()),
            ..Choices::default()
        };
        // Unicode case folding is not German orthography: ß is not SS.
        assert!(error(&registries, &german).contains("names no label"));
        let german = Choices {
            underfloor_label: Some("fußbodenheizung".into()),
            ..Choices::default()
        };
        assert_eq!(
            heating(&rooms_with(&registries, &german)),
            [Heating::Underfloor, Heating::Radiator, Heating::Radiator]
        );
        let message = error(
            &registries,
            &Choices {
                underfloor_label: Some("Floor".into()),
                ..Choices::default()
            },
        );
        assert!(
            message.contains(
                "--underfloor-label \"Floor\" names no label; Home Assistant's labels are \
                 Underfloor heating, Fußbodenheizung"
            ),
            "{message}"
        );

        // Without a label registry, a label is known by its id.
        registries.labels.clear();
        assert_eq!(
            heating(&read(&registries)),
            [Heating::Radiator, Heating::Radiator, Heating::Radiator],
            "the default name is not an id"
        );
        let by_id = Choices {
            underfloor_label: Some("underfloor_heating".into()),
            ..Choices::default()
        };
        assert_eq!(
            heating(&rooms_with(&registries, &by_id)),
            [Heating::Radiator, Heating::Radiator, Heating::Underfloor]
        );
    }

    fn restored(registries: &mut Registries, entity_id: &str, state: &str, unit: Option<&str>) {
        registries.restored.as_mut().unwrap().insert(
            entity_id.into(),
            Restored {
                state: state.into(),
                unit: unit.map(Into::into),
            },
        );
    }

    #[test]
    fn a_number_helper_gives_a_rooms_floor_area() {
        let mut registries = registries();
        registries
            .entities
            .push(helper("input_number.living_area", "living", "m²"));
        registries
            .entities
            .push(helper("input_number.kitchen_area", "kitchen", "ft²"));
        let mut by_class = helper("input_number.bath_area", "bath", "m²");
        by_class.unit_of_measurement = None;
        by_class.device_class = Some("area".into());
        registries.entities.push(by_class);
        // Neither a helper elsewhere nor a vacuum's cleaned area is the room's.
        registries
            .entities
            .push(helper("sensor.vacuum_cleaning_area", "living", "m²"));
        registries
            .entities
            .push(helper("input_number.lawn", "garden", "m²"));
        restored(
            &mut registries,
            "input_number.living_area",
            "32.5",
            Some("m²"),
        );
        restored(
            &mut registries,
            "input_number.kitchen_area",
            "150",
            Some("ft²"),
        );
        restored(&mut registries, "input_number.bath_area", "8.0", Some("m²"));
        let rooms = read(&registries);
        let areas: Vec<Option<f64>> = rooms.house.rooms().map(|(_, room)| room.area).collect();
        assert_eq!(areas, [Some(13.94), Some(32.5), Some(8.0)]);
    }

    #[test]
    fn a_floor_area_that_cannot_be_read_stops_the_run() {
        let base = {
            let mut registries = registries();
            registries
                .entities
                .push(helper("input_number.living_area", "living", "m²"));
            registries
        };
        let case = |change: &dyn Fn(&mut Registries)| {
            let mut registries = base.clone();
            change(&mut registries);
            error(&registries, &Choices::default())
        };
        assert!(case(&|_| {}).contains("holds no value for input_number.living_area"));
        assert!(
            case(&|registries| registries.restored = None)
                .contains("copy /config/.storage/core.restore_state")
        );
        for (state, unit, message) in [
            ("unknown", Some("m²"), "is \"unknown\" rather than a number"),
            ("0", Some("m²"), "above zero"),
            ("32", Some("cm²"), "is in cm²; give it in m² or ft²"),
        ] {
            let message_got =
                case(&|registries| restored(registries, "input_number.living_area", state, unit));
            assert!(message_got.contains(message), "{message_got}");
        }
        let two = case(&|registries| {
            restored(registries, "input_number.living_area", "30", Some("m²"));
            registries
                .entities
                .push(helper("input_number.living_area_2", "living", "m²"));
        });
        assert!(
            two.contains(
                "\"Living room\" has 2 floor areas in Home Assistant, input_number.living_area \
                 and input_number.living_area_2"
            ),
            "{two}"
        );
    }

    #[test]
    fn the_house_takes_its_areas_from_the_command_line() {
        let registries = registries();
        let rooms = rooms_with(
            &registries,
            &Choices {
                heated_area: Some(140.0),
                total_area: Some(190.0),
                ..Choices::default()
            },
        );
        assert_eq!(
            (rooms.house.heated_area, rooms.house.total_area),
            (Some(140.0), Some(190.0))
        );
        let message = error(
            &registries,
            &Choices {
                heated_area: Some(140.0),
                total_area: Some(90.0),
                ..Choices::default()
            },
        );
        assert!(message.contains("total_area of 90"), "{message}");
    }

    #[test]
    fn given_the_database_only_thermometers_it_recorded_are_kept() {
        let mut registries = registries();
        registries
            .entities
            .push(thermometer("sensor.sofa", "living"));
        let mean = |id: &str| Candidate {
            statistic_id: id.into(),
            unit: Some("°C".into()),
            kind: StatisticKind::Mean,
            rows: 100,
            first_ts: None,
            last_ts: None,
        };
        let recorded = Recorded::from_candidates(vec![mean("sensor.kitchen"), mean("sensor.sofa")]);
        let rooms = rooms(&registries, &Choices::default(), Some(&recorded)).unwrap();
        assert_eq!(
            layout(&rooms.house),
            [
                row("Ground floor", "Kitchen", &["sensor.kitchen"]),
                row("Ground floor", "Living room", &["sensor.sofa"]),
            ]
        );
        let left: Vec<&str> = rooms
            .left_out
            .iter()
            .map(|item| item.what.as_str())
            .collect();
        assert_eq!(
            left,
            [
                "Living room / sensor.living",
                "Bathroom / sensor.bath",
                "Bathroom",
                "Garden"
            ]
        );
        assert_eq!(
            rooms.left_out[2].why,
            "none of its thermometers is in the database"
        );

        let nothing = Recorded::from_candidates(Vec::new());
        let message = format!(
            "{:#}",
            super::rooms(&registries, &Choices::default(), Some(&nothing)).unwrap_err()
        );
        assert!(
            message.contains("none of Home Assistant's areas has a thermometer")
                && message
                    .contains("  Kitchen / sensor.kitchen: no hourly statistics in the database"),
            "{message}"
        );
    }
}
