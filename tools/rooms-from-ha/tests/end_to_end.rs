//! From a copy of Home Assistant's registries - and a recorder database - to the rooms file,
//! without ever touching a real Home Assistant instance.
//!
//! `demo-storage` holds the registries of the demo house: the floors, areas, devices and
//! sensors a Home Assistant would have for the rooms `ha-testdb` records, a Number helper
//! with each room's floor area, a label on the rooms heated from the floor - and what a
//! real one has beside them: a garage with only a light in it, a weather station in the
//! garden, a smart plug reporting its chip's temperature, an air quality monitor whose
//! thermometer the recorder keeps no statistics of.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rusqlite::Connection;

use ha_rooms::rooms::House;
use ha_testdb::names::out_of_line;
use ha_testdb::{self as testdb, Flavour, Outages, ts};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("rooms-from-ha-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn storage() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("demo-storage")
}

/// The demo house's thermometers, a few days of them.
fn demo_database(path: &Path) {
    let conn = Connection::open(path).unwrap();
    testdb::create_schema(&conn, Flavour::Modern);
    testdb::insert_synthetic_temperatures(&conn, ts("2024-01-01 00:00:00"), 5, 5, &Outages::none());
}

fn rooms_from_ha(args: &[&OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rooms-from-ha"))
        .args(args)
        .output()
        .expect("the binary runs")
}

fn succeeded(output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
}

fn failed(output: &Output) -> String {
    assert!(!output.status.success(), "the run should have failed");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn the_demo_houses_registries_write_the_example_rooms_file() {
    let scratch = Scratch::new("example");
    let db = scratch.path("ha.db");
    let out = scratch.path("rooms.toml");
    demo_database(&db);
    let storage = storage();
    let args: [&OsStr; 8] = [
        "--storage".as_ref(),
        storage.as_os_str(),
        "--db".as_ref(),
        db.as_os_str(),
        "--total-area".as_ref(),
        "120".as_ref(),
        "-o".as_ref(),
        out.as_os_str(),
    ];

    let stdout = succeeded(&rooms_from_ha(&args));
    assert!(
        stdout.contains("2 floors, 5 rooms, 5 thermometers; every room with its floor area"),
        "{stdout}"
    );
    for note in [
        "Garage: no thermometer",
        "Garden: on no floor",
        "Bedroom / sensor.bedroom_air_quality_temperature: no hourly statistics",
    ] {
        assert!(stdout.contains(note), "{note}: {stdout}");
    }
    assert!(
        !stdout.contains("desk_plug"),
        "the plug's chip is passed over, said only with -v"
    );
    let written = House::read(&out).unwrap();
    let example = House::parse(include_str!("../../heating-energy/rooms.example.toml")).unwrap();
    assert_eq!(written, example);

    // Nothing changed in Home Assistant, nothing changes in the file.
    let before = std::fs::read_to_string(&out).unwrap();
    let stdout = succeeded(&rooms_from_ha(&args));
    assert!(stdout.contains("unchanged"), "{stdout}");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), before);
}

#[test]
fn without_the_database_every_thermometer_in_a_room_counts() {
    let storage = storage();
    let output = rooms_from_ha(&[
        "--storage".as_ref(),
        storage.as_os_str(),
        "-o".as_ref(),
        "-".as_ref(),
        "-v".as_ref(),
    ]);
    let file = succeeded(&output);
    let said = String::from_utf8_lossy(&output.stderr);
    let house = House::parse(&file).unwrap();
    let bedroom = house
        .rooms()
        .find(|(_, room)| room.name == "Bedroom")
        .unwrap()
        .1;
    assert_eq!(
        bedroom.sensors,
        [
            "sensor.bedroom_temperature",
            "sensor.bedroom_air_quality_temperature"
        ]
    );
    assert!(
        said.contains(
            "Office / sensor.desk_plug_device_temperature: marked diagnostic: about its device \
             rather than the room"
        ),
        "{said}"
    );
    assert!(said.contains("6 thermometers"), "{said}");
}

