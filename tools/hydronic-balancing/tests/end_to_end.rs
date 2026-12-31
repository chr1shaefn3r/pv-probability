//! The whole pipeline, from a synthetic Home Assistant recorder database to the HTML
//! report: the demo house's balancing of January and February 2025, read run by run.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use chrono::NaiveDate;
use rusqlite::Connection;

use ha_rooms::rooms::Heating;
use ha_rooms::rooms::House;
use ha_testdb::names::{out_of_line, visible_text};
use ha_testdb::{
    self as testdb, BALANCING, Flavour, OUTSIDE_ENTITY, Outages, ROOMS, UNDERFLOOR, ValveSetting,
    ts,
};

use hydronic_balancing::runs::Runs;
use hydronic_balancing::valves::{Setting, Valve};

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
    // The kitchen and the bathroom are heated from the floor.
    let floors: Vec<bool> = house
        .rooms()
        .map(|(_, room)| room.heating == Heating::Underfloor)
        .collect();
    assert_eq!(floors, UNDERFLOOR);
    let Runs { runs, valve } =
        Runs::read(&manifest("runs.example.toml"), &house).expect("the example parses");
    assert_eq!(valve, Valve::RaN15);
    assert_eq!(runs.len(), BALANCING.len());
    let date = |text: &str| NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap();
    for (run, demo) in runs.iter().zip(&BALANCING) {
        assert_eq!(run.first_day, date(demo.first_day), "run {}", run.number);
        assert_eq!(run.last_day, demo.last_day.map(date), "run {}", run.number);
        assert_eq!(run.heizkurve.neigung, demo.neigung, "run {}", run.number);
        assert_eq!(run.heizkurve.niveau, demo.niveau, "run {}", run.number);
        assert_eq!(run.heizkurve.raumsoll, 20.0);
        // Every valve and floor loop where the demo house had it.
        let settings: Vec<Option<Setting>> = demo
            .settings
            .iter()
            .map(|setting| {
                Some(match setting {
                    ValveSetting::Preset(presetting) => Setting::Preset(*presetting),
                    ValveSetting::Open => Setting::Open,
                    ValveSetting::Flow(flow) => Setting::Flow(*flow),
                })
            })
            .collect();
        assert_eq!(run.settings, settings, "run {}", run.number);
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
    let rooms = manifest("../heating-energy/rooms.example.toml");
    hydronic_balancing_of(&rooms, db, runs, out, extra)
}

/// The same for the house in the rooms file `rooms`.
fn hydronic_balancing_of(
    rooms: &Path,
    db: &Path,
    runs: &Path,
    out: &Path,
    extra: &[&str],
) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hydronic-balancing"))
        .arg("--db")
        .arg(db)
        .args(["--outside-entity", OUTSIDE_ENTITY, "--tz", "Europe/Berlin"])
        .arg("--rooms")
        .arg(rooms)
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

