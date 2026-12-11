//! Loading a thermometer, and a room's with its thermostat's offset taken back out.

use anyhow::Result;
use rusqlite::Connection;

use ha_recorder::source::{self, LoadedSamples};
use ha_recorder::{Quantity, RecorderArgs, RecorderConfig};

use crate::offset::{self, Finding};

/// Load one thermometer from `conn` in °C, explaining an empty result: which entities the
/// database does hold, or that the one given measures something else.
pub fn load_thermometer(
    conn: &Connection,
    recorder: &RecorderArgs,
    config: &RecorderConfig,
    entity: &str,
) -> Result<LoadedSamples> {
    // Temperatures below zero are the whole point in winter: never clamp them.
    let options = recorder.load_options(entity, Quantity::Temperature, config, false);
    let loaded = source::load(conn, &options)?;
    if loaded.samples.is_empty() {
        return Err(source::explain_no_samples(
            conn, &options, &loaded, config.tz,
        ));
    }
    Ok(loaded)
}

/// Load one thermometer on a read-only connection of its own.
pub fn read_thermometer(
    recorder: &RecorderArgs,
    config: &RecorderConfig,
    entity: &str,
) -> Result<LoadedSamples> {
    let conn = source::open_database(&recorder.db)?;
    load_thermometer(&conn, recorder, config, entity)
}

/// Load a room's thermometer on a connection of its own, and take its thermostat's offset
/// back out if it has one: what became of it is the [`Finding`].
pub fn read_room_thermometer(
    recorder: &RecorderArgs,
    config: &RecorderConfig,
    sensor: &str,
) -> Result<(LoadedSamples, Option<Finding>)> {
    let conn = source::open_database(&recorder.db)?;
    let mut loaded = load_thermometer(&conn, recorder, config, sensor)?;
    let finding = offset::resolve(&conn, sensor, &mut loaded)?;
    Ok((loaded, finding))
}
