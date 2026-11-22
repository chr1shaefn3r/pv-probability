//! Home Assistant's own record of the house: its floors, the areas on each, and which area
//! every device and entity is in.
//!
//! None of it is in the recorder database. Home Assistant keeps it in JSON files under
//! `/config/.storage`, one per registry, each wrapping its contents in the same envelope:
//!
//! ```text
//! core.floor_registry    {"data": {"floors": [{"floor_id", "name", "level", ...}]}}
//! core.area_registry     {"data": {"areas": [{"id", "name", "floor_id", "temperature_entity_id", ...}]}}
//! core.device_registry   {"data": {"devices": [{"id", "area_id", "name", "name_by_user", ...}]}}
//! core.entity_registry   {"data": {"entities": [{"entity_id", "area_id", "device_id", ...}]}}
//! ```
//!
//! Only the keys read here are named; every other key is ignored, and so is every
//! version number, so a registry from an older or a newer Home Assistant reads the same.
//! An area with no `floor_id` - every area, before Home Assistant had floors - is on no
//! floor, and an area with no `temperature_entity_id` has no thermometer chosen for it.
//! The floors and the areas are listed in the order Home Assistant keeps them, which is
//! the order its user put them in.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// The registry files read, by the names they have in `/config/.storage`.
pub const FLOORS: &str = "core.floor_registry";
pub const AREAS: &str = "core.area_registry";
pub const DEVICES: &str = "core.device_registry";
pub const ENTITIES: &str = "core.entity_registry";

