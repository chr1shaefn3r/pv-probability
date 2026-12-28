//! The whole pipeline, from a synthetic Home Assistant recorder database to the files the
//! tool writes, through the binary itself.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use rusqlite::Connection;

use ha_testdb::names::{out_of_line, visible_text};
use ha_testdb::{
    self as testdb, EXPORT_ENTITY, Flavour, HOUSE_ENTITY, IMPORT_ENTITY, INVERTER_ENTITY, Outages,
    ts,
};

/// A scratch directory for one test, removed again when it ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("lastprofil-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self, file: &str) -> PathBuf {
        self.0.join(file)
    }

    /// Every meter of the synthetic household for `days` days from 1 January 2024 on.
    fn household(&self, days: i64, outages: &Outages) -> PathBuf {
        let path = self.path("ha.db");
        let conn = Connection::open(&path).unwrap();
        testdb::create_schema(&conn, Flavour::Modern);
        let start = ts("2024-01-01 00:00:00");
        testdb::insert_synthetic_grid_power(&conn, start, days, 7, outages);
        testdb::insert_synthetic_house_power(&conn, start, days, 7, outages);
        path
    }

    /// Run the tool on `db`, in this directory.
    fn run(&self, db: &Path, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_lastprofil"))
            .current_dir(&self.0)
            .arg("--db")
            .arg(db)
            .args(["--tz", "UTC"])
            .args(extra)
            .output()
            .expect("the binary runs")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const METERS: [&str; 6] = [
    "--import-entity",
    IMPORT_ENTITY,
    "--solar-entity",
    INVERTER_ENTITY,
    "--export-entity",
    EXPORT_ENTITY,
];

fn stdout(output: &Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout.clone()).unwrap()
}

/// The CSV's hours and values, after checking its header.
fn rows(path: &Path) -> Vec<(String, Option<f64>)> {
    let csv = std::fs::read_to_string(path).expect("the profile was written");
    let mut lines = csv.split("\r\n");
    assert_eq!(lines.next(), Some("\"Datetime\";\"Power\""));
    lines
        .map(|line| {
            let (hour, value) = line.split_once(';').expect("two columns");
            let value = (!value.is_empty()).then(|| value.parse().expect("a bare number"));
            (hour.trim_matches('"').to_string(), value)
        })
        .collect()
}

#[test]
fn a_year_of_history_fills_the_calculators_year() {
    let scratch = Scratch::new("year");
    let db = scratch.household(400, &Outages::none());
    let out = stdout(&scratch.run(&db, &METERS));

    let rows = rows(&scratch.path("lastprofil.csv"));
    assert_eq!(rows.len(), 8_784);
    assert_eq!(rows[0].0, "20200101:00");
    assert_eq!(rows[8_783].0, "20201231:23");
    assert!(rows.iter().all(|(_, value)| value.is_some()));
    // The house idles at 250 to 370 W and cooks in the evening.
    assert!(rows.iter().all(|(_, value)| value.unwrap() >= 250.0));

    let kwh = rows.iter().filter_map(|(_, value)| *value).sum::<f64>() / 1_000.0;
    assert!(out.contains("wrote lastprofil.csv: "), "{out}");
    assert!(out.contains("8784 hours of 2020"), "{out}");
    assert!(out.contains(&format!("{kwh:.0} kWh")), "{kwh} in {out}");
    assert!(
        out.contains("sensor.grid_import_power + sensor.inverter_power - sensor.grid_export_power"),
        "{out}"
    );
    assert!(out.contains("covers 2024-01-01 to 2025-02-03"), "{out}");
}

#[test]
fn the_meters_and_the_whole_house_sensor_say_the_same() {
    let scratch = Scratch::new("balance");
    let db = scratch.household(400, &Outages::none());
    stdout(&scratch.run(&db, &METERS));
    let balanced = rows(&scratch.path("lastprofil.csv"));
    let whole = ["--consumption-entity", HOUSE_ENTITY, "--csv", "house.csv"];
    stdout(&scratch.run(&db, &whole));
    let measured = rows(&scratch.path("house.csv"));
    for (balanced, measured) in balanced.iter().zip(&measured) {
        assert_eq!(balanced.0, measured.0);
        assert!(
            (balanced.1.unwrap() - measured.1.unwrap()).abs() <= 1.0,
            "{balanced:?} against {measured:?}"
        );
    }
}

#[test]
fn an_inverter_that_sleeps_at_night_changes_nothing() {
    let scratch = Scratch::new("asleep");
    let db = scratch.household(400, &Outages::none());
    stdout(&scratch.run(&db, &METERS));
    let awake = rows(&scratch.path("lastprofil.csv"));
    // The same history with every reading of zero gone from the inverter.
    let conn = Connection::open(&db).unwrap();
    let gone = conn
        .execute(
            "DELETE FROM statistics WHERE mean = 0 AND metadata_id = \
             (SELECT id FROM statistics_meta WHERE statistic_id = ?1)",
            [INVERTER_ENTITY],
        )
        .unwrap();
    assert!(gone > 400 * 8, "{gone} hours of night");
    drop(conn);
    stdout(&scratch.run(&db, &METERS));
    assert_eq!(rows(&scratch.path("lastprofil.csv")), awake);
}

