//! The Heizkurve (heating curve) of a Viessmann Vitotronic: the supply temperature it asks
//! for at every outside temperature, set by its slope (Neigung), its level (Niveau) and the
//! normal room temperature (Raumsoll).
//!
//! The formula is the one commonly given for the Vitotronic controls:
//!
//! ```text
//! supply = Raumsoll + Niveau - Neigung · Δ · (1.4347 + 0.021 · Δ + 247.9·10⁻⁶ · Δ²)
//! Δ      = outside - Raumsoll
//! ```
//!
//! At 0 °C outside, a Raumsoll of 20 °C and Niveau 0, a Neigung of 1.4 asks for about
//! 51 °C and one of 1.2 for about 47 °C.
//!
//! Every room with an open valve moves with the supply. What a room needed from it follows
//! from how its heating works: a radiator's output grows with the water's excess over the
//! room to the power 1.3, a heated floor's to about 1.1, and has to match what the room
//! loses to the outside. That needs no assumption about whether the curve set is the right
//! one - which is what the runs are there to find out.

use std::ops::RangeInclusive;

use ha_rooms::rooms::Heating;

/// The Neigung a Vitotronic can be set to.
pub const NEIGUNG: RangeInclusive<f64> = 0.2..=3.5;
/// The Niveau a Vitotronic can be set to, in kelvin.
pub const NIVEAU: RangeInclusive<f64> = -13.0..=40.0;
/// The normal room temperature a Vitotronic can be set to, in °C.
pub const RAUMSOLL: RangeInclusive<f64> = 3.0..=37.0;
/// The normal room temperature a Vitotronic comes set to, in °C.
pub const DEFAULT_RAUMSOLL: f64 = 20.0;
/// A radiator's output grows with the water's excess over the room to this power: the
/// figure EN 442 rates panel radiators with.
pub const RADIATOR_EXPONENT: f64 = 1.3;
/// A heated floor's output grows with the water's excess over the room to about this
/// power: nearly in step, as EN 1264 has it.
pub const UNDERFLOOR_EXPONENT: f64 = 1.1;

/// The power a room's heating gives off heat with, against the water's excess over the
/// room.
pub fn exponent(heating: Heating) -> f64 {
    match heating {
        Heating::Radiator => RADIATOR_EXPONENT,
        Heating::Underfloor => UNDERFLOOR_EXPONENT,
    }
}

/// A Heizkurve as the boiler is set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Heizkurve {
    pub neigung: f64,
    /// In kelvin: moves the supply up or down at every outside temperature alike.
    pub niveau: f64,
    /// The normal room temperature, in °C.
    pub raumsoll: f64,
}

impl Heizkurve {
    /// The supply temperature the curve asks for at `outside`, in °C.
    pub fn supply(&self, outside: f64) -> f64 {
        self.raumsoll + self.niveau - self.neigung * shape(outside - self.raumsoll)
    }

    /// How far the supply moves for one kelvin more Raumsoll at `outside`: what moves
    /// every room by about a kelvin, in kelvin of supply.
    pub fn supply_per_room_kelvin(&self, outside: f64) -> f64 {
        let delta = outside - self.raumsoll;
        1.0 + self.neigung * (1.4347 + 0.042 * delta + 743.7e-6 * delta * delta)
    }

    /// The Niveau change that moves every room by `kelvin` at `outside`, were the curve's
    /// slope the one the house wants.
    pub fn niveau_change(&self, kelvin: f64, outside: f64) -> f64 {
        kelvin * self.supply_per_room_kelvin(outside)
    }

    /// The Raumsoll change that moves the supply by `supply` kelvin at `outside`.
    pub fn raumsoll_change(&self, supply: f64, outside: f64) -> f64 {
        supply / self.supply_per_room_kelvin(outside)
    }
}

/// The supply that would have put a room on `target`, given that `supply` kept it at
/// `room` with `outside` outside, in °C.
///
/// The room loses heat in step with how much warmer it is than the outside, and its
/// heating gives off heat with the water's excess over the room to the power of its
/// [`exponent`]; where the two meet, it settles. `None` where they cannot: a room no warmer
/// than the outside, or water no warmer than the room.
pub fn needed_supply(
    supply: f64,
    room: f64,
    target: f64,
    outside: f64,
    heating: Heating,
) -> Option<f64> {
    let (excess, loss, wanted) = (supply - room, room - outside, target - outside);
    (excess > 0.5 && loss > 0.5 && wanted > 0.5)
        .then(|| target + excess * (wanted / loss).powf(1.0 / exponent(heating)))
}