/// What Home Assistant knows of the house's floors and areas, and where everything is.
#[derive(Debug, Clone, PartialEq)]
pub struct Registry {
    /// Every floor, in Home Assistant's order.
    pub floors: Vec<Floor>,
    /// Every area, in Home Assistant's order.
    pub areas: Vec<Area>,
    /// Every entity, in Home Assistant's order.
    pub entities: Vec<Entity>,
    devices: HashMap<String, Device>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Floor {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    pub id: String,
    pub name: String,
    /// The floor it is on, if it is on one.
    pub floor_id: Option<String>,
    /// The thermometer chosen for it in Home Assistant, if one was.
    pub temperature_entity_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    pub entity_id: String,
    /// The area set on the entity itself, which overrides its device's.
    area_id: Option<String>,
    device_id: Option<String>,
    pub disabled: bool,
    pub hidden: bool,
    /// `diagnostic` or `config` for an entity that is not one of its device's primary
    /// readings - a device's own temperature, say.
    pub category: Option<String>,
    /// The device class set on it, or else the one its integration gave it.
    pub device_class: Option<String>,
    /// The name set on it, or else the one its integration gave it.
    name: Option<String>,
    /// Whether its name is only its part of its device's: "Temperature" of "Kitchen
    /// thermometer".
    has_entity_name: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Device {
    area_id: Option<String>,
    name: Option<String>,
}

/// Every registry file wraps its contents in `data`.
#[derive(Deserialize)]
struct Store<T> {
    key: Option<String>,
    data: T,
}

#[derive(Deserialize)]
struct FloorsFile {
    floors: Vec<FloorEntry>,
}

#[derive(Deserialize)]
struct FloorEntry {
    floor_id: String,
    name: String,
}

#[derive(Deserialize)]
struct AreasFile {
    areas: Vec<AreaEntry>,
}

#[derive(Deserialize)]
struct AreaEntry {
    id: String,
    name: String,
    floor_id: Option<String>,
    temperature_entity_id: Option<String>,
}

#[derive(Deserialize)]
struct DevicesFile {
    devices: Vec<DeviceEntry>,
    /// The parts of a device Home Assistant splits off as devices of their own, each with
    /// an area of its own.
    #[serde(default)]
    child_devices: Vec<DeviceEntry>,
}

#[derive(Deserialize)]
struct DeviceEntry {
    id: String,
    area_id: Option<String>,
    name: Option<String>,
    name_by_user: Option<String>,
}

#[derive(Deserialize)]
struct EntitiesFile {
    entities: Vec<EntityEntry>,
}

#[derive(Deserialize)]
struct EntityEntry {
    entity_id: String,
    area_id: Option<String>,
    device_id: Option<String>,
    disabled_by: Option<String>,
    hidden_by: Option<String>,
    entity_category: Option<String>,
    device_class: Option<String>,
    original_device_class: Option<String>,
    name: Option<String>,
    original_name: Option<String>,
    #[serde(default)]
    has_entity_name: bool,
}

impl Registry {
    /// Read the registry from the directory that holds a copy of it: `dir` if given,
    /// otherwise the database's own directory. Either may hold the files themselves or a
    /// `.storage` directory with them in, as Home Assistant's `/config` does.
    pub fn find(dir: Option<&Path>, db: &Path) -> Result<Registry> {
        let base = match dir {
            Some(dir) => dir.to_path_buf(),
            None => match db.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
                _ => PathBuf::from("."),
            },
        };
        let looked = [base.clone(), base.join(".storage")];
        let Some(found) = looked.iter().find(|dir| dir.join(AREAS).is_file()) else {
            bail!(
                "Home Assistant keeps its floors and areas in /config/.storage, not in the \
                 recorder database, and there is no {AREAS} in {} or {}. Copy the registry \
                 from the Home Assistant machine, for instance with\n\n  \
                 scp 'homeassistant.local:/config/.storage/core.*_registry' {}\n\n\
                 and {}",
                looked[0].display(),
                looked[1].display(),
                shell_path(&looked[0]),
                if dir.is_some() {
                    "run again"
                } else {
                    "run again, or name the directory you copied it to with --registry"
                }
            );
        };
        let read = |name: &str| -> Result<Option<String>> {
            let path = found.join(name);
            if !path.is_file() {
                return Ok(None);
            }
            std::fs::read_to_string(&path)
                .map(Some)
                .with_context(|| format!("failed to read {}", path.display()))
        };
        let need = |name: &str| -> Result<String> {
            read(name)?.with_context(|| {
                format!(
                    "{} holds {AREAS} but not {name}; copy all of Home Assistant's \
                     core.*_registry files",
                    found.display()
                )
            })
        };
        Registry::parse(
            read(FLOORS)?.as_deref(),
            &need(AREAS)?,
            &need(DEVICES)?,
            &need(ENTITIES)?,
        )
        .with_context(|| format!("in Home Assistant's registry in {}", found.display()))
    }

    /// Read the registry from the contents of its files. Without a floor registry - Home
    /// Assistant before 2024.4 had none - there are no floors.
    pub fn parse(
        floors: Option<&str>,
        areas: &str,
        devices: &str,
        entities: &str,
    ) -> Result<Registry> {
        let floors = match floors {
            Some(text) => file::<FloorsFile>(text, FLOORS)?.floors,
            None => Vec::new(),
        };
        let areas = file::<AreasFile>(areas, AREAS)?.areas;
        let devices = file::<DevicesFile>(devices, DEVICES)?;
        let entities = file::<EntitiesFile>(entities, ENTITIES)?.entities;

        let devices = devices
            .devices
            .into_iter()
            .chain(devices.child_devices)
            .map(|device| {
                (
                    device.id,
                    Device {
                        area_id: device.area_id,
                        name: device.name_by_user.or(device.name),
                    },
                )
            })
            .collect();
        Ok(Registry {
            floors: floors
                .into_iter()
                .map(|floor| Floor {
                    id: floor.floor_id,
                    name: floor.name,
                })
                .collect(),
            areas: areas
                .into_iter()
                .map(|area| Area {
                    id: area.id,
                    name: area.name,
                    floor_id: area.floor_id,
                    temperature_entity_id: area.temperature_entity_id,
                })
                .collect(),
            entities: entities
                .into_iter()
                .map(|entity| Entity {
                    entity_id: entity.entity_id,
                    area_id: entity.area_id,
                    device_id: entity.device_id,
                    disabled: entity.disabled_by.is_some(),
                    hidden: entity.hidden_by.is_some(),
                    category: entity.entity_category,
                    device_class: entity.device_class.or(entity.original_device_class),
                    name: entity.name.or(entity.original_name),
                    has_entity_name: entity.has_entity_name,
                })
                .collect(),
            devices,
        })
    }

    /// The area an entity is in: its own, or else its device's.
    pub fn area_of<'a>(&'a self, entity: &'a Entity) -> Option<&'a str> {
        entity
            .area_id
            .as_deref()
            .or_else(|| self.device(entity)?.area_id.as_deref())
    }

    /// The name Home Assistant shows for an entity, as near as the registry tells it: its
    /// own, after its device's where it is named as a part of the device.
    pub fn display_name(&self, entity: &Entity) -> Option<String> {
        let own = entity.name.as_deref().filter(|name| !name.is_empty());
        let device = entity
            .has_entity_name
            .then(|| self.device(entity)?.name.as_deref())
            .flatten()
            .filter(|name| !name.is_empty());
        match (device, own) {
            (Some(device), Some(own)) => Some(format!("{device} {own}")),
            (Some(name), None) | (None, Some(name)) => Some(name.to_string()),
            (None, None) => None,
        }
    }

    fn device(&self, entity: &Entity) -> Option<&Device> {
        self.devices.get(entity.device_id.as_deref()?)
    }
}

/// Parse one registry file, saying which it was supposed to be if it is not.
fn file<T: DeserializeOwned>(text: &str, name: &str) -> Result<T> {
    let store: Store<T> = serde_json::from_str(text)
        .with_context(|| format!("{name} is not one of Home Assistant's registry files"))?;
    if let Some(key) = &store.key
        && key != name
    {
        bail!("the file called {name} holds {key}");
    }
    Ok(store.data)
}

/// A directory as it would be typed into a shell, `.` for the current one.
fn shell_path(dir: &Path) -> String {
    let text = dir.display().to_string();
    if text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-~".contains(c))
    {
        text
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo() -> Registry {
        let files: HashMap<&str, String> = ha_testdb::demo_registry().into_iter().collect();
        Registry::parse(
            Some(&files[FLOORS]),
            &files[AREAS],
            &files[DEVICES],
            &files[ENTITIES],
        )
        .expect("the demo registry parses")
    }

    #[test]
    fn floors_and_areas_keep_home_assistants_order() {
        let registry = demo();
        let floors: Vec<&str> = registry.floors.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(floors, ["Ground floor", "First floor"]);
        let areas: Vec<(&str, Option<&str>)> = registry
            .areas
            .iter()
            .map(|area| (area.name.as_str(), area.floor_id.as_deref()))
            .collect();
        assert_eq!(
            areas,
            [
                ("Living room", Some("ground_floor")),
                ("Kitchen", Some("ground_floor")),
                ("Office", Some("ground_floor")),
                ("Hallway", Some("ground_floor")),
                ("Bedroom", Some("first_floor")),
                ("Bathroom", Some("first_floor")),
                ("Garden", None),
            ]
        );
        assert_eq!(
            registry.areas[0].temperature_entity_id.as_deref(),
            Some("sensor.living_room_temperature")
        );
    }

    #[test]
    fn an_entity_is_in_its_own_area_or_else_its_devices() {
        let registry = Registry::parse(
            None,
            r#"{"data": {"areas": [{"id": "kitchen", "name": "Kitchen"}, {"id": "hall", "name": "Hall"}]}}"#,
            r#"{"data": {"devices": [{"id": "d1", "area_id": "kitchen", "name": "Plug", "name_by_user": null}],
                "child_devices": [{"id": "d2", "area_id": "hall", "name": "Plug, socket 2"}]}}"#,
            r#"{"data": {"entities": [
                {"entity_id": "sensor.a", "device_id": "d1", "area_id": null},
                {"entity_id": "sensor.b", "device_id": "d1", "area_id": "hall"},
                {"entity_id": "sensor.c", "device_id": "d2"},
                {"entity_id": "sensor.d", "device_id": "gone"},
                {"entity_id": "sensor.e"}
            ]}}"#,
        )
        .unwrap();
        let areas: Vec<Option<&str>> = registry
            .entities
            .iter()
            .map(|entity| registry.area_of(entity))
            .collect();
        assert_eq!(
            areas,
            [Some("kitchen"), Some("hall"), Some("hall"), None, None]
        );
        assert!(registry.floors.is_empty(), "no floor registry, no floors");
        assert_eq!(
            registry.areas[0].floor_id, None,
            "an area from before floors"
        );
    }

    #[test]
    fn names_follow_home_assistants_rules() {
        let registry = Registry::parse(
            None,
            r#"{"data": {"areas": []}}"#,
            r#"{"data": {"devices": [{"id": "d1", "name": "Aqara 1", "name_by_user": "Kitchen sensor"}]}}"#,
            r#"{"data": {"entities": [
                {"entity_id": "sensor.a", "device_id": "d1", "has_entity_name": true, "original_name": "Temperature"},
                {"entity_id": "sensor.b", "device_id": "d1", "has_entity_name": true, "name": "Air", "original_name": "Temperature"},
                {"entity_id": "sensor.c", "device_id": "d1", "has_entity_name": true, "original_name": null},
                {"entity_id": "sensor.d", "device_id": "d1", "has_entity_name": false, "original_name": "Old style"},
                {"entity_id": "sensor.e"}
            ]}}"#,
        )
        .unwrap();
        let names: Vec<Option<String>> = registry
            .entities
            .iter()
            .map(|entity| registry.display_name(entity))
            .collect();
        assert_eq!(
            names,
            [
                Some("Kitchen sensor Temperature".to_string()),
                Some("Kitchen sensor Air".to_string()),
                Some("Kitchen sensor".to_string()),
                Some("Old style".to_string()),
                None,
            ]
        );
    }

    #[test]
    fn what_an_entity_is_comes_from_its_own_settings_first() {
        let registry = Registry::parse(
            None,
            r#"{"data": {"areas": []}}"#,
            r#"{"data": {"devices": []}}"#,
            r#"{"data": {"entities": [
                {"entity_id": "sensor.a", "disabled_by": "user", "hidden_by": null, "entity_category": "diagnostic",
                 "device_class": null, "original_device_class": "temperature"},
                {"entity_id": "sensor.b", "disabled_by": null, "hidden_by": "integration",
                 "device_class": "temperature", "original_device_class": "humidity"}
            ]}}"#,
        )
        .unwrap();
        let [a, b] = &registry.entities[..] else {
            panic!("two entities")
        };
        assert!(a.disabled && !a.hidden);
        assert_eq!(a.category.as_deref(), Some("diagnostic"));
        assert_eq!(a.device_class.as_deref(), Some("temperature"));
        assert!(!b.disabled && b.hidden);
        assert_eq!(
            b.device_class.as_deref(),
            Some("temperature"),
            "set over given"
        );
    }

    #[test]
    fn a_wrong_file_is_named() {
        let error = Registry::parse(
            None,
            r#"{"key": "core.device_registry", "data": {"areas": []}}"#,
            r#"{"data": {"devices": []}}"#,
            r#"{"data": {"entities": []}}"#,
        )
        .unwrap_err();
        assert!(
            format!("{error:#}")
                .contains("the file called core.area_registry holds core.device_registry"),
            "{error:#}"
        );
        let error = Registry::parse(None, "not json", "{}", "{}").unwrap_err();
        assert!(
            format!("{error:#}").contains("core.area_registry is not one of Home Assistant's"),
            "{error:#}"
        );
    }

    /// A directory of its own for one test, removed afterwards.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "heating-energy-registry-{name}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn it_is_found_beside_the_database_or_in_a_storage_directory_there() {
        let scratch = Scratch::new("beside");
        let db = scratch.0.join("ha.db");
        let error = Registry::find(None, &db).unwrap_err();
        let message = format!("{error:#}");
        assert!(
            message.contains("there is no core.area_registry in"),
            "{message}"
        );
        assert!(message.contains("scp 'homeassistant.local:/config/.storage/core.*_registry'"));
        assert!(message.contains("--registry"), "{message}");

        ha_testdb::write_demo_registry(&scratch.0.join(".storage")).unwrap();
        assert_eq!(Registry::find(None, &db).unwrap(), demo());
        assert_eq!(
            Registry::find(
                Some(&scratch.0.join(".storage")),
                Path::new("elsewhere/ha.db")
            )
            .unwrap(),
            demo()
        );

        std::fs::remove_file(scratch.0.join(".storage").join(DEVICES)).unwrap();
        let error = Registry::find(Some(&scratch.0), &db).unwrap_err();
        assert!(
            format!("{error:#}").contains("but not core.device_registry"),
            "{error:#}"
        );
        std::fs::remove_file(scratch.0.join(".storage").join(FLOORS)).unwrap();
        ha_testdb::write_demo_registry(&scratch.0.join("copy")).unwrap();
        std::fs::remove_file(scratch.0.join("copy").join(FLOORS)).unwrap();
        let registry = Registry::find(Some(&scratch.0.join("copy")), &db).unwrap();
        assert!(
            registry.floors.is_empty(),
            "the floor registry may be missing"
        );
        assert_eq!(registry.areas.len(), demo().areas.len());
    }
}
