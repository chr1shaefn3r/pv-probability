//! Reading the raw `states` table.
//!
//! Rows here are written whenever the sensor changes, so they are not evenly spaced.
//! Counting rows would over-weight the volatile parts of the day; instead each reading is
//! weighted by how long it stayed in effect, up to `--max-gap` so that a recorder outage
//! does not get counted as hours of a steady reading.

use anyhow::Result;
use rusqlite::Connection;
use rusqlite::types::Value;

use crate::model::Sample;
use crate::quantity::{Conversion, Quantity};
use crate::source::schema::{
    self, StatesLayout, find_state_metadata_id, not_found_error, states_layout, value_to_f64,
    value_to_timestamp,
};
use crate::source::slices::{self, Slice};
use crate::source::statistics::{Loaded, convert};

/// What to read out of the states table.
#[derive(Debug, Clone)]
pub struct Request<'a> {
    pub entity_id: &'a str,
    pub from: Option<i64>,
    pub to: Option<i64>,
    /// Longest span a single reading may be assumed to remain valid, in seconds.
    pub max_gap: i64,
    /// What the entity should measure; only used to suggest alternatives.
    pub quantity: Quantity,
    /// Explicit scaling. Raw states carry no unit of their own (Home Assistant keeps it in
    /// the attributes), so without this the values are taken as they are.
    pub scale: Option<f64>,
    pub clamp_negative: bool,
    /// Only used to state dates in error messages.
    pub tz: chrono_tz::Tz,
}

/// Whether the raw states table knows this entity at all, in either layout.
pub fn entity_exists(conn: &Connection, entity_id: &str) -> Result<bool> {
    match states_layout(conn) {
        Ok(StatesLayout::MetadataId { .. }) => {
            Ok(find_state_metadata_id(conn, entity_id)?.is_some())
        }
        Ok(StatesLayout::InlineEntityId { .. }) => {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM (SELECT 1 FROM states WHERE entity_id = ?1 LIMIT 1)",
                [entity_id],
                |row| row.get(0),
            )?;
            Ok(count > 0)
        }
        // No states table at all: nothing to fall back to.
        Err(_) => Ok(false),
    }
}

