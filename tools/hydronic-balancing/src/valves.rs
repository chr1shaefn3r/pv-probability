//! The valves and floor loops a balancing sets, and how strongly moving one moves its room.
//!
//! A radiator's valve body here is a Danfoss RA-N. Its presetting - 1 to 7 in half steps,
//! or N for none at all - limits the water it lets through, by the kv values Danfoss gives
//! for it. A floor loop is set at its flow meter on the manifold, in litres a minute.
//!
//! Less water does not cut a radiator's heat in step. The water cools further on its way
//! through, and at a generous flow hardly at all: most of the heat comes from the water's
//! temperature, not its quantity. By the textbook law of a heat exchanger, a radiator or a
//! floor gives off
//!
//! ```text
//! share = (1 - e^-ν) / ν
//! ```
//!
//! of what it would with unlimited water at the same temperature, ν being its number of
//! transfer units: how big it is against the water flowing through it, growing as the flow
//! falls. `1 - e^-ν` is how far the water cools on its way through, as a share of the
//! supply's excess over the room.
//!
//! How far that is for one radiator or loop is not known until it has been moved. A first
//! suggestion takes it to be [`ASSUMED_RADIATOR_COOLING`] for a valve at N and
//! [`ASSUMED_LOOP_COOLING`] for a loop at 1 l/min: more than most, so a valve is taken to
//! act more strongly than it likely does, and a first step falls short rather than
//! overshooting. Once a room has run at two settings, how far it moved tells.

use std::fmt;

use ha_rooms::rooms::Heating;

/// How far a radiator's water is taken to cool on its way through with its valve at N, as
/// a share of the supply's excess over the room, until its own runs tell.
pub const ASSUMED_RADIATOR_COOLING: f64 = 0.25;
/// How far a floor loop's water is taken to cool at 1 l/min, the same way.
pub const ASSUMED_LOOP_COOLING: f64 = 0.5;
/// The coolings a room's runs may read, the same way: beyond them a room moved too little,
/// or too much, for a valve to explain.
pub const COOLINGS: std::ops::RangeInclusive<f64> = 0.03..=0.95;
/// The flows a floor loop is suggested, in l/min: about what a manifold's flow meters show.
pub const LOOP_FLOWS: std::ops::RangeInclusive<f64> = 0.1..=5.0;
/// The flows a runs file may give a floor loop, in l/min.
pub const FLOWS: std::ops::RangeInclusive<f64> = 0.05..=10.0;

/// A radiator valve body: which table of flows its presettings let through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Valve {
    /// Danfoss RA-N 10, for ⅜" pipe.
    RaN10,
    /// Danfoss RA-N 15, for ½" pipe: the usual one.
    #[default]
    RaN15,
    /// Danfoss RA-N 20 or 25, for ¾" or 1" pipe.
    RaN20,
}

/// The names a runs file may give a valve body, and the valve each stands for.
const NAMES: [(&str, Valve); 4] = [
    ("RA-N 10", Valve::RaN10),
    ("RA-N 15", Valve::RaN15),
    ("RA-N 20", Valve::RaN20),
    ("RA-N 25", Valve::RaN20),
];

impl Valve {
    /// The valve body a runs file names: `RA-N 15`, `ra-n15`.
    pub fn parse(name: &str) -> Option<Valve> {
        let plain = |name: &str| -> String {
            name.chars()
                .filter(|letter| letter.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_uppercase()
        };
        let wanted = plain(name);
        NAMES
            .iter()
            .find(|(known, _)| plain(known) == wanted)
            .map(|(_, valve)| *valve)
    }

    /// Every name a runs file may give, for a message.
    pub fn names() -> String {
        let names: Vec<&str> = NAMES.iter().map(|(name, _)| *name).collect();
        names.join(", ")
    }

    pub fn name(self) -> &'static str {
        match self {
            Valve::RaN10 => "RA-N 10",
            Valve::RaN15 => "RA-N 15",
            Valve::RaN20 => "RA-N 20/25",
        }
    }

    /// The kv at presettings 1 to 7 and at N, in m³/h with the valve 2 K from closing, as
    /// Danfoss's data sheet of 2026 gives them.
    fn table(self) -> [f64; 8] {
        match self {
            Valve::RaN10 => [0.04, 0.09, 0.16, 0.25, 0.32, 0.38, 0.42, 0.56],
            Valve::RaN15 => [0.04, 0.09, 0.16, 0.25, 0.36, 0.43, 0.52, 0.73],
            Valve::RaN20 => [0.10, 0.16, 0.24, 0.33, 0.44, 0.56, 0.73, 1.04],
        }
    }