#[test]
fn a_file_written_by_hand_is_not_written_over() {
    let scratch = Scratch::new("by-hand");
    let out = scratch.path("rooms.toml");
    let by_hand =
        "[[floor]]\nname = \"Attic\"\nrooms = [{ name = \"Den\", sensor = \"sensor.den\" }]\n";
    std::fs::write(&out, by_hand).unwrap();
    let storage = storage();
    let mut args: Vec<&OsStr> = vec![
        "--storage".as_ref(),
        storage.as_os_str(),
        "-o".as_ref(),
        out.as_os_str(),
    ];

    let said = failed(&rooms_from_ha(&args));
    assert!(said.contains("was not written by rooms-from-ha"), "{said}");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), by_hand);

    args.push("--force".as_ref());
    let stdout = succeeded(&rooms_from_ha(&args));
    assert!(stdout.contains("rewrote"), "{stdout}");
    assert_eq!(House::read(&out).unwrap().room_count(), 5);
}

#[test]
fn the_command_line_reshapes_the_house_and_its_typos_are_named() {
    let storage = storage();
    let output = rooms_from_ha(&[
        "--storage".as_ref(),
        storage.as_os_str(),
        "--skip-area".as_ref(),
        "office".as_ref(),
        "--skip-sensor".as_ref(),
        "sensor.bedroom_air_quality_temperature".as_ref(),
        "--underfloor-label".as_ref(),
        "underfloor heating".as_ref(),
        "-o".as_ref(),
        "-".as_ref(),
    ]);
    let house = House::parse(&succeeded(&output)).unwrap();
    let rooms: Vec<(&str, usize, bool)> = house
        .rooms()
        .map(|(_, room)| {
            (
                room.name.as_str(),
                room.sensors.len(),
                room.heating == ha_rooms::rooms::Heating::Underfloor,
            )
        })
        .collect();
    assert_eq!(
        rooms,
        [
            ("Living room", 1, false),
            ("Kitchen", 1, true),
            ("Bedroom", 1, false),
            ("Bathroom", 1, true),
        ]
    );

    let said = failed(&rooms_from_ha(&[
        "--storage".as_ref(),
        storage.as_os_str(),
        "--skip-area".as_ref(),
        "Cellar".as_ref(),
        "-o".as_ref(),
        "-".as_ref(),
    ]));
    assert!(
        said.contains(
            "--skip-area \"Cellar\" names no area; Home Assistant's areas are Living room, \
             Kitchen, Office, Garage, Bedroom, Bathroom, Garden"
        ),
        "{said}"
    );
}

#[test]
fn the_configuration_folder_will_do_as_well_as_storage_itself() {
    let scratch = Scratch::new("config");
    let nested = scratch.path(".storage");
    std::fs::create_dir_all(&nested).unwrap();
    for entry in std::fs::read_dir(storage()).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), nested.join(entry.file_name())).unwrap();
    }
    let config = scratch.path("");
    let file = succeeded(&rooms_from_ha(&[
        "--storage".as_ref(),
        config.as_os_str(),
        "-o".as_ref(),
        "-".as_ref(),
    ]));
    assert_eq!(House::parse(&file).unwrap().room_count(), 5);
}

#[test]
fn what_the_run_says_and_writes_uses_the_names_of_the_dictionary() {
    let scratch = Scratch::new("names");
    let db = scratch.path("ha.db");
    demo_database(&db);
    let storage = storage();
    let output = rooms_from_ha(&[
        "--storage".as_ref(),
        storage.as_os_str(),
        "--db".as_ref(),
        db.as_os_str(),
        "-o".as_ref(),
        "-".as_ref(),
        "-v".as_ref(),
    ]);
    let file = succeeded(&output);
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(out_of_line(&file), [""; 0]);
    assert_eq!(out_of_line(&said), [""; 0]);

    // A thermometer chosen for two rooms, and the passed over one beside a chosen one.
    let chosen = scratch.path("chosen");
    std::fs::create_dir_all(&chosen).unwrap();
    for entry in std::fs::read_dir(&storage).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), chosen.join(entry.file_name())).unwrap();
    }
    let areas = chosen.join("core.area_registry");
    let text = std::fs::read_to_string(&areas).unwrap().replacen(
        "\"temperature_entity_id\": null",
        "\"temperature_entity_id\": \"sensor.kitchen_temperature\"",
        1,
    );
    std::fs::write(&areas, text).unwrap();
    let said = failed(&rooms_from_ha(&[
        "--storage".as_ref(),
        chosen.as_os_str(),
        "-o".as_ref(),
        "-".as_ref(),
    ]));
    assert!(said.contains("sensor.kitchen_temperature"), "{said}");
    assert_eq!(out_of_line(&said), [""; 0]);
}
