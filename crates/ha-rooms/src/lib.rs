//! The house as the heating tools read it: its floors and rooms, each room's thermometers
//! as daily means, and thermostats' offsets taken back out of their readings.
//!
//! * [`rooms`] reads the house - its floors, rooms, thermometers and floor areas - from a
//!   TOML file.
//! * [`read`] loads a thermometer on a connection of its own, and a room's with its
//!   thermostat's offset taken out by [`offset`].
//! * [`daily`] turns readings into one time-weighted mean per local day, and a room's
//!   thermometers into the room's days.
//!
//! Shared by `heating-energy` and `hydronic-balancing`, so both read a room the same way
//! from the same rooms file. Nothing here knows which question a tool answers.

pub mod daily;
pub mod offset;
pub mod read;
pub mod rooms;
