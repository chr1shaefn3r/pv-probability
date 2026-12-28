//! Write a synthetic Home Assistant recorder database, so the tool can be tried out
//! without touching a real instance.
//!
//! ```text
//! cargo run --release --example demo_database -- demo.db 730 dense
//! cargo run --release --example demo_database -- demo.db 200 spotty
//! cargo run --release --bin pv-probability -- --db demo.db --entity sensor.solar_power \
//!     --tz Europe/Berlin
//! cargo run --release --bin energy-storage-payback-period -- --db demo.db \
//!     --import-entity sensor.grid_import_power --export-entity sensor.grid_export_power
//! cargo run --release --bin heating-energy -- --db demo.db \
//!     --outside-entity sensor.outdoor_temperature --rooms tools/heating-energy/rooms.example.toml
//! cargo run --release --bin lastprofil -- --db demo.db \
//!     --consumption-entity sensor.house_power
//! ```
//!
//! The days start on 1 January 2023. Two years of them, 730, are what the READMEs' figures
//! are drawn from; 790 add the hydronic balancing of January and February 2025:
//!
//! ```text
//! cargo run --release --example demo_database -- demo.db 790 dense
//! cargo run --release --bin hydronic-balancing -- --db demo.db \
//!     --outside-entity sensor.outdoor_temperature \
//!     --rooms tools/heating-energy/rooms.example.toml \
//!     --runs tools/hydronic-balancing/runs.example.toml
//! ```

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use rusqlite::Connection;

use ha_testdb::{self as testdb, ENTITY};

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let path = PathBuf::from(args.next().unwrap_or_else(|| "demo.db".to_string()));
    let days: i64 = args
        .next()
        .unwrap_or_else(|| "730".to_string())
        .parse()
        .context("the second argument is the number of days to generate")?;

    let outages = match args.next().as_deref().unwrap_or("dense") {
        "dense" => testdb::Outages::none(),
        "spotty" => testdb::Outages::spotty(days),
        other => bail!("the third argument is `dense` or `spotty`, not {other:?}"),
    };

    if path.exists() {
        std::fs::remove_file(&path)
            .with_context(|| format!("failed to replace {}", path.display()))?;
    }
    let conn =
        Connection::open(&path).with_context(|| format!("failed to create {}", path.display()))?;
    testdb::create_schema(&conn, testdb::Flavour::Modern);
    let start = testdb::ts("2023-01-01 00:00:00");
    testdb::insert_synthetic_history(&conn, start, days, 0xC0FFEE, &outages);
    // A real integration exposes both, and picking the wrong one is the easiest mistake
    // to make, so the demo database offers the same trap.
    testdb::insert_synthetic_energy_counter(
        &conn,
        "sensor.solar_energy",
        start,
        days,
        0xC0FFEE,
        &outages,
    );

    // The grid meter the payback tool reads: a household's consumption against the same array.
    testdb::insert_synthetic_grid_power(&conn, start, days, 0xC0FFEE, &outages);

    // The whole house behind that meter, for the Lastprofil tool.
    testdb::insert_synthetic_house_power(&conn, start, days, 0xC0FFEE, &outages);

    // The thermometers the heating tool reads: one outside, one per room.
    testdb::insert_synthetic_temperatures(&conn, start, days, 0xC0FFEE, &outages);

    println!(
        "wrote {} with {} of {days} days of hourly statistics for {ENTITY}, \
         {} and {} (and a cumulative sensor.solar_energy counter beside them), \
         for the house behind them, {}, and for {} and {} room thermometers",
        path.display(),
        outages.covered_days(days),
        testdb::IMPORT_ENTITY,
        testdb::EXPORT_ENTITY,
        testdb::HOUSE_ENTITY,
        testdb::OUTSIDE_ENTITY,
        testdb::ROOMS.len()
    );
    Ok(())
}