#[test]
fn the_demo_balancing_reads_run_by_run_as_its_log_says() {
    let scratch = Scratch::new("demo");
    let db = scratch.path("ha.db");
    demo_database(&db);
    let out = scratch.path("report.html");
    let stdout = succeeded(&hydronic_balancing(
        &db,
        &manifest("runs.example.toml"),
        &out,
        &[],
    ));
    assert!(stdout.contains("5 runs, 5 read"), "{stdout}");

    // Everything open on the curve as found: far too warm, the bedroom most of all, the
    // kitchen's floor too; the office the coldest radiator room, which the curve follows.
    // The valves' first settings are guesses that fall short.
    // What a run says to do next, on the line below it; how far its rooms had come follows.
    let next = |run: &str| -> String {
        let mut lines = stdout.lines().skip_while(|line| !line.starts_with(run));
        lines.next();
        lines
            .next()
            .filter(|line| line.starts_with("  ") && !line.starts_with("  how far"))
            .unwrap_or_default()
            .to_string()
    };
    let come = |run: &str| -> String {
        stdout
            .lines()
            .skip_while(|line| !line.starts_with(run))
            .skip(1)
            .take_while(|line| line.starts_with("  "))
            .find(|line| line.starts_with("  how far the rooms had come: "))
            .unwrap_or_default()
            .to_string()
    };
    assert_eq!(
        next("run 1 "),
        "  set for the next run: Bedroom N to 4.5, Living room N to 5.5 and Kitchen 2.0 to 1.5 \
         l/min"
    );
    let run = line(&stdout, "run 1 ");
    assert!(
        run.contains(
            ": read over 3 days at -0.5 °C outside - spread 2.2 K: throttle Bedroom, Living \
             room and Kitchen"
        ),
        "{run}"
    );
    assert_eq!(
        come("run 1 "),
        "  how far the rooms had come: Living room 98%, Kitchen 92%, Office 98%, Bedroom 99%, \
         Bathroom 91% - every room within 0.4 K"
    );
    assert!(run.contains("Office coldest radiator room"), "{run}");
    assert!(run.contains("Niveau 0 to -4"), "{run}");
    // What setting the curve for the office costs: more supply than the living room needs.
    assert!(
        run.contains("(Office needs 2.1 K more supply than Living room would)"),
        "{run}"
    );
    // The curve lowered as it said: it fits. The kitchen's loop landed; the two radiators
    // fell short, and how far they moved says how far to go. Its last five days agree, and
    // it is read over all of them.
    let run = line(&stdout, "run 2 ");
    assert!(
        run.contains(
            ": read over 5 days at 0.1 °C outside - spread 1.2 K: throttle Bedroom and Living \
             room;"
        ),
        "{run}"
    );
    assert!(run.contains("the curve fits"), "{run}");
    assert_eq!(
        next("run 2 "),
        "  set for the next run: Bedroom 4.5 to 3.5 and Living room 5.5 to 4"
    );
    // Those two throttled further: balanced.
    let run = line(&stdout, "run 3 ");
    assert!(run.contains(": balanced;"), "{run}");
    assert!(run.contains("the curve fits"), "{run}");
    assert_eq!(next("run 3 "), "");
    // The same on mild days: the curve too steep, so too little in the mild. The spread
    // shifts with the weather, so the valves stay.
    let run = line(&stdout, "run 4 ");
    assert!(run.contains("Niveau -4 to -2"), "{run}");
    assert_eq!(
        next("run 4 "),
        "  a mild run: set the valves by a run below 5 °C"
    );
    // The runs together ask for a flatter curve, which the last run is on, three days in:
    // read like any other, the bedroom - its valve and target just turned down - still
    // cooling, and the bathroom's floor a little.
    let run = line(&stdout, "run 5 ");
    assert!(run.contains("read over 3 days at 3 °C outside"), "{run}");
    assert!(run.contains("throttle Bedroom"), "{run}");
    assert!(next("run 5 ").starts_with("  set for the next run: Bedroom 2 to"));
    assert_eq!(
        come("run 5 "),
        "  how far the rooms had come: Living room 100%, Kitchen 100%, Office 100%, Bedroom \
         53%, Bathroom 27% - all within 0.4 K but Bedroom (1.2 K)"
    );
    let curve = line(&stdout, "heizkurve: ");
    assert!(
        curve.contains("runs 1, 2, 3, 4 and 5") && curve.contains("Neigung 1.1, Niveau +2"),
        "{curve}"
    );
    assert!(stdout.trim_end().ends_with("report.html"), "{stdout}");

    let html = std::fs::read_to_string(&out).unwrap();
    for expected in [
        "<svg class=\"deviation-chart\"",
        "<svg class=\"curve-chart\"",
        "<h3>How far the rooms had come</h3>",
        "<strong>Bedroom</strong> <span>53% of the way</span> · <span>-0.6 K to go</span> · <span \
         class=\"strayed\">1.2 K apart, not within 0.4 K</span>",
        "<strong>Bathroom</strong> <span>27% of the way</span> · <span>-0.3 K to go</span> · \
         <span>within 0.4 K</span>",
        "Read over</dt><dd>26 to 28 February 2025, its last three days",
        "A mild run",
        "Before every run",
        "Five days at least, better a week",
        "No night setback",
        "every thermostat head off",
        "Every floor loop open",
        "Ground floor · underfloor",
        "heated from the floor on the same curve as the radiators",
        "Living room 5.5 (was N) · Kitchen 1.5 l/min (was 2.0 l/min)",
        "<h4>Set for the next run</h4>",
        "<strong>Bedroom</strong>: valve from N to <strong>4.5</strong> - about",
        "<strong>Kitchen</strong>: loop from 2.0 to <strong>1.5 l/min</strong>",
        "Bedroom, Living room and Kitchen are first guesses",
        "Bedroom and Living room from runs 1 and 2",
        "throttle first → 3.5",
    ] {
        assert!(html.contains(expected), "{expected}");
    }
    assert_eq!(html.matches("class=\"panel run\"").count(), 5);
    assert!(
        !html.contains("History"),
        "a run with data missing is refused instead"
    );
    assert_eq!(html.matches("<svg class=\"curve-chart\"").count(), 1);
    assert_eq!(
        html.matches("<svg class=\"settling-chart\"").count(),
        25,
        "every room of every run"
    );
    assert!(!html.contains("class=\"chip"), "a run read needs no chip");
    assert_eq!(out_of_line(&stdout), [""; 0]);
    assert_eq!(out_of_line(&visible_text(&html)), [""; 0]);
    let example = std::fs::read_to_string(manifest("runs.example.toml")).unwrap();
    assert_eq!(out_of_line(&example), [""; 0]);

    // Read a day into the first run, the report is waiting for it, and the later runs are
    // left out.
    let early = scratch.path("early.html");
    let stdout = succeeded(&hydronic_balancing(
        &db,
        &manifest("runs.example.toml"),
        &early,
        &["--to", "2025-01-09"],
    ));
    assert!(stdout.contains("1 run, 1 read"), "{stdout}");
    // Four days into the first run, every room still warming: read like any other, with how
    // far its rooms had come.
    let run = line(&stdout, "run 1 ");
    assert!(run.contains("read over 3 days"), "{run}");
    assert!(run.contains("throttle Bedroom and Living room"), "{run}");
    assert!(
        stdout.contains("Kitchen 25%") && stdout.contains("- no room within 0.4 K"),
        "{stdout}"
    );
    assert!(
        stdout.contains("note: runs 2, 3, 4 and 5 lie outside --from and --to"),
        "{stdout}"
    );
    let html = std::fs::read_to_string(&early).unwrap();
    assert!(html.contains("<strong>Kitchen</strong> <span>25% of the way</span> · <span>+3.1 K"));

    // The office listed as undersupplied: the living room sets the curve, which comes down
    // further, and the office is named as short of its target.
    let listed = scratch.path("listed.toml");
    let example = std::fs::read_to_string(manifest("runs.example.toml")).unwrap();
    std::fs::write(&listed, format!("undersupplied = [\"Office\"]\n{example}")).unwrap();
    let out = scratch.path("listed.html");
    let stdout = succeeded(&hydronic_balancing(&db, &listed, &out, &[]));
    let run = line(&stdout, "run 1 ");
    assert!(
        run.contains("Office 1.3 K short (undersupplied)")
            && run.contains("Living room coldest radiator room the curve is set for")
            && run.contains("Niveau 0 to -7"),
        "{run}"
    );
    let html = std::fs::read_to_string(&out).unwrap();
    assert!(
        html.contains("Office is listed as undersupplied: the curve is set for the other rooms")
    );
    assert!(html.contains("short: undersupplied"));

    // Data missing: the kitchen's thermometer silent for a day of run 3, and run 5 written
    // down as ended on a day after the database does. Neither run is read; the report is
    // written all the same, and the tool says so and fails.
    let conn = Connection::open(&db).unwrap();
    let kitchen: i64 = conn
        .query_row(
            "SELECT id FROM statistics_meta WHERE statistic_id = 'sensor.kitchen_temperature'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    conn.execute(
        "DELETE FROM statistics WHERE metadata_id = ?1 AND start_ts >= ?2 AND start_ts < ?3",
        rusqlite::params![
            kitchen,
            ts("2025-01-26 23:00:00"),
            ts("2025-01-27 23:00:00")
        ],
    )
    .unwrap();
    drop(conn);
    let closed = scratch.path("closed.toml");
    std::fs::write(
        &closed,
        example.replace(
            "first_day = 2025-02-26\n",
            "first_day = 2025-02-26\nlast_day = 2025-03-05\n",
        ),
    )
    .unwrap();
    let out = scratch.path("missing.html");
    let output = hydronic_balancing(&db, &closed, &out, &[]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stdout}{stderr}");
    assert!(
        stderr.contains("error: runs 3 and 5 have data missing and are not read"),
        "{stderr}"
    );
    let run = line(&stdout, "run 3 ");
    assert!(
        run.contains("data missing, not read - 27 Jan: Kitchen covered less than 90% of the day"),
        "{run}"
    );
    let run = line(&stdout, "run 5 ");
    assert!(
        run.contains("the database ends on 28 Feb, before the run's last day, 5 Mar"),
        "{run}"
    );
    assert!(stdout.trim_end().ends_with("missing.html"), "{stdout}");
    let html = std::fs::read_to_string(&out).unwrap();
    assert_eq!(
        html.matches("Data missing: this run is not read").count(),
        2
    );
    assert!(html.contains("Take a fresh copy of the database"));
    // The day is not read, but what the outside thermometer recorded on it is not missing.
    assert_eq!(
        html.matches("<td class=\"missing\">").count(),
        html.matches("<td class=\"missing\">missing</td>").count(),
        "only a value that is missing is marked as missing"
    );
    assert_eq!(out_of_line(&stdout), [""; 0]);
    assert_eq!(out_of_line(&visible_text(&html)), [""; 0]);
}

