//! Double-checking a hydronic balancing done by hand, from a Home Assistant recorder
//! database.
//!
//! The balancing is done in runs: every valve open, the doors shut, no night setback, and
//! a few days of steady weather for the house to settle. Each run is written down in a
//! runs file - its days, the Heizkurve (heating curve) the boiler ran on, every room's
//! target and what was changed - and the tool reads every room's thermometer over those
//! days:
//!
//! 1. [`runs`] reads the runs file against the rooms file `ha-rooms` reads.
//! 2. [`analysis`] finds the days each run had settled on, how warm every room settled
//!    against its target, the spread between them - what the valves are for - and the
//!    level they sit at together - what the Heizkurve is for.
//! 3. [`curve`] knows the Vitotronic's Heizkurve: the supply temperature a Neigung and
//!    a Niveau ask for, what moves every room by a degree, and the curve through what the
//!    runs needed.
//! 4. [`valves`] knows the radiators' Danfoss RA-N presettings and the floor loops' flows,
//!    and how far moving one moves its room; [`advice`] suggests where to set each for the
//!    next run, from how far its room settled and how it moved before.
//! 5. [`report`] writes every run, one after the other, as a self-contained HTML page,
//!    ending with what each run has to make sure of.

pub mod advice;
pub mod analysis;
pub mod cli;
pub mod curve;
pub mod report;
pub mod runs;
pub mod valves;