    /// The kv of a presetting from 1 to 7, a half step taken halfway between its neighbours,
    /// or of N for `None`.
    pub fn kv(self, presetting: Option<f64>) -> f64 {
        let table = self.table();
        let Some(presetting) = presetting else {
            return table[7];
        };
        let presetting = presetting.clamp(1.0, 7.0);
        let below = (presetting.floor() as usize).clamp(1, 7);
        let above = (below + 1).min(7);
        let part = presetting - below as f64;
        table[below - 1] + part * (table[above - 1] - table[below - 1])
    }
}

/// Where a room's valve or floor loop is set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Setting {
    /// A radiator valve preset from 1 to 7, in half steps.
    Preset(f64),
    /// A radiator valve at N: no presetting, fully open.
    Open,
    /// A floor loop's flow on its flow meter, in l/min.
    Flow(f64),
}

impl Setting {
    /// Whether this is how a room of `heating` is set.
    pub fn suits(self, heating: Heating) -> bool {
        matches!(
            (self, heating),
            (Setting::Preset(_) | Setting::Open, Heating::Radiator)
                | (Setting::Flow(_), Heating::Underfloor)
        )
    }

    /// What it lets through, against what the room's response is told at - N for a valve,
    /// 1 l/min for a loop.
    fn throughput(self, valve: Valve) -> f64 {
        match self {
            Setting::Preset(presetting) => valve.kv(Some(presetting)) / valve.kv(None),
            Setting::Open => 1.0,
            Setting::Flow(flow) => flow,
        }
    }

    /// Whether it lets more through than `other`.
    pub fn more_than(self, other: Setting, valve: Valve) -> bool {
        self.throughput(valve) > other.throughput(valve) + 1e-9
    }

    /// Whether it lets less through than `other`.
    pub fn less_than(self, other: Setting, valve: Valve) -> bool {
        other.more_than(self, valve)
    }

    /// Every setting a room heated by `heating` can be given, the least open first: a
    /// valve's presettings in half steps and N, a loop's flows across [`LOOP_FLOWS`] by the
    /// tenth.
    pub fn choices(heating: Heating) -> Vec<Setting> {
        match heating {
            Heating::Radiator => (2..=14)
                .map(|half| Setting::Preset(f64::from(half) / 2.0))
                .chain(std::iter::once(Setting::Open))
                .collect(),
            Heating::Underfloor => {
                let (low, high) = (
                    (LOOP_FLOWS.start() * 10.0).round() as u32,
                    (LOOP_FLOWS.end() * 10.0).round() as u32,
                );
                (low..=high)
                    .map(|tenths| Setting::Flow(f64::from(tenths) / 10.0))
                    .collect()
            }
        }
    }
}

impl fmt::Display for Setting {
    /// `4`, `4.5`, `N`, `1.2 l/min`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Setting::Preset(presetting) => {
                let text = format!("{presetting:.1}");
                formatter.write_str(text.strip_suffix(".0").unwrap_or(&text))
            }
            Setting::Open => formatter.write_str("N"),
            Setting::Flow(flow) => write!(formatter, "{flow:.1} l/min"),
        }
    }
}

/// A change of setting in words: `N to 4`, `2.0 to 1.5 l/min`.
pub fn change(from: Setting, to: Setting) -> String {
    match (from, to) {
        (Setting::Flow(from), Setting::Flow(to)) => format!("{from:.1} to {to:.1} l/min"),
        (from, to) => format!("{from} to {to}"),
    }
}

/// How strongly a room's radiator or floor answers its valve or loop: its number of
/// transfer units at N, or at 1 l/min.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Response {
    pub units: f64,
}

impl Response {
    /// The response taken for a room until its runs tell.
    pub fn assumed(heating: Heating) -> Response {
        Response::cooling(match heating {
            Heating::Radiator => ASSUMED_RADIATOR_COOLING,
            Heating::Underfloor => ASSUMED_LOOP_COOLING,
        })
    }

    /// The response whose water cools by `cooling` of the supply's excess over the room at
    /// N, or at 1 l/min.
    pub fn cooling(cooling: f64) -> Response {
        Response {
            units: -(1.0 - cooling).ln(),
        }
    }

    /// How far its water cools at N, or at 1 l/min, as a share of the supply's excess over
    /// the room.
    pub fn water_cooling(self) -> f64 {
        1.0 - (-self.units).exp()
    }