#[test]
fn what_was_done_to_the_rooms_readings_is_in_the_report_and_said_with_verbose() {
    let scratch = Scratch::new("verbose");
    let db = scratch.path("ha.db");
    demo_database(&db);
    // A second thermometer in the office, silent on 9 and 10 January, and an offset on the
    // bedroom's.
    let conn = Connection::open(&db).unwrap();
    let desk = testdb::insert_statistic_meta(&conn, "sensor.desk_temperature", Some("°C"));
    let start = ts("2025-01-05 23:00:00");
    for hour in (0..54 * 24).filter(|hour| !(3 * 24..5 * 24).contains(hour)) {
        testdb::insert_statistics_row(
            &conn,
            Flavour::Modern,
            "statistics",
            desk,
            start + hour * 3_600,
            Some(20.5),
        );
    }
    let offset = testdb::insert_states_meta(&conn, "number.bedroom_temperature_offset");
    testdb::insert_state(&conn, Flavour::Modern, "", offset, start, "-1");
    drop(conn);
    let example =
        std::fs::read_to_string(manifest("../heating-energy/rooms.example.toml")).unwrap();
    let one = "sensor = \"sensor.office_temperature\"";
    assert!(example.contains(one));
    let rooms = scratch.path("rooms.toml");
    std::fs::write(
        &rooms,
        example.replace(
            one,
            "sensors = [\"sensor.office_temperature\", \"sensor.desk_temperature\"]",
        ),
    )
    .unwrap();
    let out = scratch.path("report.html");
    let run = |extra: &[&str]| {
        let runs = manifest("runs.example.toml");
        let stdout = succeeded(&hydronic_balancing_of(&rooms, &db, &runs, &out, extra));
        (stdout, std::fs::read_to_string(&out).unwrap())
    };

    let (stdout, html) = run(&[]);
    assert!(!stdout.contains("offset"), "{stdout}");
    assert!(!stdout.contains("note:"), "{stdout}");
    assert!(
        html.contains("on the days it covered; on 2 days only some of them did.</p>"),
        "the report says which days rest on fewer thermometers"
    );
    assert!(
        html.contains(
            "<strong>First floor / Bedroom</strong> is read as its thermostat measured rather \
             than as it reported: readings raised by 1 °C"
        ),
        "and what was taken out"
    );

    let (stdout, verbose_html) = run(&["-v"]);
    assert_eq!(verbose_html, html, "the report is the same either way");
    assert!(
        stdout.contains("offset: First floor / Bedroom: readings raised by 1 °C"),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "note: Ground floor / Office: on 2 days only some of its 2 thermometers covered \
             enough of the day; they are the mean of those that did"
        ),
        "{stdout}"
    );
}

#[test]
fn a_broken_runs_file_is_reported_before_anything_is_read() {
    let scratch = Scratch::new("broken");
    let db = scratch.path("ha.db");
    Connection::open(&db)
        .map(|conn| testdb::create_schema(&conn, Flavour::Modern))
        .unwrap();
    let runs = scratch.path("runs.toml");
    std::fs::write(
        &runs,
        "[targets]\ndefault = 20\nAttic = 18\n\n[[run]]\nfirst_day = 2025-01-06\n\
         heizkurve = { neigung = 1.4, niveau = 0 }\n",
    )
    .unwrap();
    let output = hydronic_balancing(&db, &runs, &scratch.path("report.html"), &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("runs.toml"), "{stderr}");
    assert!(stderr.contains("Attic"), "{stderr}");
}