/// The curve's shape at `delta`, the outside less the Raumsoll: the supply is the
/// Raumsoll and the Niveau less the Neigung times this.
fn shape(delta: f64) -> f64 {
    delta * (1.4347 + 0.021 * delta + 247.9e-6 * delta * delta)
}

/// The Niveau that puts a curve of `neigung` and `raumsoll` through `supply` at
/// `outside`.
pub fn niveau_through(neigung: f64, raumsoll: f64, outside: f64, supply: f64) -> f64 {
    supply - raumsoll + neigung * shape(outside - raumsoll)
}

/// The Neigung and Niveau of the curve, for `raumsoll`, that passes closest to every
/// `(outside, supply)` point by least squares, or `None` with fewer than two outside
/// temperatures to tell a slope by.
pub fn fit(points: &[(f64, f64)], raumsoll: f64) -> Option<(f64, f64)> {
    if points.len() < 2 {
        return None;
    }
    // supply - raumsoll = niveau + neigung · (-shape): a straight line in -shape.
    let xs: Vec<f64> = points
        .iter()
        .map(|(outside, _)| -shape(outside - raumsoll))
        .collect();
    let ys: Vec<f64> = points.iter().map(|(_, supply)| supply - raumsoll).collect();
    let count = points.len() as f64;
    let mean_x = xs.iter().sum::<f64>() / count;
    let mean_y = ys.iter().sum::<f64>() / count;
    let spread: f64 = xs.iter().map(|x| (x - mean_x).powi(2)).sum();
    if spread < 1e-9 {
        return None;
    }
    let neigung = xs
        .iter()
        .zip(&ys)
        .map(|(x, y)| (x - mean_x) * (y - mean_y))
        .sum::<f64>()
        / spread;
    Some((neigung, mean_y - neigung * mean_x))
}

/// A Neigung as a Vitotronic is set: to a tenth.
pub fn round_neigung(neigung: f64) -> f64 {
    (neigung * 10.0).round() / 10.0
}

