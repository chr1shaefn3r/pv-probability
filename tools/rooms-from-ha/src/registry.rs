//! What Home Assistant knows about the house, as it keeps it: the registries in its
//! `.storage` folder.
//!
//! Floors, areas, devices, entities and labels each have a JSON file of their own,
//! `core.floor_registry` and so on, written by Home Assistant whenever one changes. They
//! are read here as they are, with only the fields the rooms need: everything else - and
//! every field a later Home Assistant adds - is passed over, so a newer file still reads.
//!
//! The registries say which entity is where; what an entity holds right now is in
//! `core.restore_state`, the states Home Assistant saves every fifteen minutes to restore
//! after a restart. A Number helper's value - a room's floor area - is read from there.
//!
//! Nothing else in `.storage` is opened. Some of it holds secrets, such as
//! `core.config_entries`, and the README asks for these files alone to be copied.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// The files read, as Home Assistant names them in `/config/.storage`.
pub const AREAS: &str = "core.area_registry";
pub const FLOORS: &str = "core.floor_registry";
pub const DEVICES: &str = "core.device_registry";
pub const ENTITIES: &str = "core.entity_registry";
pub const LABELS: &str = "core.label_registry";
pub const RESTORE_STATE: &str = "core.restore_state";

/// Every registry the rooms are made from, in Home Assistant's own order.
#[derive(Debug, Clone, Default)]
pub struct Registries {
    /// The folder they were read from.
    pub dir: PathBuf,
    /// Floors in the order Home Assistant lists them: top floor first unless reordered.
    pub floors: Vec<Floor>,
    /// Areas in the order Home Assistant lists them: by name unless reordered.
    pub areas: Vec<Area>,
    /// Devices and child devices, by id.
    pub devices: HashMap<String, Device>,
    pub entities: Vec<Entity>,
    pub labels: Vec<Label>,
    /// The saved states, by entity id, if `core.restore_state` was there.
    pub restored: Option<HashMap<String, Restored>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Floor {
    pub floor_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Area {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub floor_id: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    /// The thermometer chosen as the area's temperature, if one was.
    #[serde(default)]
    pub temperature_entity_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Device {
    pub id: String,
    #[serde(default)]
    pub area_id: Option<String>,
    /// A child device without an area of its own is where its parent is.
    #[serde(default)]
    pub parent_device_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Entity {
    pub entity_id: String,
    #[serde(default)]
    pub area_id: Option<String>,
    #[serde(default)]
    pub device_id: Option<String>,
    /// The device class chosen in Home Assistant, over the integration's own.
    #[serde(default)]
    pub device_class: Option<String>,
    #[serde(default)]
    pub original_device_class: Option<String>,
    #[serde(default)]
    pub disabled_by: Option<String>,
    /// `diagnostic` or `config` for an entity about the device rather than the room.
    #[serde(default)]
    pub entity_category: Option<String>,
    #[serde(default)]
    pub unit_of_measurement: Option<String>,
}

impl Entity {
    /// `sensor` for `sensor.kitchen_temperature`.
    pub fn domain(&self) -> &str {
        self.entity_id
            .split_once('.')
            .map_or("", |(domain, _)| domain)
    }

    pub fn effective_device_class(&self) -> Option<&str> {
        self.device_class
            .as_deref()
            .or(self.original_device_class.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Label {
    pub label_id: String,
    pub name: String,
}

/// An entity's state as Home Assistant saved it to restore after a restart.
#[derive(Debug, Clone, PartialEq)]
pub struct Restored {
    pub state: String,
    pub unit: Option<String>,
}

/// A `.storage` file: which registry it is, and its data.
#[derive(Deserialize)]
struct Store<T> {
    key: String,
    data: T,
}

#[derive(Debug, Deserialize)]
struct AreaData {
    areas: Vec<Area>,
}

#[derive(Deserialize)]
struct FloorData {
    floors: Vec<Floor>,
}

#[derive(Deserialize)]
struct DeviceData {
    devices: Vec<Device>,
    /// Since Home Assistant 2026.9.
    #[serde(default)]
    child_devices: Vec<Device>,
}

#[derive(Deserialize)]
struct EntityData {
    entities: Vec<Entity>,
}

#[derive(Deserialize)]
struct LabelData {
    labels: Vec<Label>,
}

#[derive(Deserialize)]
struct StoredState {
    state: SavedState,
}

#[derive(Deserialize)]
struct SavedState {
    entity_id: String,
    state: String,
    #[serde(default)]
    attributes: HashMap<String, serde_json::Value>,
}

impl Registries {
    /// Read the registries from a copy of Home Assistant's `.storage` folder, or from a
    /// copy of its whole configuration folder, which holds `.storage`.
    pub fn read(dir: &Path) -> Result<Registries> {
        let dir = storage_dir(dir)?;
        let areas: AreaData = required(&dir, AREAS)?;
        let devices: DeviceData = required(&dir, DEVICES)?;
        let entities: EntityData = required(&dir, ENTITIES)?;
        // Home Assistant writes a registry only once something is in it: a house with no
        // floors or no labels has no file for them.
        let floors: Option<FloorData> = optional(&dir, FLOORS)?;
        let labels: Option<LabelData> = optional(&dir, LABELS)?;
        let restored: Option<Vec<StoredState>> = optional(&dir, RESTORE_STATE)?;

        Ok(Registries {
            floors: floors.map(|data| data.floors).unwrap_or_default(),
            areas: areas.areas,
            devices: devices
                .devices
                .into_iter()
                .chain(devices.child_devices)
                .map(|device| (device.id.clone(), device))
                .collect(),
            entities: entities.entities,
            labels: labels.map(|data| data.labels).unwrap_or_default(),
            restored: restored.map(|states| {
                states
                    .into_iter()
                    .map(|stored| {
                        let unit = stored
                            .state
                            .attributes
                            .get("unit_of_measurement")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string);
                        (
                            stored.state.entity_id,
                            Restored {
                                state: stored.state.state,
                                unit,
                            },
                        )
                    })
                    .collect()
            }),
            dir,
        })
    }

    /// The area an entity is in: its own, or else its device's, or else - for a child
    /// device without one of its own - its parent device's. As Home Assistant decides it.
    pub fn area_of<'a>(&'a self, entity: &'a Entity) -> Option<&'a str> {
        if let Some(area) = &entity.area_id {
            return Some(area);
        }
        let device = self.devices.get(entity.device_id.as_deref()?)?;
        if let Some(area) = &device.area_id {
            return Some(area);
        }
        let parent = self.devices.get(device.parent_device_id.as_deref()?)?;
        parent.area_id.as_deref()
    }

    pub fn entity(&self, entity_id: &str) -> Option<&Entity> {
        self.entities
            .iter()
            .find(|entity| entity.entity_id == entity_id)
    }

    /// Where a file the run needs would be, to name in a message.
    pub fn path(&self, file: &str) -> PathBuf {
        self.dir.join(file)
    }
}

/// The folder holding the registries: the one given, or its `.storage`.
fn storage_dir(dir: &Path) -> Result<PathBuf> {
    if !dir.is_dir() {
        bail!(
            "{} is not a folder; give --storage the folder you copied Home Assistant's \
             registries into",
            dir.display()
        );
    }
    let nested = dir.join(".storage");
    if !dir.join(AREAS).exists() && nested.join(AREAS).exists() {
        return Ok(nested);
    }
    Ok(dir.to_path_buf())
}

fn required<T: DeserializeOwned>(dir: &Path, file: &str) -> Result<T> {
    match optional(dir, file)? {
        Some(data) => Ok(data),
        None => bail!(
            "{} is missing; copy /config/.storage/{file} from Home Assistant beside the other \
             registries",
            dir.join(file).display()
        ),
    }
}

fn optional<T: DeserializeOwned>(dir: &Path, file: &str) -> Result<Option<T>> {
    let path = dir.join(file);
    if !path.exists() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    parse(&text, file)
        .map(Some)
        .with_context(|| format!("in {}", path.display()))
}

/// Parse the contents of a `.storage` file, checking it is the registry it should be.
pub fn parse<T: DeserializeOwned>(text: &str, file: &str) -> Result<T> {
    let store: Store<serde_json::Value> = serde_json::from_str(text)
        .with_context(|| format!("not a Home Assistant storage file, as {file} should be"))?;
    if store.key != file {
        bail!(
            "it holds {}, not {file}; copy {file} itself from /config/.storage",
            store.key
        );
    }
    serde_json::from_value(store.data)
        .with_context(|| format!("{file} is not laid out as this tool knows it"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_registry_and_passes_over_what_it_does_not_need() {
        let areas: AreaData = parse(
            r#"{"version": 1, "minor_version": 10, "key": "core.area_registry", "data": {
                "areas": [{"aliases": [], "floor_id": "eg", "humidity_entity_id": null,
                  "icon": null, "id": "kuche", "labels": ["underfloor_heating"],
                  "name": "Küche", "occupancy_entity_id": null, "picture": null,
                  "temperature_entity_id": "sensor.kuche_temperature",
                  "created_at": "2025-01-01T00:00:00+00:00", "something_new": 1}]}}"#,
            AREAS,
        )
        .unwrap();
        assert_eq!(
            areas.areas,
            [Area {
                id: "kuche".into(),
                name: "Küche".into(),
                floor_id: Some("eg".into()),
                labels: vec!["underfloor_heating".into()],
                temperature_entity_id: Some("sensor.kuche_temperature".into()),
            }]
        );
    }

    #[test]
    fn an_older_area_registry_without_the_newer_fields_still_reads() {
        let areas: AreaData = parse(
            r#"{"version": 1, "minor_version": 3, "key": "core.area_registry",
                "data": {"areas": [{"id": "bad", "name": "Bad", "picture": null}]}}"#,
            AREAS,
        )
        .unwrap();
        assert_eq!(areas.areas[0].floor_id, None);
        assert!(areas.areas[0].labels.is_empty());
    }

    #[test]
    fn the_wrong_file_is_named() {
        let error = parse::<AreaData>(
            r#"{"version": 1, "key": "core.device_registry", "data": {"devices": []}}"#,
            AREAS,
        )
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("it holds core.device_registry, not core.area_registry"),
            "{error:#}"
        );
        let error = parse::<AreaData>("[1, 2]", AREAS).unwrap_err();
        assert!(
            format!("{error:#}").contains("not a Home Assistant storage file"),
            "{error:#}"
        );
    }

    fn registries() -> Registries {
        let device = |id: &str, area: Option<&str>, parent: Option<&str>| Device {
            id: id.into(),
            area_id: area.map(Into::into),
            parent_device_id: parent.map(Into::into),
        };
        Registries {
            devices: [
                device("thermostat", Some("bathroom"), None),
                device("hub", Some("hall"), None),
                device("hub_channel", None, Some("hub")),
                device("hub_channel_moved", Some("office"), Some("hub")),
                device("loose", None, None),
            ]
            .into_iter()
            .map(|device| (device.id.clone(), device))
            .collect(),
            ..Registries::default()
        }
    }

    #[test]
    fn an_entity_is_where_it_is_put_or_else_where_its_device_is() {
        let registries = registries();
        let entity = |area: Option<&str>, device: Option<&str>| Entity {
            entity_id: "sensor.x".into(),
            area_id: area.map(Into::into),
            device_id: device.map(Into::into),
            ..Entity::default()
        };
        let area = |area, device| {
            registries
                .area_of(&entity(area, device))
                .map(str::to_string)
        };
        assert_eq!(
            area(Some("kitchen"), Some("thermostat")),
            Some("kitchen".into())
        );
        assert_eq!(area(None, Some("thermostat")), Some("bathroom".into()));
        assert_eq!(area(None, Some("hub_channel")), Some("hall".into()));
        assert_eq!(area(None, Some("hub_channel_moved")), Some("office".into()));
        assert_eq!(area(None, Some("loose")), None);
        assert_eq!(area(None, Some("gone")), None);
        assert_eq!(area(None, None), None);
    }

    #[test]
    fn a_device_class_chosen_in_home_assistant_wins() {
        let entity = Entity {
            entity_id: "sensor.probe".into(),
            device_class: Some("temperature".into()),
            original_device_class: Some("voltage".into()),
            ..Entity::default()
        };
        assert_eq!(entity.domain(), "sensor");
        assert_eq!(entity.effective_device_class(), Some("temperature"));
    }

    #[test]
    fn a_missing_registry_says_which_to_copy() {
        let dir = std::env::temp_dir().join(format!("rooms-from-ha-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let error = Registries::read(&dir).unwrap_err();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            format!("{error:#}").contains("copy /config/.storage/core.area_registry"),
            "{error:#}"
        );
        let error = Registries::read(Path::new("/nonexistent/storage")).unwrap_err();
        assert!(
            format!("{error:#}").contains("is not a folder"),
            "{error:#}"
        );
    }
}
