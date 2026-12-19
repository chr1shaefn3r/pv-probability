//! The rooms file the heating tools read, written from what Home Assistant already knows.
//!
//! `heating-energy` and `hydronic-balancing` read the house from a rooms file: its floors,
//! the rooms on each, every room's thermometers, floor area and heating. Home Assistant
//! holds most of that already - floors, areas on them, devices and sensors in each area -
//! so the file need not be typed out by hand:
//!
//! 1. [`registry`] reads Home Assistant's registries from a copy of its `.storage` folder:
//!    floors, areas, devices, entities, labels, and the saved states a Number helper's
//!    value is kept in.
//! 2. [`recorded`], given the recorder database too, says which thermometers the heating
//!    tools could not read, for want of hourly statistics.
//! 3. [`select`] makes the house of it: a room per area on a floor, its thermometers, its
//!    floor area and its heating, and what was left out and why.
//! 4. [`file`] writes it in the shape `ha-rooms` reads, saying where it came from, and
//!    never over a file written some other way.

pub mod cli;
pub mod file;
pub mod recorded;
pub mod registry;
pub mod select;