/// A Niveau as a Vitotronic is set: to a whole kelvin.
pub fn round_niveau(niveau: f64) -> f64 {
    let rounded = niveau.round();
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// `1.4`, `0.8`: a Neigung as the boiler shows it.
pub fn format_neigung(neigung: f64) -> String {
    format!("{neigung:.1}")
}

/// `0`, `-2`, `+3`: a Niveau as the boiler shows it, in kelvin.
pub fn format_niveau(niveau: f64) -> String {
    let text = format!("{niveau:.1}");
    let text = text.strip_suffix(".0").unwrap_or(&text);
    match text {
        "0" | "-0" => "0".to_string(),
        text if niveau > 0.0 => format!("+{text}"),
        text => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(neigung: f64, niveau: f64) -> Heizkurve {
        Heizkurve {
            neigung,
            niveau,
            raumsoll: DEFAULT_RAUMSOLL,
        }
    }

    #[test]
    fn the_curve_asks_for_what_a_vitotronic_chart_shows() {
        // Neigung 1.4 at -10 °C outside: about 63 °C on Viessmann's chart.
        assert!((curve(1.4, 0.0).supply(-10.0) - 63.2).abs() < 0.1);
        assert!((curve(1.4, 0.0).supply(0.0) - 51.2).abs() < 0.1);
        assert!((curve(1.2, 0.0).supply(0.0) - 46.7).abs() < 0.1);
        // At the Raumsoll itself the curve gives the Raumsoll, plus the Niveau.
        assert_eq!(curve(1.4, 0.0).supply(20.0), 20.0);
        assert_eq!(curve(1.4, -3.0).supply(20.0), 17.0);
        // The Niveau moves the whole curve alike.
        assert!((curve(1.4, -2.0).supply(-5.0) - curve(1.4, 0.0).supply(-5.0) + 2.0).abs() < 1e-9);
    }

    #[test]
    fn a_kelvin_of_raumsoll_is_what_moves_every_room_by_one() {
        let set = curve(1.4, 0.0);
        let per_kelvin = set.supply_per_room_kelvin(0.0);
        // The derivative, checked against the curve moved by a small step of Raumsoll.
        let step = 0.001;
        let moved = Heizkurve {
            raumsoll: set.raumsoll + step,
            ..set
        };
        let numeric = (moved.supply(0.0) - set.supply(0.0)) / step;
        assert!(
            (per_kelvin - numeric).abs() < 1e-3,
            "{per_kelvin} {numeric}"
        );
        assert!((2.2..2.3).contains(&per_kelvin), "{per_kelvin}");
        // The curve is steepest in mild weather, as a radiator's output is: there a kelvin
        // of room takes more supply than in the cold.
        assert!(set.supply_per_room_kelvin(10.0) > per_kelvin);
        assert!(set.supply_per_room_kelvin(-10.0) < per_kelvin);
        assert!((set.niveau_change(-1.0, 0.0) + per_kelvin).abs() < 1e-12);
        assert!((set.raumsoll_change(per_kelvin, 0.0) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn what_a_room_needed_follows_from_its_heating() {
        for heating in [Heating::Radiator, Heating::Underfloor] {
            // On target already: what it got.
            let same = needed_supply(50.0, 21.0, 21.0, 0.0, heating).unwrap();
            assert!((same - 50.0).abs() < 1e-9);
            // Too warm: less, and too cold: more.
            let less = needed_supply(50.0, 23.0, 21.0, 0.0, heating).unwrap();
            let more = needed_supply(50.0, 19.0, 21.0, 0.0, heating).unwrap();
            assert!(less < 50.0 && more > 50.0, "{less} {more}");
            // A room settling where its heating gives off what it loses: water 45 °C, heat
            // loss in step with the outside.
            let settle = |water: f64| {
                let (mut low, mut high) = (0.0, water);
                for _ in 0..80 {
                    let room = (low + high) / 2.0;
                    if 0.4 * (water - room).powf(exponent(heating)) > room {
                        low = room;
                    } else {
                        high = room;
                    }
                }
                (low + high) / 2.0
            };
            let room = settle(45.0);
            let needed = needed_supply(45.0, room, 21.0, 0.0, heating).unwrap();
            assert!(
                (settle(needed) - 21.0).abs() < 1e-6,
                "{heating:?}: {room} {needed}"
            );
            // A room no warmer than outside, or water no warmer than the room, tells
            // nothing.
            assert_eq!(needed_supply(15.0, 18.0, 20.0, 0.0, heating), None);
            assert_eq!(needed_supply(50.0, 5.0, 20.0, 5.0, heating), None);
        }
        // A floor gives off heat nearly in step with the water's excess, so a room too warm
        // takes a larger share of the excess off than behind a radiator.
        let radiator = needed_supply(50.0, 23.0, 21.0, 0.0, Heating::Radiator).unwrap();
        let floor = needed_supply(50.0, 23.0, 21.0, 0.0, Heating::Underfloor).unwrap();
        assert!(floor < radiator, "{floor} {radiator}");
    }

    #[test]
    fn a_curve_through_two_points_is_found_again() {
        let truth = curve(1.1, 2.0);
        let points = [(-2.0, truth.supply(-2.0)), (7.0, truth.supply(7.0))];
        let (neigung, niveau) = fit(&points, DEFAULT_RAUMSOLL).unwrap();
        assert!((neigung - 1.1).abs() < 1e-9, "{neigung}");
        assert!((niveau - 2.0).abs() < 1e-9, "{niveau}");
        // One point, or two at the same outside temperature, says nothing of a slope.
        assert_eq!(fit(&points[..1], DEFAULT_RAUMSOLL), None);
        assert_eq!(fit(&[(0.0, 45.0), (0.0, 46.0)], DEFAULT_RAUMSOLL), None);
        // Through one point at a given slope, only the level is free.
        let niveau = niveau_through(1.1, DEFAULT_RAUMSOLL, -2.0, truth.supply(-2.0));
        assert!((niveau - 2.0).abs() < 1e-9);
    }

    #[test]
    fn settings_read_as_the_boiler_shows_them() {
        assert_eq!(round_neigung(1.234), 1.2);
        assert_eq!(round_niveau(-2.4), -2.0);
        assert_eq!(round_niveau(-0.3), 0.0);
        assert_eq!(format_neigung(1.4), "1.4");
        assert_eq!(format_niveau(0.0), "0");
        assert_eq!(format_niveau(-0.0), "0");
        assert_eq!(format_niveau(-2.0), "-2");
        assert_eq!(format_niveau(3.0), "+3");
        assert_eq!(format_niveau(1.5), "+1.5");
    }
}