#[test]
fn missing_hours_are_filled_with_the_average_of_their_hour() {
    let scratch = Scratch::new("outage");
    // 40 days of spring gone, and no second spring to stand in for them.
    let outage = Outages {
        missing_ranges: vec![(90, 130)],
        ..Outages::default()
    };
    let db = scratch.household(400, &outage);
    let out = stdout(&scratch.run(&db, &["--consumption-entity", HOUSE_ENTITY]));
    let rows = rows(&scratch.path("lastprofil.csv"));
    assert!(
        rows.iter().all(|(_, value)| value.is_some()),
        "every hour is filled"
    );

    // 20 April 2020 lies in the outage, 10 July does not.
    let day = |date: &str| -> Vec<f64> {
        rows.iter()
            .filter(|(hour, _)| hour.starts_with(date))
            .map(|(_, value)| value.unwrap())
            .collect()
    };
    assert_eq!(
        day("20200420"),
        day("20200421"),
        "the same average every day"
    );
    assert_ne!(day("20200710"), day("20200711"));
    assert!(day("20200420")[19] > 2_000.0, "with its evening peak");
    assert!(out.contains("960 filled with the average"), "{out}");
}

#[test]
fn an_hour_of_the_day_that_was_never_recorded_is_an_error() {
    let scratch = Scratch::new("never");
    let nights_off = Outages {
        missing_hours: vec![2, 3],
        ..Outages::default()
    };
    let db = scratch.household(30, &nights_off);
    let output = scratch.run(&db, &["--consumption-entity", HOUSE_ENTITY]);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("02:00, 03:00"), "{error}");
    assert!(!scratch.path("lastprofil.csv").exists());
}

#[test]
fn the_report_compares_the_profile_with_h0_month_by_month() {
    let scratch = Scratch::new("report");
    let db = scratch.household(400, &Outages::none());
    let out = stdout(&scratch.run(&db, &METERS));
    let html = std::fs::read_to_string(scratch.path("lastprofil.html")).expect("the report");

    // The synthetic house knows no seasons, so H0 has it use more in winter, less in summer.
    assert!(out.contains("against H0 at the same "), "{out}");
    assert!(out.contains("most above it in "), "{out}");
    assert!(out.contains("most below it in January by "), "{out}");
    assert!(out.trim_end().ends_with("lastprofil.html"), "{out}");
    assert!(out.contains("wrote lastprofil.html: "), "{out}");

    assert_eq!(out_of_line(&out), [""; 0]);
    assert_eq!(out_of_line(&visible_text(&html)), [""; 0]);

    // The table's months are the CSV's.
    let january: f64 = rows(&scratch.path("lastprofil.csv"))
        .iter()
        .filter(|(hour, _)| hour.starts_with("202001"))
        .filter_map(|(_, value)| *value)
        .sum();
    assert!(
        html.contains(&format!(
            "<tr><th scope=\"row\">January</th><td>{:.0} kWh</td>",
            january / 1_000.0
        )),
        "{january} Wh in January"
    );
    assert!(html.contains("<h2>History</h2>"));
    assert!(html.contains("2024-01-01 to 2025-02-03"));
}

#[test]
fn a_house_that_used_nothing_cannot_be_compared() {
    let scratch = Scratch::new("nothing");
    let db = scratch.household(10, &Outages::none());
    let conn = Connection::open(&db).unwrap();
    conn.execute("UPDATE statistics SET mean = 0", []).unwrap();
    drop(conn);
    let output = scratch.run(&db, &["--consumption-entity", HOUSE_ENTITY]);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("used nothing"), "{error}");
}

#[test]
fn a_wrong_sensor_is_explained_before_anything_is_written() {
    let scratch = Scratch::new("wrong");
    let db = scratch.household(10, &Outages::none());
    let output = scratch.run(&db, &["--import-entity", "sensor.grid_import"]);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains(IMPORT_ENTITY),
        "suggests the sensor: {error}"
    );
    assert!(!scratch.path("lastprofil.csv").exists());
}

#[test]
fn meters_that_never_recorded_the_same_hour_are_an_error() {
    let scratch = Scratch::new("apart");
    let db = scratch.household(10, &Outages::none());
    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "DELETE FROM statistics WHERE start_ts < ?1 AND metadata_id = \
         (SELECT id FROM statistics_meta WHERE statistic_id = ?2)",
        rusqlite::params![ts("2024-01-06 00:00:00") as f64, EXPORT_ENTITY],
    )
    .unwrap();
    conn.execute(
        "DELETE FROM statistics WHERE start_ts >= ?1 AND metadata_id = \
         (SELECT id FROM statistics_meta WHERE statistic_id = ?2)",
        rusqlite::params![ts("2024-01-06 00:00:00") as f64, IMPORT_ENTITY],
    )
    .unwrap();
    drop(conn);
    let output = scratch.run(&db, &METERS);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("never recorded the same hour"), "{error}");
}

#[test]
fn a_balance_below_zero_is_pointed_out() {
    let scratch = Scratch::new("swapped");
    let db = scratch.household(30, &Outages::none());
    let swapped = [
        "--import-entity",
        EXPORT_ENTITY,
        "--solar-entity",
        INVERTER_ENTITY,
        "--export-entity",
        IMPORT_ENTITY,
    ];
    let out = stdout(&scratch.run(&db, &swapped));
    assert!(out.contains("below zero"), "{out}");
}