/// Every value an entity's state took that reads as a number, with when it took it, in
/// time order.
///
/// For a setting rather than a measurement - a thermostat's temperature offset - what
/// matters is when it changed and to what, not how long each value was in effect. States
/// that are not a number (`unavailable`, `unknown`) are left out: a setting stays as it was
/// while its device is off the network. So are rows without a time. An entity the table
/// does not know at all is an error naming the ids that come close.
///
/// Raw states are purged after `purge_keep_days` (ten days by default), so this is only
/// the recent past; Home Assistant keeps no long-term statistics for a setting.
pub fn history(conn: &Connection, entity_id: &str) -> Result<Vec<(i64, f64)>> {
    let layout = states_layout(conn)?;
    let time_column = layout.time().name();
    let (key_column, key, meta_table) = match layout {
        StatesLayout::MetadataId { .. } => (
            "metadata_id",
            find_state_metadata_id(conn, entity_id)?.map(Value::Integer),
            "states_meta",
        ),
        StatesLayout::InlineEntityId { .. } => (
            "entity_id",
            entity_exists(conn, entity_id)?.then(|| Value::Text(entity_id.to_string())),
            "states",
        ),
    };
    let Some(key) = key else {
        return Err(not_found_error(
            "entity",
            entity_id,
            &schema::suggest_ids(conn, meta_table, "entity_id", entity_id),
        ));
    };

    let sql = format!(
        "SELECT \"{time_column}\", state FROM states WHERE {key_column} = ?1 \
         ORDER BY \"{time_column}\""
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([key], |row| {
        Ok((row.get::<_, Value>(0)?, row.get::<_, Value>(1)?))
    })?;
    let mut history = Vec::new();
    for row in rows {
        let (raw_time, raw_state) = row?;
        if let (Some(ts), Some(value)) = (value_to_timestamp(&raw_time), value_to_f64(&raw_state)) {
            history.push((ts, value));
        }
    }
    // Text timestamps sort as text in SQL; the stable sort keeps ties in the order read.
    history.sort_by_key(|(ts, _)| *ts);
    Ok(history)
}

/// The entities of `domain` (`number`, `sensor`, ...) the states table knows whose id
/// contains any of `words`, in id order.
pub fn entities_matching(conn: &Connection, domain: &str, words: &[&str]) -> Result<Vec<String>> {
    let (table, distinct) = match states_layout(conn) {
        Ok(StatesLayout::MetadataId { .. }) => ("states_meta", ""),
        Ok(StatesLayout::InlineEntityId { .. }) => ("states", "DISTINCT "),
        Err(_) => return Ok(Vec::new()),
    };
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let mut params = vec![format!("{domain}.%")];
    let mut alternatives = Vec::with_capacity(words.len());
    for word in words {
        params.push(format!("%{word}%"));
        alternatives.push(format!("entity_id LIKE ?{}", params.len()));
    }
    let sql = format!(
        "SELECT {distinct}entity_id FROM {table} WHERE entity_id LIKE ?1 AND ({}) \
         ORDER BY entity_id",
        alternatives.join(" OR ")
    );
    let mut stmt = conn.prepare(&sql)?;
    let ids = stmt
        .query_map(rusqlite::params_from_iter(params), |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(ids)
}

/// How far apart raw states are guessed to be, in seconds, to decide how many slices a
/// read is worth. They arrive whenever the value changes - every few seconds for a busy
/// power sensor, every few minutes for a thermometer - and guessing on the busy side
/// costs no more than a spare connection or two.
const STATE_SPACING_GUESS: i64 = 30;

/// Load raw states as time-weighted samples.
///
/// The readings of a long history are fetched in time slices, each on a connection of its
/// own, in parallel; the samples are then built from all of them in order, because a
/// reading holds until the next one, which may sit in the next slice.
pub fn load(conn: &Connection, request: &Request<'_>) -> Result<Loaded> {
    let layout = states_layout(conn)?;
    let time = layout.time();
    let time_column = time.name();

    let (key_column, key) = match layout {
        StatesLayout::MetadataId { .. } => {
            let metadata_id =
                find_state_metadata_id(conn, request.entity_id)?.ok_or_else(|| {
                    anyhow::anyhow!(
                        "{}{}",
                        not_found_error(
                            "entity",
                            request.entity_id,
                            &schema::suggest_ids(
                                conn,
                                "states_meta",
                                "entity_id",
                                request.entity_id
                            ),
                        ),
                        crate::source::catalog::suggest_block(
                            conn,
                            request.entity_id,
                            request.quantity,
                            request.tz
                        )
                    )
                })?;
            ("metadata_id", Value::Integer(metadata_id))
        }
        StatesLayout::InlineEntityId { .. } => {
            ("entity_id", Value::Text(request.entity_id.to_string()))
        }
    };

    // Every reading is read, whatever the window: the one before it says what held when
    // the window opened. Text timestamps cannot be compared in SQL, so a legacy table is
    // read in one query.
    let window = Slice::window(None, None);
    let bounds = if time.supports_range_pushdown() {
        slices::time_bounds(conn, "states", key_column, &key, time_column, window)?
    } else {
        None
    };
    let slices = match bounds {
        Some((first, last)) => slices::plan(
            window,
            first,
            last,
            (last - first) / STATE_SPACING_GUESS + 1,
            rayon::current_num_threads(),
        ),
        None => vec![window],
    };

    let conversion = request
        .scale
        .map_or(Conversion::IDENTITY, Conversion::factor);
    let parts = slices::read_all(conn, &slices, |conn, slice| {
        let mut params = vec![key.clone()];
        let condition = slice.condition(time_column, &mut params);
        let sql = format!(
            "SELECT \"{time_column}\", state FROM states WHERE {key_column} = ?1{condition} \
             ORDER BY \"{time_column}\""
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| {
            Ok((row.get::<_, Value>(0)?, row.get::<_, Value>(1)?))
        })?;

        let mut readings: Vec<(i64, Option<f64>)> = Vec::new();
        let mut row_count = 0usize;
        for row in rows {
            let (raw_time, raw_state) = row?;
            row_count += 1;
            let Some(ts) = value_to_timestamp(&raw_time) else {
                continue;
            };
            // `unknown`, `unavailable` and friends keep their timestamp: they end the
            // previous reading without contributing one of their own.
            let value = value_to_f64(&raw_state)
                .map(|value| convert(value, conversion, request.clamp_negative));
            readings.push((ts, value));
        }
        Ok((readings, row_count))
    })?;

    let row_count: usize = parts.iter().map(|(_, rows)| rows).sum();
    let mut readings = Vec::with_capacity(parts.iter().map(|(readings, _)| readings.len()).sum());
    for (part, _) in parts {
        readings.extend(part);
    }

    if readings.is_empty() && row_count == 0 {
        // The entity resolved but has no rows at all; let the caller report that.
        return Ok(Loaded {
            samples: Vec::new(),
            unit: None,
            conversion,
            rows: 0,
        });
    }

    readings.sort_by_key(|(ts, _)| *ts);
    let samples = samples_from_readings(&readings, request.max_gap)
        .into_iter()
        .filter_map(|sample| sample.clipped(request.from, request.to))
        .collect();

    Ok(Loaded {
        samples,
        unit: None,
        conversion,
        rows: row_count,
    })
}

/// Turn timestamped readings into samples that each cover the time until the next
/// reading, capped at `max_gap` seconds.
///
/// Readings whose value is `None` (`unavailable`, `unknown`, non-numeric text) terminate
/// the previous sample without starting one of their own.
pub fn samples_from_readings(readings: &[(i64, Option<f64>)], max_gap: i64) -> Vec<Sample> {
    let max_gap = max_gap.max(0);
    let mut samples = Vec::with_capacity(readings.len());
    for (index, (start, value)) in readings.iter().enumerate() {
        let Some(value) = value else {
            continue;
        };
        let horizon = start.saturating_add(max_gap);
        let end = match readings.get(index + 1) {
            Some((next, _)) => (*next).min(horizon),
            // The last reading is only assumed to hold for one more max gap.
            None => horizon,
        };
        if end > *start {
            samples.push(Sample::new(*start, end, *value));
        }
    }
    samples
}

#[cfg(test)]
mod tests {
    use super::*;
    use ha_testdb::{self as testdb, ENTITY, Flavour, ts};

    fn request<'a>(entity_id: &'a str) -> Request<'a> {
        Request {
            entity_id,
            from: None,
            to: None,
            max_gap: 900,
            quantity: Quantity::Power,
            scale: None,
            clamp_negative: true,
            tz: chrono_tz::Tz::UTC,
        }
    }

    #[test]
    fn weights_readings_by_how_long_they_were_in_effect() {
        let readings = vec![(0, Some(100.0)), (600, Some(200.0)), (1_200, Some(300.0))];
        let samples = samples_from_readings(&readings, 900);
        assert_eq!(samples.len(), 3);
        assert_eq!(samples[0], Sample::new(0, 600, 100.0));
        assert_eq!(samples[1], Sample::new(600, 1_200, 200.0));
        // The final reading is only carried forward by one max gap.
        assert_eq!(samples[2], Sample::new(1_200, 2_100, 300.0));
    }

    #[test]
    fn caps_readings_at_the_max_gap_so_outages_are_not_counted_as_a_steady_reading() {
        // Four hours between readings, but the sensor only vouches for 15 minutes.
        let readings = vec![(0, Some(4_000.0)), (14_400, Some(10.0))];
        let samples = samples_from_readings(&readings, 900);
        assert_eq!(samples[0], Sample::new(0, 900, 4_000.0));
    }

    #[test]
    fn unavailable_readings_end_the_previous_sample() {
        let readings = vec![(0, Some(100.0)), (300, None), (600, Some(200.0))];
        let samples = samples_from_readings(&readings, 900);
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0], Sample::new(0, 300, 100.0));
        assert_eq!(samples[1], Sample::new(600, 1_500, 200.0));
    }

    #[test]
    fn duplicate_timestamps_do_not_create_zero_length_samples() {
        let readings = vec![(0, Some(100.0)), (0, Some(200.0)), (600, Some(300.0))];
        let samples = samples_from_readings(&readings, 900);
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0], Sample::new(0, 600, 200.0));
    }

    #[test]
    fn a_max_gap_of_zero_leaves_no_observation_time_at_all() {
        // Nothing is ever in effect for longer than the max gap, so nothing is observed.
        // The command line rejects this, but the function must not panic on it.
        let readings = vec![(0, Some(100.0)), (600, Some(200.0))];
        assert!(samples_from_readings(&readings, 0).is_empty());
        assert!(samples_from_readings(&readings, -5).is_empty());
    }

    #[test]
    fn reads_raw_states_from_the_modern_schema() {
        let db = testdb::modern_database();
        let loaded = load(&db, &request(ENTITY)).unwrap();

        assert_eq!(loaded.rows, 5);
        // 500 W, 1500 W, unavailable, 2500 W, 0 W => four numeric readings.
        assert_eq!(loaded.samples.len(), 4);
        let base = ts("2024-06-21 09:00:00");
        assert_eq!(loaded.samples[0], Sample::new(base, base + 600, 500.0));
        assert_eq!(
            loaded.samples[1],
            Sample::new(base + 600, base + 1_200, 1_500.0)
        );
        // The `unavailable` row ends the 1500 W reading and contributes nothing itself.
        assert_eq!(
            loaded.samples[2],
            Sample::new(base + 1_800, base + 2_400, 2_500.0)
        );
    }

    #[test]
    fn reads_raw_states_from_the_legacy_schema() {
        let db = testdb::legacy_database();
        let loaded = load(&db, &request(ENTITY)).unwrap();
        assert_eq!(loaded.samples.len(), 4);
        assert_eq!(loaded.samples[0].value, 500.0);
    }

    #[test]
    fn clips_states_to_the_requested_window() {
        let db = testdb::modern_database();
        let base = ts("2024-06-21 09:00:00");
        let mut request = request(ENTITY);
        request.from = Some(base + 300);
        request.to = Some(base + 900);
        let loaded = load(&db, &request).unwrap();

        assert_eq!(loaded.samples.len(), 2);
        assert_eq!(
            loaded.samples[0],
            Sample::new(base + 300, base + 600, 500.0)
        );
        assert_eq!(
            loaded.samples[1],
            Sample::new(base + 600, base + 900, 1_500.0)
        );
    }

    #[test]
    fn scales_and_clamps_state_values() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        testdb::create_schema(&conn, Flavour::Modern);
        let metadata_id = testdb::insert_states_meta(&conn, ENTITY);
        let base = ts("2024-06-21 09:00:00");
        testdb::insert_state(&conn, Flavour::Modern, ENTITY, metadata_id, base, "1.5");
        testdb::insert_state(
            &conn,
            Flavour::Modern,
            ENTITY,
            metadata_id,
            base + 600,
            "-0.2",
        );

        let mut request = request(ENTITY);
        request.scale = Some(1_000.0);
        let loaded = load(&conn, &request).unwrap();
        assert_eq!(loaded.samples[0].value, 1_500.0);
        assert_eq!(loaded.samples[1].value, 0.0);

        request.clamp_negative = false;
        let loaded = load(&conn, &request).unwrap();
        assert!((loaded.samples[1].value + 200.0).abs() < 1e-9);
    }

    #[test]
    fn unknown_entities_produce_a_helpful_error() {
        let db = testdb::modern_database();
        let error = load(&db, &request("sensor.solar_powr"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("sensor.solar_powr"), "{error}");
        assert!(error.contains(ENTITY), "{error}");
    }

    #[test]
    fn a_settings_history_keeps_its_numbers_in_time_order() {
        for flavour in [Flavour::Modern, Flavour::Legacy] {
            let conn = rusqlite::Connection::open_in_memory().unwrap();
            testdb::create_schema(&conn, flavour);
            let offset = "number.bath_temperature_offset";
            let id = match flavour {
                Flavour::Modern => testdb::insert_states_meta(&conn, offset),
                Flavour::Legacy => 0,
            };
            let base = ts("2024-11-01 08:00:00");
            // Written out of order, with the device dropping off once.
            for (at, state) in [
                (base + 7_200, "-2"),
                (base, "-1.5"),
                (base + 3_600, "unavailable"),
                (base + 10_800, "-2.0"),
            ] {
                testdb::insert_state(&conn, flavour, offset, id, at, state);
            }
            assert_eq!(
                history(&conn, offset).unwrap(),
                [(base, -1.5), (base + 7_200, -2.0), (base + 10_800, -2.0)],
                "{flavour:?}"
            );
        }
    }

    #[test]
    fn an_unknown_setting_is_an_error_that_suggests_the_close_ones() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        testdb::create_schema(&conn, Flavour::Modern);
        testdb::insert_states_meta(&conn, "number.bad_heizkorper_temperature_offset");
        let error = history(&conn, "number.bad_og_heizkorper_temperature_offset")
            .unwrap_err()
            .to_string();
        assert!(error.contains("no entity named"), "{error}");
        assert!(
            error.contains("number.bad_heizkorper_temperature_offset"),
            "{error}"
        );
    }

    #[test]
    fn entities_are_found_by_domain_and_words() {
        for flavour in [Flavour::Modern, Flavour::Legacy] {
            let conn = rusqlite::Connection::open_in_memory().unwrap();
            testdb::create_schema(&conn, flavour);
            for entity in [
                "number.bad_heizkorper_temperature_offset",
                "number.kitchen_local_temperature_calibration",
                "number.boiler_flow_setpoint",
                "sensor.bad_offset_check",
            ] {
                let id = match flavour {
                    Flavour::Modern => testdb::insert_states_meta(&conn, entity),
                    Flavour::Legacy => 0,
                };
                testdb::insert_state(&conn, flavour, entity, id, 1_700_000_000, "1");
            }
            assert_eq!(
                entities_matching(&conn, "number", &["offset", "calibration"]).unwrap(),
                [
                    "number.bad_heizkorper_temperature_offset",
                    "number.kitchen_local_temperature_calibration"
                ],
                "{flavour:?}"
            );
            assert!(entities_matching(&conn, "number", &[]).unwrap().is_empty());
        }
        let empty = rusqlite::Connection::open_in_memory().unwrap();
        assert!(
            entities_matching(&empty, "number", &["offset"])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn an_entity_with_no_rows_loads_nothing() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        testdb::create_schema(&conn, Flavour::Modern);
        testdb::insert_states_meta(&conn, ENTITY);
        let loaded = load(&conn, &request(ENTITY)).unwrap();
        assert!(loaded.samples.is_empty());
        assert_eq!(loaded.rows, 0);
    }
}
