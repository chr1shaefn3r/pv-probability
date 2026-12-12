//! The whole pipeline, from a synthetic Home Assistant recorder database to the HTML
//! report: the demo house's balancing of January and February 2025, read run by run.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use chrono::NaiveDate;
use rusqlite::Connection;

use ha_rooms::rooms::Heating;
use ha_rooms::rooms::House;
use ha_testdb::{
    self as testdb, BALANCING, Flavour, OUTSIDE_ENTITY, Outages, ROOMS, UNDERFLOOR, ts,
};

use hydronic_balancing::runs::Runs;

fn manifest(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(file)
}

/// The demo house as heating-energy's example rooms file describes it.
fn house() -> House {
    House::read(&manifest("../heating-energy/rooms.example.toml")).expect("the example parses")
}

#[test]
fn the_example_runs_file_matches_the_demo_database() {
    let house = house();
    // The kitchen and the bathroom are heated from the floor, on a mixer circuit.
    let floors: Vec<bool> = house
        .rooms()
        .map(|(_, room)| room.heating == Heating::Underfloor)
        .collect();
    assert_eq!(floors, UNDERFLOOR);
    let file = Runs::read(&manifest("balancing.example.toml"), &house).expect("the example parses");
    let names: Vec<&str> = file
        .circuits
        .iter()
        .map(|circuit| circuit.name.as_str())
        .collect();
    assert_eq!(names, ["Radiators", "Underfloor"]);
    for (circuit, floor) in file.circuits.iter().zip([false, true]) {
        assert!(
            circuit.rooms.iter().all(|room| UNDERFLOOR[*room] == floor),
            "{}",
            circuit.name
        );
    }
    let runs = file.runs;
    assert_eq!(runs.len(), BALANCING.len());
    let date = |text: &str| NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap();
    for (run, demo) in runs.iter().zip(&BALANCING) {
        assert_eq!(run.first_day, date(demo.first_day), "run {}", run.number);
        assert_eq!(run.last_day, demo.last_day.map(date), "run {}", run.number);
        for (curve, (neigung, niveau)) in run.heizkurven.iter().zip([demo.radiators, demo.floors]) {
            assert_eq!(
                (curve.neigung, curve.niveau),
                (neigung, niveau),
                "run {}",
                run.number
            );
            assert_eq!(curve.raumsoll, 20.0);
        }
    }
    // The targets are what the demo house is heated to, but for the last run's bedroom.
    let setpoints: Vec<f64> = ROOMS.iter().map(|room| room.3).collect();
    for run in &runs[..4] {
        assert_eq!(run.targets, setpoints, "run {}", run.number);
    }
    assert_eq!(runs[4].targets[3], 17.0);
}

// --- the binary itself -------------------------------------------------------------

/// A scratch directory for one test, removed again when it ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("hydronic-balancing-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self, file: &str) -> PathBuf {
        self.0.join(file)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The demo database's thermometers, as `demo_database -- demo.db 790 dense` writes them.
fn demo_database(path: &Path) {
    let conn = Connection::open(path).unwrap();
    testdb::create_schema(&conn, Flavour::Modern);
    testdb::insert_synthetic_temperatures(
        &conn,
        ts("2023-01-01 00:00:00"),
        790,
        0xC0FFEE,
        &Outages::none(),
    );
}

fn hydronic_balancing(db: &Path, runs: &Path, out: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hydronic-balancing"))
        .arg("--db")
        .arg(db)
        .args(["--outside-entity", OUTSIDE_ENTITY, "--tz", "Europe/Berlin"])
        .arg("--rooms")
        .arg(manifest("../heating-energy/rooms.example.toml"))
        .arg("--runs")
        .arg(runs)
        .arg("-o")
        .arg(out)
        .args(extra)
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

/// The line the console gives a run.
fn line<'a>(stdout: &'a str, run: &str) -> &'a str {
    stdout
        .lines()
        .find(|line| line.starts_with(run))
        .unwrap_or_else(|| panic!("no line for {run}: {stdout}"))
}

/// The line the console gives one circuit of a run, below the run's own.
fn circuit<'a>(stdout: &'a str, run: &str, circuit: &str) -> &'a str {
    stdout
        .lines()
        .skip_while(|line| !line.starts_with(run))
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .find(|line| line.starts_with(&format!("  {circuit}: ")))
        .unwrap_or_else(|| panic!("no line for {circuit} in {run}: {stdout}"))
}