    /// The share of what it would give off with unlimited water that the room's heating
    /// gives off at `setting`.
    pub fn share(self, setting: Setting, valve: Valve) -> f64 {
        let units = self.units / setting.throughput(valve);
        if units < 1e-9 {
            1.0
        } else {
            -(-units).exp_m1() / units
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presettings_read_from_danfoss_table_half_steps_halfway() {
        let valve = Valve::RaN15;
        assert_eq!(valve.kv(Some(1.0)), 0.04);
        assert_eq!(valve.kv(Some(4.0)), 0.25);
        assert_eq!(valve.kv(Some(7.0)), 0.52);
        assert_eq!(valve.kv(None), 0.73);
        assert!((valve.kv(Some(4.5)) - 0.305).abs() < 1e-12);
        assert_eq!(Valve::RaN10.kv(None), 0.56);
        assert_eq!(Valve::RaN20.kv(Some(1.0)), 0.10);
    }

    #[test]
    fn valve_bodies_are_named_as_danfoss_names_them() {
        assert_eq!(Valve::parse("RA-N 15"), Some(Valve::RaN15));
        assert_eq!(Valve::parse("ra-n15"), Some(Valve::RaN15));
        assert_eq!(Valve::parse(" RA-N 10 "), Some(Valve::RaN10));
        assert_eq!(Valve::parse("RA-N 25"), Some(Valve::RaN20));
        assert_eq!(Valve::parse("RA-U 15"), None);
        assert_eq!(Valve::default(), Valve::RaN15);
    }

    #[test]
    fn settings_read_as_the_valve_or_flow_meter_shows_them() {
        assert_eq!(Setting::Preset(4.0).to_string(), "4");
        assert_eq!(Setting::Preset(5.5).to_string(), "5.5");
        assert_eq!(Setting::Open.to_string(), "N");
        assert_eq!(Setting::Flow(1.0).to_string(), "1.0 l/min");
        assert_eq!(change(Setting::Open, Setting::Preset(4.0)), "N to 4");
        assert_eq!(
            change(Setting::Flow(2.0), Setting::Flow(1.5)),
            "2.0 to 1.5 l/min"
        );
        assert!(Setting::Open.suits(Heating::Radiator));
        assert!(!Setting::Flow(1.0).suits(Heating::Radiator));
        assert!(Setting::Flow(1.0).suits(Heating::Underfloor));
        let valve = Valve::RaN15;
        assert!(Setting::Open.more_than(Setting::Preset(7.0), valve));
        assert!(Setting::Preset(3.5).less_than(Setting::Preset(4.0), valve));
        assert!(!Setting::Preset(4.0).less_than(Setting::Preset(4.0), valve));
        let valves = Setting::choices(Heating::Radiator);
        assert_eq!(valves.len(), 14);
        assert_eq!(valves[0], Setting::Preset(1.0));
        assert_eq!(valves[13], Setting::Open);
        let loops = Setting::choices(Heating::Underfloor);
        assert_eq!(loops.first(), Some(&Setting::Flow(0.1)));
        assert_eq!(loops.last(), Some(&Setting::Flow(5.0)));
    }

    #[test]
    fn less_water_cuts_the_heat_far_less_than_in_step() {
        let valve = Valve::RaN15;
        let response = Response::cooling(0.25);
        assert!((response.water_cooling() - 0.25).abs() < 1e-12);
        // Fully open, the water cools by a quarter: the radiator gives off most of what
        // unlimited water would.
        let open = response.share(Setting::Open, valve);
        assert!((open - 0.25 / response.units).abs() < 1e-12);
        assert!(open > 0.86 && open < 0.87, "{open}");
        // A third of the water through it, at 4, still gives off three quarters as much.
        let four = response.share(Setting::Preset(4.0), valve) / open;
        assert!(four > 0.75 && four < 0.8, "{four}");
        // The less a valve lets through, the more each step matters.
        let step = |from: f64, to: f64| {
            response.share(Setting::Preset(to), valve)
                / response.share(Setting::Preset(from), valve)
        };
        assert!(step(2.0, 1.5) < step(6.0, 5.5));
        // A radiator whose water barely cools hardly notices its valve.
        let generous = Response::cooling(0.05);
        assert!(
            generous.share(Setting::Preset(4.0), valve) / generous.share(Setting::Open, valve)
                > 0.93
        );
    }
}