#[test]
fn the_demo_balancing_reads_run_by_run_as_its_log_says() {
    let scratch = Scratch::new("demo");
    let db = scratch.path("ha.db");
    demo_database(&db);
    let out = scratch.path("report.html");
    let stdout = succeeded(&hydronic_balancing(
        &db,
        &manifest("balancing.example.toml"),
        &out,
        &[],
    ));
    assert!(stdout.contains("5 runs, 4 settled"), "{stdout}");

    // Everything open on the curves as found: far too warm, the bedroom most of all; the
    // office the radiators' coldest, the bathroom the floors'.
    let radiators = circuit(&stdout, "run 1 ", "Radiators");
    assert!(
        radiators.contains("throttle Bedroom and Living room"),
        "{radiators}"
    );
    assert!(radiators.contains("Office coldest"), "{radiators}");
    assert!(radiators.contains("Niveau 0 to -4"), "{radiators}");
    let floors = circuit(&stdout, "run 1 ", "Underfloor");
    assert!(floors.contains("throttle Kitchen"), "{floors}");
    assert!(floors.contains("Bathroom coldest"), "{floors}");
    assert!(floors.contains("Niveau 0 to -2"), "{floors}");
    // Both curves lowered as they said: they fit; two radiator rooms still a little warm.
    let radiators = circuit(&stdout, "run 2 ", "Radiators");
    assert!(
        radiators.contains("throttle Living room and Bedroom"),
        "{radiators}"
    );
    assert!(radiators.contains("the curve fits"), "{radiators}");
    let floors = circuit(&stdout, "run 2 ", "Underfloor");
    assert!(
        floors.contains(": balanced;") && floors.contains("the curve fits"),
        "{floors}"
    );
    // Those two throttled further: balanced.
    for name in ["Radiators", "Underfloor"] {
        let run = circuit(&stdout, "run 3 ", name);
        assert!(
            run.contains(": balanced;") && run.contains("the curve fits"),
            "{run}"
        );
    }
    // The same on mild days: both curves too steep, so too little in the mild.
    assert!(circuit(&stdout, "run 4 ", "Radiators").contains("Niveau -4 to -2"));
    assert!(circuit(&stdout, "run 4 ", "Underfloor").contains("Niveau -2 to 0"));
    // The runs together ask for flatter curves, which the last run is on, still settling.
    let run = line(&stdout, "run 5 ");
    assert!(run.contains("not settled yet - Bedroom"), "{run}");
    let curve = line(&stdout, "heizkurve Radiators: ");
    assert!(
        curve.contains("runs 1, 2, 3 and 4") && curve.contains("Neigung 1.1, Niveau +2"),
        "{curve}"
    );
    let curve = line(&stdout, "heizkurve Underfloor: ");
    assert!(curve.contains("Neigung 0.4, Niveau +4"), "{curve}");
    assert!(stdout.trim_end().ends_with("report.html"), "{stdout}");

    let html = std::fs::read_to_string(&out).unwrap();
    for expected in [
        "<svg class=\"deviation-chart\"",
        "<svg class=\"curve-chart\"",
        "Not settled yet",
        "A mild run",
        "Before every run",
        "No night setback",
        "every thermostat head off",
        "Every floor loop open",
        "A week with floors heated",
        "Heizkurve · Underfloor",
        "Ground floor · underfloor",
        "a heated floor gives off heat",
    ] {
        assert!(html.contains(expected), "{expected}");
    }
    assert_eq!(html.matches("class=\"panel run\"").count(), 5);
    assert_eq!(html.matches("<svg class=\"curve-chart\"").count(), 2);

    // Read a day into the first run, the report is waiting for it, and the later runs are
    // left out.
    let early = scratch.path("early.html");
    let stdout = succeeded(&hydronic_balancing(
        &db,
        &manifest("balancing.example.toml"),
        &early,
        &["--to", "2025-01-09"],
    ));
    assert!(stdout.contains("1 run, 0 settled"), "{stdout}");
    let run = line(&stdout, "run 1 ");
    assert!(run.contains("not settled yet"), "{run}");
    assert!(
        stdout.contains("note: runs 2, 3, 4 and 5 lie outside --from and --to"),
        "{stdout}"
    );
    let html = std::fs::read_to_string(&early).unwrap();
    assert!(html.contains("Keep the conditions and read again tomorrow"));
    assert!(html.contains("No run has settled yet"));

    // Read as one circuit - the floors fed from the radiators' - the curve follows the
    // radiator rooms, and the bathroom's floor, colder than the office, is opened at its
    // loop rather than the curve raised for it.
    let one = scratch.path("one-circuit.toml");
    std::fs::write(
        &one,
        "[targets]\ndefault = 20\n\"Living room\" = 21\nOffice = 20.5\nBedroom = 18.5\n\
         Bathroom = 22\n\n[[run]]\nfirst_day = 2025-01-06\nlast_day = 2025-01-12\n\
         heizkurve = { neigung = 1.4, niveau = 0 }\n",
    )
    .unwrap();
    let mixed = scratch.path("mixed.html");
    let stdout = succeeded(&hydronic_balancing(&db, &one, &mixed, &[]));
    let run = line(&stdout, "run 1 ");
    assert!(
        run.contains("open the floor loop of Bathroom")
            && run.contains("Office coldest radiator room against its target"),
        "{run}"
    );
    let html = std::fs::read_to_string(&mixed).unwrap();
    assert!(html.contains("heated from the floor on the same circuit as the radiators"));
    assert!(!html.contains("Heizkurve · "), "one circuit, unnamed");
}

#[test]
fn a_broken_runs_file_is_reported_before_anything_is_read() {
    let scratch = Scratch::new("broken");
    let db = scratch.path("ha.db");
    Connection::open(&db)
        .map(|conn| testdb::create_schema(&conn, Flavour::Modern))
        .unwrap();
    let runs = scratch.path("balancing.toml");
    std::fs::write(
        &runs,
        "[targets]\ndefault = 20\nAttic = 18\n\n[[run]]\nfirst_day = 2025-01-06\n\
         heizkurve = { neigung = 1.4, niveau = 0 }\n",
    )
    .unwrap();
    let output = hydronic_balancing(&db, &runs, &scratch.path("report.html"), &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("balancing.toml"), "{stderr}");
    assert!(stderr.contains("Attic"), "{stderr}");
}
