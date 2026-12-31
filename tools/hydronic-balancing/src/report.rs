//! The balancing report: every run, one after the other, what it says about the spread
//! between the rooms and the level of the Heizkurve, the curve the runs ask for, and what
//! every run has to make sure of - as one self-contained HTML file.

use std::fmt::Write as _;

use chrono::NaiveDate;

use ha_report::escape;
use ha_report::layout::{CHROME_CSS, Shell, document, metadata_list, theme_stylesheet};
use ha_rooms::rooms::{Heating, House};

use crate::advice::{self, Basis, Change, Next};
use crate::analysis::{
    COSTLY, CurveReading, MILD, MIN_OUTSIDE_SPREAD, Point, RunResult, STEADY_OUTSIDE, Settings,
    Settled, Status, Suggestion,
};
use crate::curve::{self, Heizkurve, format_neigung, format_niveau};
use crate::runs::Run;
use crate::valves::{ASSUMED_LOOP_COOLING, ASSUMED_RADIATOR_COOLING, Setting};

/// Everything the page needs beyond the runs themselves.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportOptions {
    pub outside_entity: String,
    pub house: House,
    /// Facts about the run of the tool: files, source table, timezone, dates.
    pub metadata: Vec<(String, String)>,
    pub settings: Settings,
    /// `(room, what to say about it)`: a room counted from several thermometers, or one
    /// whose thermostat offset was taken back out of its readings.
    pub room_notes: Vec<(String, String)>,
    /// Rooms whose thermometer has an offset setting, as a radiator thermostat has.
    pub thermostats: Vec<String>,
}

/// A room as the page names it.
#[derive(Debug, Clone, Copy)]
struct Label<'a> {
    name: &'a str,
    floor: &'a str,
    heating: Heating,
}

impl Label<'_> {
    /// What stands beside its name: its floor, and its heating where that is a floor.
    fn aside(&self) -> String {
        match self.heating {
            Heating::Radiator => self.floor.to_string(),
            Heating::Underfloor => format!("{} · underfloor", self.floor),
        }
    }

    /// What a room's heating is set at.
    fn valve(&self) -> &'static str {
        match self.heating {
            Heating::Radiator => "valve",
            Heating::Underfloor => "loop",
        }
    }
}

impl ReportOptions {
    /// Every room's label in the rooms file's order.
    fn rooms(&self) -> Vec<Label<'_>> {
        self.house
            .rooms()
            .map(|(floor, room)| Label {
                name: room.name.as_str(),
                floor: floor.name.as_str(),
                heating: room.heating,
            })
            .collect()
    }

    /// Whether any room is heated from the floor.
    fn floors(&self) -> bool {
        self.house
            .rooms()
            .any(|(_, room)| room.heating == Heating::Underfloor)
    }

    /// Whether any room has radiators.
    fn radiators(&self) -> bool {
        self.house
            .rooms()
            .any(|(_, room)| room.heating == Heating::Radiator)
    }

    /// Whether the house heats radiators and floors alike.
    fn mixed(&self) -> bool {
        self.floors() && self.radiators()
    }

    /// What every room's heating is set at, together: `valve`, `loop`, `valve and loop`.
    fn valves(&self) -> &'static str {
        match (self.radiators(), self.floors()) {
            (true, true) => "valve and loop",
            (false, true) => "loop",
            _ => "valve",
        }
    }
}

/// How the reference room is named: the coldest against its target - of the radiator
/// rooms where the house heats floors too, of the rooms the curve is set for where some are
/// listed as undersupplied.
fn coldest(mixed: bool, listed: bool) -> &'static str {
    match (mixed, listed) {
        (false, false) => "the coldest against its target",
        (true, false) => "the coldest radiator room against its target",
        (false, true) => "the coldest against its target of the rooms the curve is set for",
        (true, true) => {
            "the coldest radiator room against its target, of those the curve is set for"
        }
    }
}

/// Render the complete HTML document.
pub fn page(
    results: &[RunResult],
    curve: Option<&CurveReading>,
    options: &ReportOptions,
) -> String {
    let mut body = String::with_capacity(64 * 1024);
    body.push_str(&metadata_list(&options.metadata));
    body.push_str(&overview(results, options));
    // Once the runs together tell the curve's slope, a run's own level is only part of it.
    let together = matches!(
        curve.map(|curve| &curve.suggestion),
        Some(Suggestion::Fit { .. })
    );
    for result in results {
        body.push_str(&run_section(result, options, together));
    }
    match curve {
        Some(curve) => body.push_str(&curve_section(
            curve,
            options,
            results
                .last()
                .map_or(&[][..], |result| &result.run.undersupplied),
        )),
        None => body.push_str(
            "<section class=\"panel curve\"><h2>Heizkurve</h2><p>No run yet.</p></section>",
        ),
    }
    body.push_str(&checklist(options));

    let lede = format!(
        "Every run of the balancing, one after the other: how warm each room settled against its \
         target with every {} open. The spread between the rooms is what the {} are for; the \
         level they sit at together is what the Heizkurve is for.",
        if options.floors() {
            "valve and floor loop"
        } else {
            "valve"
        },
        if options.floors() {
            "valves and loops"
        } else {
            "valves"
        }
    );
    document(
        &Shell {
            title: "Hydronic balancing",
            lede: &lede,
            stylesheet: &stylesheet(),
            defs: "",
            footer: "A room settles where its radiator or its floor gives off what it loses: the \
                     curve moves every room alike, a valve only its own. Generated by \
                     hydronic-balancing from a Home Assistant recorder database.",
        },
        &body,
    )
}

/// Every run in one table: where it stood and what it asked for.
fn overview(results: &[RunResult], options: &ReportOptions) -> String {
    let rooms = options.rooms();
    let mut html = String::from(
        "<section class=\"panel overview\"><h2>Runs</h2><div class=\"table-scroll\"><table>\
         <caption>Every run in the runs file, in its order. Each is read over its last days, \
         and says how settled its rooms were by then.</caption><thead><tr><th scope=\"col\">Run</th>\
         <th scope=\"col\" class=\"text\">Days</th><th scope=\"col\" class=\"text\">Heizkurve\
         </th><th scope=\"col\">Outside</th><th scope=\"col\" class=\"text\">Read over</th>\
         <th scope=\"col\" class=\"text\">Coldest against its target</th><th scope=\"col\">\
         Spread</th><th scope=\"col\" class=\"text\">Next</th></tr></thead><tbody>",
    );
    for result in results {
        let run = &result.run;
        let (outside, read, coldest, spread, next) = match &result.settled {
            Some(settled) => (
                table_celsius(settled.outside),
                days_read(settled),
                format!(
                    "{} {}",
                    rooms[settled.reference].name,
                    format_kelvin(-settled.curve.rooms)
                ),
                format_spread(settled.spread),
                match (settled.settling.enough, result.still_going()) {
                    (true, _) => next_steps(settled, run.heizkurve),
                    (false, true) => format!(
                        "keep the conditions - so far: {}",
                        next_steps(settled, run.heizkurve)
                    ),
                    (false, false) => format!(
                        "repeat it, longer - it said: {}",
                        next_steps(settled, run.heizkurve)
                    ),
                },
            ),
            None => (
                result
                    .days
                    .last()
                    .map_or_else(|| "-".to_string(), |day| table_celsius(day.outside)),
                status_word(&result.status).to_string(),
                "-".to_string(),
                "-".to_string(),
                match result.status {
                    Status::DataMissing if result.ends_early().is_some() => {
                        "take a fresh copy of the database".to_string()
                    }
                    Status::DataMissing => "drop the missing days or repeat it".to_string(),
                    Status::TooShort | Status::NotRecorded if result.still_going() => {
                        "keep the conditions".to_string()
                    }
                    Status::TooShort => "repeat it, longer".to_string(),
                    _ => "-".to_string(),
                },
            ),
        };
        let _ = write!(
            html,
            "<tr><th scope=\"row\"><a href=\"#run-{}\">{}</a></th><td class=\"text\">{}</td>\
             <td class=\"text\">{}</td><td>{}</td><td class=\"text\">{}</td>\
             <td class=\"text\">{}</td><td>{}</td><td class=\"text\">{}</td></tr>",
            run.number,
            escape(&run.label()),
            escape(&short_range(run.first_day, run.last_day)),
            escape(&format!(
                "{} / {}",
                format_neigung(run.heizkurve.neigung),
                format_niveau(run.heizkurve.niveau)
            )),
            escape(&outside),
            escape(&read),
            escape(&coldest),
            escape(&spread),
            escape(&next)
        );
    }
    html.push_str(
        "</tbody></table></div><p class=\"note\">Heizkurve is Neigung / Niveau. Spread is how far \
         apart the rooms settled against their targets.</p></section>",
    );
    html
}

/// What a settled run asks for, in a few words.
fn next_steps(settled: &Settled, heizkurve: Heizkurve) -> String {
    let mut steps = Vec::new();
    if !settled.curve.fits {
        let niveau = curve::round_niveau(heizkurve.niveau + settled.curve.niveau);
        steps.push(if niveau != heizkurve.niveau {
            format!("Niveau {}", format_niveau(niveau))
        } else {
            format!("Raumsoll {}", format_kelvin(settled.curve.raumsoll))
        });
    }
    match settled.throttle.len() {
        0 => {}
        1 => steps.push("throttle 1 room".to_string()),
        count => steps.push(format!("throttle {count} rooms")),
    }
    match settled.open.len() {
        0 => {}
        1 => steps.push("open 1 floor loop".to_string()),
        count => steps.push(format!("open {count} floor loops")),
    }
    if steps.is_empty() {
        "nothing: balanced, the curve fits".to_string()
    } else {
        steps.join(", ")
    }
}

fn status_word(status: &Status) -> &'static str {
    match status {
        Status::Read { .. } => "read",
        Status::TooShort => "too short",
        Status::NotRecorded => "nothing on record yet",
        Status::DataMissing => "data missing",
    }
}

/// One run: its record, what it says, its chart, its rooms and its days.
fn run_section(result: &RunResult, options: &ReportOptions, together: bool) -> String {
    let run = &result.run;
    let rooms = options.rooms();
    let still_going = result.still_going();
    let (chip, chip_class) = match (&result.status, &result.settled) {
        (Status::DataMissing, _) => ("Data missing".to_string(), "missing"),
        (Status::Read { .. }, Some(settled)) => {
            let settling = &settled.settling;
            let share = settled_percent(settling.share);
            match (settling.share >= 1.0, settling.enough, still_going) {
                (true, _, _) => (
                    format!("Settled · {}", settled_percent(settling.curve_share)),
                    "settled",
                ),
                (false, true, _) => (format!("{share} settled"), "settled"),
                (false, false, true) => (format!("{share} settled so far"), "settling"),
                (false, false, false) => (format!("Only {share} settled"), "settling"),
            }
        }
        (Status::Read { .. } | Status::TooShort, _) if still_going => {
            ("Not settled yet".to_string(), "settling")
        }
        (Status::Read { .. } | Status::TooShort, _) => ("Too short".to_string(), "settling"),
        (Status::NotRecorded, _) => ("Nothing on record yet".to_string(), "settling"),
    };
    let mut html = format!(
        "<section class=\"panel run\" id=\"run-{}\"><div class=\"run-head\"><h2>{} · {}</h2>\
         <span class=\"chip {chip_class}\">{chip}</span></div>",
        run.number,
        escape(&run.label()),
        escape(&date_range(run.first_day, run.last_day)),
    );
    if !run.comment.is_empty() {
        let _ = write!(
            html,
            "<blockquote class=\"comment\">{}</blockquote>",
            escape(&run.comment)
        );
    }

    // The record: the curve and what it gave, the outside, the days read.
    let supply = result
        .settled
        .as_ref()
        .map(|settled| format!(" · supply about {}", format_celsius(settled.supply.round())))
        .unwrap_or_default();
    let mut facts = vec![(
        "Heizkurve".to_string(),
        format!(
            "Neigung {} · Niveau {} · Raumsoll {}{}{supply}",
            format_neigung(run.heizkurve.neigung),
            format_niveau(run.heizkurve.niveau),
            format_celsius(run.heizkurve.raumsoll),
            if run.raumsoll_given {
                ""
            } else {
                " (as delivered)"
            }
        ),
    )];
    if let Some(range) = result.outside_range {
        let outside = match &result.settled {
            Some(settled) => format_celsius(settled.outside),
            None => format_celsius(
                result.days.iter().map(|day| day.outside).sum::<f64>() / result.days.len() as f64,
            ),
        };
        facts.push((
            "Outside".to_string(),
            format!("{outside}, its daily means {} apart", format_spread(range)),
        ));
    }
    if let (Some(settled), Status::Read { from }) = (&result.settled, &result.status) {
        let first = result.days[*from].date;
        let last = result.days[result.days.len() - 1].date;
        facts.push((
            "Read over".to_string(),
            format!(
                "{}: {}{}",
                date_range(first, Some(last)),
                days_read(settled),
                curve_slowest(settled, &rooms, options.settings)
            ),
        ));
    }
    if run.settings.iter().any(Option::is_some) {
        let settings: Vec<String> = rooms
            .iter()
            .enumerate()
            .filter_map(|(room, label)| {
                let setting = run.settings[room]?;
                let was = run
                    .changed
                    .iter()
                    .find(|(changed, _)| *changed == room)
                    .map(|(_, before)| format!(" (was {before})"))
                    .unwrap_or_default();
                Some(format!("{} {setting}{was}", label.name))
            })
            .collect();
        facts.push((capitalised(&plural(options.valves())), settings.join(" · ")));
    }
    html.push_str("<dl class=\"facts\">");
    for (key, value) in &facts {
        let _ = write!(
            html,
            "<div><dt>{}</dt><dd>{}</dd></div>",
            escape(key),
            escape(value)
        );
    }
    html.push_str("</dl>");

    match &result.settled {
        Some(settled) => {
            let members: Vec<usize> = (0..rooms.len()).collect();
            let view = View {
                settled,
                run,
                rooms: &rooms,
                members: &members,
                mixed: settled.mixed,
            };
            html.push_str(&settling_note(result, settled, &rooms, options.settings));
            html.push_str(&verdicts(&view, run.heizkurve, options.settings, together));
            html.push_str(&deviation_key(&view, options.settings.tolerance));
            html.push_str(&deviation_chart(&view, options.settings.tolerance));
            html.push_str(&room_table(&view, &run.targets));
        }
        None if result.data_missing() => html.push_str(&missing_box(result, options)),
        None => html.push_str(&waiting(result)),
    }
    if !result.days.is_empty() {
        html.push_str(&day_table(result, &rooms, &run.targets, &run.undersupplied));
    }
    html.push_str(&run_notes(result));
    html.push_str("</section>");
    html
}

/// A settled run, as its verdicts, chart and table see it.
struct View<'a> {
    settled: &'a Settled,
    run: &'a Run,
    rooms: &'a [Label<'a>],
    /// The rooms shown, by their place in the rooms file's order.
    members: &'a [usize],
    mixed: bool,
}

impl View<'_> {
    fn reference(&self) -> Label<'_> {
        self.rooms[self.settled.reference]
    }

    /// How the reference room is named in this run.
    fn phrase(&self) -> &'static str {
        coldest(self.mixed, !self.settled.undersupplied.is_empty())
    }

    /// What stands beside a room's name: its floor, its heating where that is a floor, and
    /// whether it is listed as undersupplied.
    fn aside(&self, room: usize) -> String {
        let aside = self.rooms[room].aside();
        if self.settled.undersupplied.contains(&room) {
            format!("{aside} · undersupplied")
        } else {
            aside
        }
    }

    /// How far above the reference a room settled, against their targets.
    fn above(&self, room: usize) -> f64 {
        self.settled.rooms[room].map_or(0.0, |result| result.above_reference)
    }

    /// What to do with a room's valve or loop before the next run.
    fn next(&self, room: usize) -> &Next {
        self.settled
            .next
            .get(room)
            .and_then(Option::as_ref)
            .unwrap_or(&Next::Keep)
    }

    /// The setting a room's valve or loop should move to, where the run says.
    fn to(&self, room: usize) -> Option<Setting> {
        match self.next(room) {
            Next::Set(change) => Some(change.to),
            _ => None,
        }
    }

    /// Whether the run says where any valve or loop was set.
    fn has_settings(&self) -> bool {
        self.run.settings.iter().any(Option::is_some)
    }

    /// What to do with a room's valve or loop, in a few words.
    fn action(&self, room: usize) -> &'static str {
        if room == self.settled.reference {
            match (self.to(room), self.run.settings[room]) {
                (Some(_), _) => "open fully",
                (None, Some(Setting::Preset(_))) => "as it is",
                _ => "keep fully open",
            }
        } else if self.settled.throttle.first() == Some(&room) {
            "throttle first"
        } else if self.settled.throttle.contains(&room) {
            "throttle"
        } else if self.settled.open.contains(&room) {
            "open further"
        } else if self.settled.short.contains(&room) {
            "short: undersupplied"
        } else {
            "as it is"
        }
    }
}

/// Where to set every valve and loop that should move for the next run, and what that is
/// read from - for a run that says where they were set.
fn next_settings(view: &View<'_>) -> String {
    if !view.has_settings() {
        return String::new();
    }
    let settled = view.settled;
    let mut items = Vec::new();
    // A room of a run not settled enough, still moving the way a change would move it.
    let moving = |room: usize| {
        settled
            .settling
            .rooms
            .get(room)
            .copied()
            .flatten()
            .filter(|settling| !settled.settling.enough && settling.share < 1.0)
    };
    let (mut guesses, mut measured, mut unclear) = (Vec::new(), Vec::new(), Vec::new());
    for room in advice::order(settled) {
        let still_moving = |expected: f64| -> String {
            match moving(room) {
                Some(settling) if settling.to_go * expected > 0.0 => format!(
                    ". But it was still getting {} by itself, about {} to go: wait until the run \
                     is settled enough before moving it",
                    if expected < 0.0 { "cooler" } else { "warmer" },
                    escape(&format_spread(settling.to_go.abs()))
                ),
                _ => String::new(),
            }
        };
        let label = view.rooms[room];
        let name = escape(label.name);
        let what = label.valve();
        let from = view.run.settings[room];
        let item = match view.next(room) {
            Next::Keep => continue,
            Next::Set(Change {
                from,
                to,
                expected,
                basis,
            }) => {
                match basis {
                    Basis::Guess => guesses.push(room),
                    Basis::Measured(runs) => measured.push((room, runs)),
                    Basis::Unclear(runs) => unclear.push((room, runs)),
                }
                let (from, to) = match (from, to) {
                    (Setting::Flow(from), Setting::Flow(to)) => {
                        (format!("{from:.1}"), format!("{to:.1} l/min"))
                    }
                    (from, to) => (from.to_string(), to.to_string()),
                };
                format!(
                    "<strong>{name}</strong>: {what} from {} to <strong>{}</strong>{}{}",
                    escape(&from),
                    escape(&to),
                    if to == "N" { ", fully open" } else { "" },
                    if expected.abs() >= 0.05 {
                        format!(
                            " - about {} {}",
                            escape(&format_spread(expected.abs())),
                            if *expected < 0.0 { "cooler" } else { "warmer" }
                        )
                    } else {
                        String::new()
                    },
                ) + if label.heating == Heating::Underfloor && *expected > 0.0 {
                    ", if the loop gets that far"
                } else {
                    ""
                } + &still_moving(*expected)
            }
            Next::AtLimit => {
                let warmer = view.above(room) < 0.0;
                let end = match (from, warmer) {
                    (Some(Setting::Flow(flow)), true) => {
                        format!("its loop is at {flow:.1} l/min, as far as this report goes")
                    }
                    (Some(Setting::Flow(_)), false) => "its loop is at its lowest flow".to_string(),
                    (_, true) => "its valve is fully open already, at N".to_string(),
                    (_, false) => {
                        "its valve is at its lowest presetting already, 1: a radiator this much \
                         too big for its room is held back by its thermostat head once the \
                         balancing is done"
                            .to_string()
                    }
                };
                format!(
                    "<strong>{name}</strong>: {} - {end}",
                    if warmer { "short" } else { "too warm" }
                )
            }
            Next::Unknown => format!(
                "<strong>{name}</strong>: {} - no run says where its {what} is set; add it to \
                 the run's settings",
                view.action(room)
            ),
        };
        items.push(item);
    }
    if items.is_empty() {
        return String::new();
    }
    let mut html = String::from("<div class=\"next\"><h4>Set for the next run</h4><ul>");
    for item in &items {
        let _ = write!(html, "<li>{item}</li>");
    }
    html.push_str("</ul>");
    let names = |rooms: &[usize]| -> String {
        let names: Vec<String> = rooms
            .iter()
            .map(|room| view.rooms[*room].name.to_string())
            .collect();
        escape(&joined(&names))
    };
    if !measured.is_empty() {
        // Rooms read from the same runs together.
        let mut groups: Vec<(&Vec<usize>, Vec<usize>)> = Vec::new();
        for (room, runs) in &measured {
            match groups.iter_mut().find(|(known, _)| known == runs) {
                Some((_, rooms)) => rooms.push(*room),
                None => groups.push((runs, vec![*room])),
            }
        }
        let read: Vec<String> = groups
            .iter()
            .map(|(runs, rooms)| {
                let names: Vec<String> = rooms
                    .iter()
                    .map(|room| view.rooms[*room].name.to_string())
                    .collect();
                format!("{} from {}", joined(&names), runs_in_words(runs))
            })
            .collect();
        let _ = write!(
            html,
            "<p class=\"note\">Read from how each room settled at its settings so far, against \
             {}: {}.</p>",
            escape(view.rooms[settled.reference].name),
            escape(&joined(&read))
        );
    }
    for (room, runs) in &unclear {
        let _ = write!(
            html,
            "<p class=\"caution\">{} settled in {} as no {} moves a room - too little, too far \
             or the wrong way - so its suggestion is a first guess again. Was its setting really \
             changed, and is it written down as it is?</p>",
            escape(view.rooms[*room].name),
            escape(&runs_in_words(runs)),
            view.rooms[*room].valve()
        );
    }
    if !guesses.is_empty() {
        let one = guesses.len() == 1;
        let heated = |heating: Heating| {
            guesses
                .iter()
                .any(|room| view.rooms[*room].heating == heating)
        };
        let (radiators, floors) = (heated(Heating::Radiator), heated(Heating::Underfloor));
        let radiator = format!(
            "a radiator's water cooling by {} of the supply's excess over the room with its valve \
             at N",
            percent(ASSUMED_RADIATOR_COOLING)
        );
        let floor = format!("a floor's by {} at 1 l/min", percent(ASSUMED_LOOP_COOLING));
        let _ = write!(
            html,
            "<p class=\"note\">{} {}: until a {} has run at two settings, how \
             strongly it moves its room is not known. It is taken to act strongly - {} - so a \
             step falls short rather than overshooting. The next run shows how far the room \
             moved, and the suggestion after it is read from that.</p>",
            names(&guesses),
            if one {
                "is a first guess"
            } else {
                "are first guesses"
            },
            match (radiators, floors) {
                (true, true) => "valve or loop",
                (false, true) => "loop",
                _ => "valve",
            },
            match (radiators, floors) {
                (true, true) => format!("{radiator}, {floor}"),
                (false, true) => floor.replacen("a floor's", "a floor's water cooling", 1),
                _ => radiator,
            }
        );
    }
    html.push_str("</div>");
    html
}

/// `run 2`, `runs 1 and 2`.
fn runs_in_words(runs: &[usize]) -> String {
    let numbers: Vec<String> = runs.iter().map(usize::to_string).collect();
    format!(
        "{} {}",
        if runs.len() == 1 { "run" } else { "runs" },
        joined(&numbers)
    )
}

/// `25%`.
fn percent(share: f64) -> String {
    format!("{:.0}%", share * 100.0)
}

/// `valves`, `loops`, `valves and loops`.
fn plural(valves: &str) -> String {
    match valves {
        "valve and loop" => "valves and loops".to_string(),
        other => format!("{other}s"),
    }
}

/// How far from the reference a room settled: `1.9 K` above it, `-2.5 K` below.
fn format_from_reference(kelvin: f64) -> String {
    if kelvin < -0.05 {
        format_kelvin(kelvin)
    } else {
        format_spread(kelvin)
    }
}

/// The two verdicts of a settled run: the spread, for the valves, and the level, for the
/// Heizkurve.
fn verdicts(view: &View<'_>, heizkurve: Heizkurve, settings: Settings, together: bool) -> String {
    let reading = view.settled;
    let tolerance = format_spread(settings.tolerance);
    let reference = view.reference();
    let name = escape(reference.name);
    let phrase = view.phrase();
    let floors = view
        .members
        .iter()
        .any(|room| view.rooms[*room].heating == Heating::Underfloor);
    let radiators = view
        .members
        .iter()
        .any(|room| view.rooms[*room].heating == Heating::Radiator);
    let mut html = String::from("<div class=\"verdicts\">");

    // The spread: what the valves are for.
    let _ = write!(
        html,
        "<div class=\"verdict\"><h3>Spread <span class=\"figure\">{}</span></h3>",
        escape(&format_spread(reading.spread))
    );
    let names = |rooms: &[usize]| -> String {
        let names: Vec<String> = rooms
            .iter()
            .map(|room| view.rooms[*room].name.to_string())
            .collect();
        joined(&names)
    };
    if reading.balanced() {
        let _ = write!(
            html,
            "<p><strong>Balanced{}.</strong> Every {}room settled within {tolerance} of {name}, \
             {phrase}. Leave the {} as they are.</p>",
            if reading.short.is_empty() {
                String::new()
            } else {
                format!(", but for {}", escape(&names(&reading.short)))
            },
            if reading.short.is_empty() {
                ""
            } else {
                "other "
            },
            match (radiators, floors) {
                (true, true) => "valves and loops",
                (false, true) => "loops",
                _ => "valves",
            }
        );
    } else {
        if !reading.throttle.is_empty() {
            let throttled: Vec<String> = reading
                .throttle
                .iter()
                .enumerate()
                .map(|(index, room)| {
                    format!(
                        "<strong>{}</strong> ({}{})",
                        escape(view.rooms[*room].name),
                        escape(&format_spread(view.above(*room))),
                        if index == 0 {
                            format!(" above {name}")
                        } else {
                            String::new()
                        }
                    )
                })
                .collect();
            let throttled_floor = reading
                .throttle
                .iter()
                .any(|room| view.rooms[*room].heating == Heating::Underfloor);
            let _ = write!(
                html,
                "<p>Throttle {}{}. A room within {tolerance} of {name} stays as it is.{}</p>",
                joined(&throttled),
                if throttled.len() > 1 {
                    ", the furthest first"
                } else {
                    ""
                },
                match (throttled_floor, radiators) {
                    (true, true) => {
                        " A floor is throttled at its loop's flow meter on the manifold, a \
                         radiator at its valve."
                    }
                    (true, false) =>
                        " A floor is throttled at its loop's flow meter on the manifold.",
                    _ => "",
                }
            );
        }
        if !reading.open.is_empty() {
            let opened: Vec<String> = reading
                .open
                .iter()
                .map(|room| {
                    format!(
                        "<strong>{}</strong> ({} below {name})",
                        escape(view.rooms[*room].name),
                        escape(&format_spread(view.above(*room)))
                    )
                })
                .collect();
            let _ = write!(
                html,
                "<p>Open the floor loop of {} further, at its flow meter or its return \
                 temperature limiter. The curve is set for the radiators; a floor is brought up \
                 to them at its loop, not by raising the curve - and one open all the way \
                 already is too small to keep up with them at this curve.</p>",
                joined(&opened)
            );
        }
        match (
            view.to(reading.reference),
            view.run.settings[reading.reference],
        ) {
            (Some(to), Some(from)) => {
                let _ = write!(
                    html,
                    "<p>{name}, {phrase}, gets its {} fully open again: from {} to {to}.</p>",
                    reference.valve(),
                    escape(&from.to_string())
                );
            }
            (None, Some(Setting::Preset(presetting))) => {
                let _ = write!(
                    html,
                    "<p>{name}, {phrase}, has its valve at {}.</p>",
                    escape(&Setting::Preset(presetting).to_string())
                );
            }
            (None, Some(Setting::Open)) => {
                let _ = write!(
                    html,
                    "<p>{name}, {phrase}, keeps its valve fully open, at N.</p>"
                );
            }
            _ => {
                let _ = write!(
                    html,
                    "<p>{name}, {phrase}, keeps its {} fully open - open it again if it was \
                     throttled.</p>",
                    reference.valve()
                );
            }
        }
    }
    // The rooms listed as undersupplied: short of their targets, or keeping up after all.
    if !reading.short.is_empty() {
        let short: Vec<String> = reading
            .short
            .iter()
            .enumerate()
            .map(|(index, room)| {
                format!(
                    "<strong>{}</strong> ({}{})",
                    escape(view.rooms[*room].name),
                    escape(&format_spread(view.above(*room))),
                    if index == 0 {
                        format!(" below {name}")
                    } else {
                        String::new()
                    }
                )
            })
            .collect();
        let one = short.len() == 1;
        let _ = write!(
            html,
            "<p>{} {} listed as undersupplied, so the curve is not raised for {}: once it puts \
             {name} on its target, {} about that far short of {} own, {} fully open. {} would \
             bring {} up - or a warmer curve, for every room.</p>",
            joined(&short),
            if one { "is" } else { "are" },
            if one { "it" } else { "them" },
            if one { "it stays" } else { "they stay" },
            if one { "its" } else { "their" },
            if one { "its valve" } else { "valves" },
            if one {
                "A bigger radiator"
            } else {
                "Bigger radiators"
            },
            if one { "it" } else { "them" }
        );
    }
    let keeping_up: Vec<usize> = reading
        .undersupplied
        .iter()
        .copied()
        .filter(|room| !reading.short.contains(room))
        .collect();
    if !keeping_up.is_empty() {
        let _ = write!(
            html,
            "<p class=\"note\">{} {} listed as undersupplied, but kept up at this curve: within \
             {tolerance} of {name} or above.</p>",
            escape(&names(&keeping_up)),
            if keeping_up.len() == 1 { "is" } else { "are" }
        );
    }
    if !reading.balanced() && view.settled.outside > MILD {
        let _ = write!(
            html,
            "<p class=\"note\">A mild run, at {}. The spread between the rooms shifts with the \
             weather, and the valves have to suit the cold, when every room needs all its \
             heating and no thermostat can make up for a valve: throttle by a run below {}{}. A \
             mild run is worth most for the slope of the Heizkurve.</p>",
            escape(&format_celsius(view.settled.outside)),
            escape(&format_celsius(MILD)),
            if view.has_settings() {
                ", so this one suggests no new settings"
            } else {
                ""
            }
        );
    }
    if let Some(below) = reading.far_below {
        let check = match reference.heating {
            Heating::Radiator => {
                "check its radiator gets hot all over, is bled, and its valve really is open: a \
                 radiator too small for its room cannot be balanced up to the others"
            }
            Heating::Underfloor => {
                "check its loop is bled, its flow meter shows flow and its actuator really is \
                 open: a floor too small for its room cannot be balanced up to the others"
            }
        };
        let _ = write!(
            html,
            "<p class=\"caution\">{name} sits {} below the next coldest room. Before the curve \
             is raised for it alone, {check}. If it is just too small for the supply you want, \
             list it as undersupplied in the runs file.</p>",
            escape(&format_spread(below))
        );
    }
    html.push_str(&next_settings(view));
    html.push_str("</div>");

    // The level: what the Heizkurve is for.
    let change = reading.curve;
    let _ = write!(
        html,
        "<div class=\"verdict\"><h3>Heizkurve <span class=\"figure\">{}</span></h3>",
        escape(&format_kelvin(-change.rooms))
    );
    let deviation = -change.rooms;
    if change.fits {
        let _ = write!(
            html,
            "<p><strong>The curve fits.</strong> {name}, {phrase}, settled within {tolerance} \
             of it ({}). Leave the curve as it is.</p>",
            escape(&format_kelvin(deviation))
        );
    } else {
        let (verb, how) = if change.rooms < 0.0 {
            ("Lower", "gives more than the rooms need")
        } else {
            ("Raise", "gives too little")
        };
        let niveau = curve::round_niveau(heizkurve.niveau + change.niveau);
        let step = if niveau != heizkurve.niveau {
            format!(
                "{verb} the Niveau by about {} K, from {} to <strong>{}</strong> - or the \
                 Raumsoll by {}, which moves the supply as far",
                escape(&format!("{:.0}", (niveau - heizkurve.niveau).abs())),
                escape(&format_niveau(heizkurve.niveau)),
                escape(&format_niveau(niveau)),
                escape(&format_spread(change.raumsoll.abs()))
            )
        } else {
            format!(
                "That is less than a whole step of the Niveau: {} the Raumsoll by {} instead",
                verb.to_lowercase(),
                escape(&format_spread(change.raumsoll.abs()))
            )
        };
        let _ = write!(
            html,
            "<p>Even {name}, {phrase}, settled {} {} it: the curve {how}. {step}; every room \
             moves with it, by about {}.</p>\
             <p class=\"note\">The curve gave about {} at {} outside; {} would have put {name} \
             on its target.</p>",
            escape(&format_spread(deviation.abs())),
            if deviation > 0.0 { "above" } else { "below" },
            escape(&format_spread(change.rooms.abs())),
            escape(&format_celsius(reading.supply.round())),
            escape(&format_celsius(view.settled.outside)),
            escape(&format_celsius(reading.needed.round())),
        );
        if together {
            html.push_str(
                "<p class=\"note\">One run tells the curve's level at its own outside \
                 temperature only; the Heizkurve section below reads the runs together, slope \
                 and all.</p>",
            );
        }
    }
    // What setting the curve for the reference room costs every room.
    if let Some(cost) = reading.cost {
        let next = escape(view.rooms[cost.next].name);
        if cost.supply < 0.5 {
            let _ = write!(
                html,
                "<p class=\"note\">{name} sets the curve at next to no cost: {next}, the next \
                 coldest it could be set for, would need about as much supply.</p>"
            );
        } else {
            let _ = write!(
                html,
                "<p class=\"cost\">{name} sets the curve: {next}, the next coldest it could be \
                 set for, would be on its target with about <strong>{} less supply</strong> - \
                 what {name} costs every room.{}</p>",
                escape(&format_spread(cost.supply)),
                if cost.supply >= COSTLY
                    && view.rooms[reading.reference].heating == Heating::Radiator
                {
                    format!(
                        " If {name}'s radiator is too small for the supply you want, list it as \
                         undersupplied in the runs file: the curve is then set for the others, \
                         and the report says how far short {name} stays."
                    )
                } else {
                    String::new()
                }
            );
        }
    }
    html.push_str("</div></div>");
    if !change.fits && !reading.balanced() && reading.outside <= MILD {
        let _ = write!(
            html,
            "<p class=\"note\">Both at once is fine: the curve moves every room alike, a {} only \
             its own room. The next run shows whether it was enough.</p>",
            match (radiators, floors) {
                (true, true) => "valve or a loop",
                (false, true) => "loop",
                _ => "valve",
            }
        );
    }
    html
}

/// What a run that has not settled waits for.
fn waiting(result: &RunResult) -> String {
    let days = result.min_days;
    let still_going = result.still_going();
    let floors = " Old walls and heated floors hold days of heat, so a room can creep on a \
                  little each day long after the valves were opened: that many days show it.";
    let text = match &result.status {
        Status::TooShort => format!(
            "{} whole day{} so far. A run is read over {} whole days at least, after the day or \
             so the house takes to find its level{}.{floors}",
            capitalised(&in_words(result.days.len())),
            if result.days.len() == 1 { "" } else { "s" },
            in_words(days),
            if still_going {
                ": keep the conditions and read again tomorrow"
            } else {
                ""
            }
        ),
        Status::NotRecorded => match result.record_ends {
            Some(end) => format!(
                "No day of the run is on record yet: the database ends on {}. Read again on a \
                 fresh copy once a day of it has passed.",
                escape(&day_month(end))
            ),
            None => "No day of the run is on record yet.".to_string(),
        },
        Status::DataMissing | Status::Read { .. } => String::new(),
    };
    format!("<div class=\"verdict waiting\"><p>{text}</p></div>")
}

/// `85%`: how settled a run is, never rounded up to a whole run settled.
fn settled_percent(share: f64) -> String {
    format!("{:.0}%", (share * 100.0).floor())
}

/// For a run settled outright, how far its slowest room had come by its curve, and that it
/// counts all the same where that is short of what counts a run still settling.
fn curve_slowest(settled: &Settled, rooms: &[Label<'_>], settings: Settings) -> String {
    let settling = &settled.settling;
    if settling.share < 1.0 {
        return String::new();
    }
    let Some((room, slowest)) = settling
        .curve_slowest
        .and_then(|room| Some((room, settling.rooms[room]?)))
    else {
        return String::new();
    };
    format!(
        " - by how it was slowing, {} got within about {} of where it settles{}",
        rooms[room].name,
        format_spread(slowest.curve_to_go.abs()),
        if settling.curve_share < settings.min_settled - 1e-9 {
            format!(
                "; its daily means within {}, the run counts all the same",
                format_spread(settings.settled_within)
            )
        } else {
            String::new()
        }
    )
}

/// `5 settled days, 92% of the way`, `3 days, 85% settled`: the days a run is read over,
/// and how settled they are - for a run settled outright, how far its rooms had come by
/// their curves.
fn days_read(settled: &Settled) -> String {
    let days = format!(
        "{} {}day{}",
        settled.days,
        if settled.settling.share >= 1.0 {
            "settled "
        } else {
            ""
        },
        if settled.days == 1 { "" } else { "s" }
    );
    if settled.settling.share >= 1.0 {
        format!(
            "{days}, {} of the way",
            settled_percent(settled.settling.curve_share)
        )
    } else {
        format!(
            "{days}, {} settled",
            settled_percent(settled.settling.share)
        )
    }
}

/// How settled a run that has not settled all the way was: how far its slowest room still
/// had to go, and its widest room's range over the days read, against the share that counts.
fn settling_note(
    result: &RunResult,
    settled: &Settled,
    rooms: &[Label<'_>],
    settings: Settings,
) -> String {
    let settling = &settled.settling;
    let (Some(slowest), Some(widest)) = (settling.slowest, settling.widest) else {
        return String::new();
    };
    let (Some(slow), Some(wide)) = (settling.rooms[slowest], settling.rooms[widest]) else {
        return String::new();
    };
    let share = settled_percent(settling.share);
    let enough = settled_percent(settings.min_settled);
    let first = result.days.first().map(|day| day.date);
    let got = format!(
        "<strong>{share} settled.</strong> By how it was slowing, <strong>{}</strong> got within \
         about {} of where it settles, still getting {}: {share} of the way from {}.",
        escape(rooms[slowest].name),
        escape(&format_spread(slow.to_go.abs())),
        if slow.to_go < 0.0 { "cooler" } else { "warmer" },
        escape(&first.map(day_month).unwrap_or_default())
    );
    let moved = format!(
        " {} daily means still lay {} apart over the {} days read{}.",
        escape(&format!("{}'s", rooms[widest].name)),
        escape(&format_spread(wide.range)),
        in_words(settled.days),
        if widest == slowest {
            String::new()
        } else {
            format!(", {} of the way there", settled_percent(wide.share))
        }
    );
    let floors = " Old walls and heated floors hold days of heat, so a room can creep on a \
                  little each day long after the valves were opened.";
    // When the run would count, by the curve the slowest room follows.
    let counts = slow
        .counts_on(settled.days, settings.min_settled)
        .zip(first)
        .map(|(day, first)| day_month(first + chrono::Days::new(day as u64)))
        .filter(|_| !settling.enough);
    let (class, text) = if settling.enough {
        (
            "verdict settling",
            format!(
                "{got}{moved} {enough} is enough: the run counts towards the Heizkurve and how \
                 the valves act. Its figures are where the rooms were, the last of the way still \
                 to come."
            ),
        )
    } else if result.still_going() {
        (
            "verdict settling waiting",
            format!(
                "{got}{moved} Keep the conditions and read again tomorrow: the run counts towards \
                 the Heizkurve and how the valves act once every room has come {enough} of the \
                 way - once {}'s mean over the days read is inside the corridor{}. What it says \
                 so far is below.{floors}",
                escape(rooms[slowest].name),
                counts
                    .map(|day| format!(", about {} by how it was slowing", escape(&day)))
                    .unwrap_or_default()
            ),
        )
    } else {
        (
            "verdict settling waiting",
            format!(
                "{got}{moved} The run ended short of the {enough} that counts, so it does not count \
                 towards the Heizkurve or how the valves act; what it says is below all the same. \
                 Repeat it for longer to count it.{floors}"
            ),
        )
    };
    format!(
        "<div class=\"{class}\"><div class=\"settling-text\"><p>{text}</p></div>\
         <figure class=\"settling-figure\">{}<ul class=\"key\"><li><span class=\"swatch \
         means\" aria-hidden=\"true\"></span>{}'s daily means, filled on the days read</li>\
         <li><span class=\"swatch reading\" aria-hidden=\"true\"></span>Their mean over the days \
         read</li><li><span class=\"swatch fit\" aria-hidden=\"true\"></span>The curve they \
         follow</li><li><span class=\"swatch corridor\" aria-hidden=\"true\"></span>{enough} of \
         the way to where it settles</li></ul></figure></div>",
        settling_chart(result, settled, slowest, rooms[slowest].name, settings),
        escape(rooms[slowest].name)
    )
}

// The settling chart's geometry, in user units; the viewBox scales to its column.
const SETTLING_WIDTH: f64 = 440.0;
const SETTLING_LEFT: f64 = 42.0;
const SETTLING_RIGHT: f64 = 24.0;
const SETTLING_TOP: f64 = 26.0;
const SETTLING_HEIGHT: f64 = 160.0;
const SETTLING_BOTTOM: f64 = 28.0;

/// A room's daily means against its target from the run's first day on, the curve they
/// follow - on past the last day, to the day the run would count - and the corridor the
/// run's reading has to reach for it to count: `min_settled` of the way to where the room
/// settles, on either side of it.
fn settling_chart(
    result: &RunResult,
    settled: &Settled,
    room: usize,
    name: &str,
    settings: Settings,
) -> String {
    let (Some(settling), Some(first)) = (
        settled.settling.rooms[room],
        result.days.first().map(|day| day.date),
    ) else {
        return String::new();
    };
    let target = result.run.targets[room];
    let means: Vec<f64> = result
        .days
        .iter()
        .filter_map(|day| day.rooms[room])
        .map(|mean| mean - target)
        .collect();
    if means.is_empty() {
        return String::new();
    }
    let last = means.len() - 1;
    let from = match result.status {
        Status::Read { from } => from,
        _ => last + 1 - settled.days.min(last + 1),
    };
    // The curve on to the day the run would count, two weeks at most, two days at least.
    let counts = settling
        .counts_on(settled.days, settings.min_settled)
        .filter(|day| *day > last && *day <= last + 14);
    let end = counts.unwrap_or(last).max(last + 2);
    let curve = |day: f64| {
        settling.settles_at - target
            + (settling.first - settling.settles_at) * settling.ratio.powf(day)
    };
    let half = (1.0 - settings.min_settled) * (settling.first - settling.settles_at).abs();
    let (low, high) = (
        settling.settles_at - target - half,
        settling.settles_at - target + half,
    );

    // Every value drawn, the target among them.
    let mut values: Vec<f64> = means.clone();
    values.extend((0..=end).map(|day| curve(day as f64)));
    values.extend([low, high, 0.0]);
    let (mut bottom, mut top) = values
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
            (low.min(*value), high.max(*value))
        });
    let pad = ((top - bottom) * 0.08).max(0.1);
    (bottom, top) = (bottom - pad, top + pad);
    let step = [0.1, 0.2, 0.25, 0.5, 1.0, 2.0, 5.0]
        .into_iter()
        .find(|step| (top - bottom) / step <= 5.0)
        .unwrap_or(10.0);
    (bottom, top) = ((bottom / step).floor() * step, (top / step).ceil() * step);

    let width = SETTLING_WIDTH - SETTLING_LEFT - SETTLING_RIGHT;
    let x = |day: f64| SETTLING_LEFT + day / end as f64 * width;
    let y = |kelvin: f64| SETTLING_TOP + (top - kelvin) / (top - bottom) * SETTLING_HEIGHT;
    let height = SETTLING_TOP + SETTLING_HEIGHT + SETTLING_BOTTOM;
    let date = |day: usize| first + chrono::Days::new(day as u64);
    let right = SETTLING_WIDTH - SETTLING_RIGHT;

    let mut svg = format!(
        "<svg class=\"settling-chart\" viewBox=\"0 0 {SETTLING_WIDTH:.0} {height:.0}\" \
         role=\"img\" aria-label=\"{}\"><g class=\"grid\">",
        escape(&format!(
            "{name} against its target, day by day: {} on {}, {} on {}, heading for {}; the run \
             counts within {} of that",
            format_kelvin(means[0]),
            day_month(first),
            format_kelvin(means[last]),
            day_month(date(last)),
            format_kelvin(settling.settles_at - target),
            format_spread(half)
        ))
    );
    let ticks = ((top - bottom) / step).round() as i64;
    for tick in 0..=ticks {
        let kelvin = bottom + tick as f64 * step;
        let _ = write!(
            svg,
            "<line x1=\"{SETTLING_LEFT:.1}\" x2=\"{right:.1}\" y1=\"{0:.1}\" y2=\"{0:.1}\"/>\
             <text class=\"tick\" x=\"{1:.1}\" y=\"{2:.1}\" text-anchor=\"end\">{3}</text>",
            y(kelvin),
            SETTLING_LEFT - 6.0,
            y(kelvin) + 4.0,
            if kelvin.abs() < 1e-9 {
                "target".to_string()
            } else {
                escape(&format_kelvin_tick(kelvin))
            }
        );
    }
    svg.push_str("</g>");

    // The corridor, and the target.
    let _ = write!(
        svg,
        "<rect class=\"corridor-band\" x=\"{SETTLING_LEFT:.1}\" y=\"{:.1}\" width=\"{width:.1}\" \
         height=\"{:.1}\"/>",
        y(high),
        (y(low) - y(high)).max(0.0)
    );
    for kelvin in [high, low] {
        let _ = write!(
            svg,
            "<line class=\"corridor\" x1=\"{SETTLING_LEFT:.1}\" x2=\"{right:.1}\" \
             y1=\"{0:.1}\" y2=\"{0:.1}\"/>",
            y(kelvin)
        );
    }
    let _ = write!(
        svg,
        "<line class=\"target\" x1=\"{SETTLING_LEFT:.1}\" x2=\"{right:.1}\" y1=\"{0:.1}\" \
         y2=\"{0:.1}\"/>",
        y(0.0)
    );
    // The corridor's label at its start, on the side the room does not come from: clear
    // of the room's first days, and of the day the run would count at the far end.
    let from_above = settling.first > settling.settles_at;
    let _ = write!(
        svg,
        "<text class=\"label\" x=\"{:.1}\" y=\"{:.1}\">{} of the way</text>",
        SETTLING_LEFT + 6.0,
        if from_above {
            y(low) + 13.0
        } else {
            y(high) - 5.0
        },
        escape(&settled_percent(settings.min_settled))
    );

    // The curve the days follow, on past the last.
    let samples = end * 4;
    let fit: Vec<String> = (0..=samples)
        .map(|sample| {
            let day = sample as f64 / 4.0;
            format!("{:.1},{:.1}", x(day), y(curve(day)))
        })
        .collect();
    let _ = write!(svg, "<path class=\"fit\" d=\"M{}\"/>", fit.join(" L"));
    if let Some(day) = counts {
        let _ = write!(
            svg,
            "<line class=\"counts-line\" x1=\"{0:.1}\" x2=\"{0:.1}\" y1=\"{1:.1}\" \
             y2=\"{2:.1}\"/><text class=\"label\" x=\"{3:.1}\" y=\"{4:.1}\" \
             text-anchor=\"end\">counts {5}</text>",
            x(day as f64),
            SETTLING_TOP,
            SETTLING_TOP + SETTLING_HEIGHT,
            x(day as f64) - 4.0,
            SETTLING_TOP + 12.0,
            escape(&day_month(date(day)))
        );
    }

    // The days on record, each with its readout.
    let points: Vec<String> = means
        .iter()
        .enumerate()
        .map(|(day, kelvin)| format!("{:.1},{:.1}", x(day as f64), y(*kelvin)))
        .collect();
    let _ = write!(
        svg,
        "<polyline class=\"means\" points=\"{}\"/>",
        points.join(" ")
    );
    let slot = width / end as f64;
    // Their mean over the days read, across them: the figure the room is read at, which has
    // to reach the corridor for the run to count.
    if let Some(reading) = settled.rooms[room] {
        let (start, stop) = if from == last {
            (x(last as f64) - slot / 4.0, x(last as f64) + slot / 4.0)
        } else {
            (x(from as f64), x(last as f64))
        };
        let _ = write!(
            svg,
            "<line class=\"reading\" x1=\"{start:.1}\" x2=\"{stop:.1}\" y1=\"{0:.1}\" \
             y2=\"{0:.1}\"/>",
            y(reading.deviation)
        );
    }
    for (day, kelvin) in means.iter().enumerate() {
        let _ = write!(
            svg,
            "<g class=\"slot\"><rect class=\"hit\" x=\"{:.1}\" y=\"{SETTLING_TOP:.1}\" \
             width=\"{slot:.1}\" height=\"{SETTLING_HEIGHT:.1}\"/><circle class=\"{}\" \
             cx=\"{:.1}\" cy=\"{:.1}\" r=\"4\"/><text class=\"readout\" \
             x=\"{SETTLING_LEFT:.1}\" y=\"14\">{}</text></g>",
            (x(day as f64) - slot / 2.0).max(SETTLING_LEFT - slot / 2.0),
            if day >= from { "day read" } else { "day" },
            x(day as f64),
            y(*kelvin),
            escape(&format!(
                "{}: {}, {} against its target",
                day_month(date(day)),
                table_celsius(kelvin + target),
                format_kelvin(*kelvin)
            ))
        );
    }
    // The days along the bottom, every other one where they would crowd.
    let every = if end > 8 { 2 } else { 1 };
    for day in (0..=end).step_by(every) {
        let _ = write!(
            svg,
            "<text class=\"tick\" x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{}</text>",
            x(day as f64),
            SETTLING_TOP + SETTLING_HEIGHT + 18.0,
            escape(&day_month(date(day)))
        );
    }
    svg.push_str("</svg>");
    svg
}

/// The key above a run's chart.
fn deviation_key(view: &View<'_>, tolerance: f64) -> String {
    format!(
        "<ul class=\"key\"><li><span class=\"swatch warm\" aria-hidden=\"true\"></span>Above its \
         target</li><li><span class=\"swatch cool\" aria-hidden=\"true\"></span>Below its target\
         </li><li><span class=\"swatch band\" aria-hidden=\"true\"></span>Within {} of {}, {}\
         </li><li><span class=\"swatch reference\" aria-hidden=\"true\"></span>Where the curve \
         puts {}</li></ul>",
        escape(&format_spread(tolerance)),
        escape(view.reference().name),
        if view.mixed {
            "the coldest radiator room"
        } else {
            "the coldest"
        },
        escape(view.reference().name)
    )
}

// The deviation chart's geometry, in user units; the viewBox scales to the panel.
const CHART_WIDTH: f64 = 880.0;
const LABEL_WIDTH: f64 = 200.0;
const CHART_RIGHT: f64 = 48.0;
const CHART_TOP: f64 = 40.0;
const READOUT_BASELINE: f64 = 14.0;
const ROW: f64 = 30.0;
const BAR: f64 = 14.0;
const CHART_BOTTOM: f64 = 30.0;
const RADIUS: f64 = 4.0;

/// Every room as a bar from its target, the reference room's deviation marked
/// by a dashed line - where the curve puts every room - and the band within the tolerance
/// of it shaded: a bar reaching past the band is a valve or a loop to set.
fn deviation_chart(view: &View<'_>, tolerance: f64) -> String {
    let shown: Vec<(usize, f64, f64)> = view
        .members
        .iter()
        .filter_map(|room| {
            view.settled.rooms[*room].map(|result| (*room, result.deviation, result.temperature))
        })
        .collect();
    let lowest = -view.settled.curve.rooms;
    let band_low = if view.mixed {
        lowest - tolerance
    } else {
        lowest
    };
    let (mut low, mut high) = (0.0_f64.min(band_low), 0.0_f64);
    for (_, deviation, _) in &shown {
        low = low.min(*deviation);
        high = high.max(*deviation);
    }
    high = high.max(lowest + tolerance);
    let span = (high - low).max(2.0);
    let step = if span <= 3.0 {
        0.5
    } else if span <= 6.0 {
        1.0
    } else {
        2.0
    };
    let low = ((low - step * 0.6) / step).floor() * step;
    let high = ((high + step * 0.6) / step).ceil() * step;
    let plot = CHART_WIDTH - LABEL_WIDTH - CHART_RIGHT;
    let x = |kelvin: f64| LABEL_WIDTH + (kelvin - low) / (high - low) * plot;
    let height = CHART_TOP + shown.len() as f64 * ROW + CHART_BOTTOM;
    let bottom = CHART_TOP + shown.len() as f64 * ROW;
    let reference = view.reference();

    let mut svg = format!(
        "<svg class=\"deviation-chart\" viewBox=\"0 0 {CHART_WIDTH:.0} {height:.0}\" role=\"img\" \
         aria-label=\"Every room's settled temperature against its target\" \
         preserveAspectRatio=\"xMidYMid meet\">"
    );
    // The band within the tolerance of the reference room, under everything.
    let _ = write!(
        svg,
        "<rect class=\"band\" x=\"{:.1}\" y=\"{CHART_TOP:.1}\" width=\"{:.1}\" height=\"{:.1}\"/>",
        x(band_low),
        x(lowest + tolerance) - x(band_low),
        bottom - CHART_TOP
    );
    svg.push_str("<g class=\"grid\">");
    let mut tick = low;
    while tick <= high + 1e-9 {
        let at = x(tick);
        if tick.abs() > 1e-9 {
            let _ = write!(
                svg,
                "<line x1=\"{at:.1}\" y1=\"{CHART_TOP:.1}\" x2=\"{at:.1}\" y2=\"{bottom:.1}\"/>"
            );
        }
        let label = if tick.abs() < 1e-9 {
            "target".to_string()
        } else {
            format_kelvin_tick(tick)
        };
        let _ = write!(
            svg,
            "<text class=\"tick\" x=\"{at:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{}</text>",
            bottom + 16.0,
            escape(&label)
        );
        tick += step;
    }
    svg.push_str("</g>");
    // The target line, and the reference room's: the curve's part of every bar.
    let _ = write!(
        svg,
        "<line class=\"target\" x1=\"{0:.1}\" y1=\"{CHART_TOP:.1}\" x2=\"{0:.1}\" \
         y2=\"{bottom:.1}\"/><line class=\"reference\" x1=\"{1:.1}\" y1=\"{2:.1}\" x2=\"{1:.1}\" \
         y2=\"{bottom:.1}\"/>",
        x(0.0),
        x(lowest),
        CHART_TOP - 10.0
    );
    let reference_label = format!(
        "{}, {}: {}",
        reference.name,
        if view.mixed {
            "the coldest radiator room"
        } else {
            "the coldest"
        },
        format_kelvin(lowest)
    );
    let anchor = if x(lowest) > LABEL_WIDTH + plot * 0.6 {
        "end"
    } else {
        "start"
    };
    let _ = write!(
        svg,
        "<text class=\"reference-label\" x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"{anchor}\">{}</text>",
        x(lowest) + if anchor == "end" { -4.0 } else { 4.0 },
        CHART_TOP - 2.0,
        escape(&reference_label)
    );

    // One group per room: its hit area, its bar and value, its name, and the readout
    // hovering it shows.
    svg.push_str("<g class=\"series\">");
    for (row, (room, deviation, temperature)) in shown.iter().enumerate() {
        let label = view.rooms[*room];
        let top = CHART_TOP + row as f64 * ROW;
        let y = top + (ROW - BAR) / 2.0;
        let (start, end) = (x(0.0), x(*deviation));
        let class = if *deviation >= 0.0 { "warm" } else { "cool" };
        let mut marks = format!(
            "<rect class=\"hit\" x=\"0\" y=\"{top:.1}\" width=\"{CHART_WIDTH:.0}\" \
             height=\"{ROW:.1}\"/><path class=\"{class}\" d=\"{}\"/>",
            bar(start, end, y, BAR)
        );
        let (value_x, value_anchor) = if *deviation >= 0.0 {
            (end + 5.0, "start")
        } else {
            (end - 5.0, "end")
        };
        let _ = write!(
            marks,
            "<text class=\"value\" x=\"{value_x:.1}\" y=\"{:.1}\" text-anchor=\"{value_anchor}\">\
             {}</text><text class=\"room\" x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{}\
             <tspan class=\"floor\"> {}</tspan></text>",
            y + BAR / 2.0 + 4.0,
            escape(&format_kelvin(*deviation).replace(" K", "")),
            LABEL_WIDTH - 10.0,
            y + BAR / 2.0 + 4.0,
            escape(label.name),
            escape(&view.aside(*room))
        );
        let above = view.above(*room);
        let verdict = match view.action(*room) {
            "open fully" => format!("{}: open its {} fully", view.phrase(), label.valve()),
            "keep fully open" => {
                format!("{}: keep its {} fully open", view.phrase(), label.valve())
            }
            "throttle first" => format!(
                "{} above {}: throttle its {} first",
                format_spread(above),
                reference.name,
                label.valve()
            ),
            "throttle" => format!(
                "{} above {}: throttle its {}",
                format_spread(above),
                reference.name,
                label.valve()
            ),
            "open further" => format!(
                "{} below {}: open its loop further",
                format_spread(above),
                reference.name
            ),
            "short: undersupplied" => format!(
                "{} below {}: short of its target, listed as undersupplied",
                format_spread(above),
                reference.name
            ),
            _ => format!(
                "{} from {}: as it is",
                format_from_reference(above),
                reference.name
            ),
        };
        let _ = write!(
            svg,
            "<g class=\"slot\">{marks}<text class=\"readout\" x=\"{LABEL_WIDTH:.1}\" \
             y=\"{READOUT_BASELINE:.1}\">{}</text></g>",
            escape(&format!(
                "{} / {}: {} against {} - {}, {verdict}{}",
                label.floor,
                label.name,
                format_celsius(*temperature),
                format_celsius(*temperature - deviation),
                format_kelvin(*deviation),
                view.to(*room)
                    .map(|to| format!(", to {to}"))
                    .unwrap_or_default()
            ))
        );
    }
    svg.push_str("</g></svg>");
    svg
}

/// A horizontal bar from `start` to `end`, rounded at the data end and square at the
/// target line, whichever way it points.
fn bar(start: f64, end: f64, y: f64, height: f64) -> String {
    let length = (end - start).abs();
    let radius = RADIUS.min(height / 2.0).min(length);
    let toward = if end >= start { 1.0 } else { -1.0 };
    let shoulder = end - toward * radius;
    let sweep = if end >= start { 1 } else { 0 };
    format!(
        "M{start:.1},{y:.1}H{shoulder:.1}A{radius:.1},{radius:.1} 0 0 {sweep} {end:.1},{:.1}\
         V{:.1}A{radius:.1},{radius:.1} 0 0 {sweep} {shoulder:.1},{:.1}H{start:.1}Z",
        y + radius,
        y + height - radius,
        y + height
    )
}

/// The table twin of the chart: every room, what it settled at and what its valve or loop
/// should do.
fn room_table(view: &View<'_>, targets: &[f64]) -> String {
    let floors = view
        .members
        .iter()
        .any(|room| view.rooms[*room].heating == Heating::Underfloor);
    let settings = view.has_settings();
    // A run not settled all the way says how far every room still had to go.
    let moving = view.settled.settling.share < 1.0;
    let mut html = format!(
        "<div class=\"table-scroll\"><table><caption>Every room's mean over the days read. \
         From {0} is how far above {0}, {1}, it settled, both against their targets: what its \
         {2} is for.{6}{4}</caption><thead><tr><th scope=\"col\">Room</th><th scope=\"col\">\
         {7}</th><th scope=\"col\">Target</th><th scope=\"col\">Against target</th>\
         <th scope=\"col\">From {0}</th>{8}{5}<th scope=\"col\" class=\"text\">{3}</th></tr>\
         </thead><tbody>",
        escape(view.reference().name),
        view.phrase(),
        if floors { "valve or loop" } else { "valve" },
        if settings {
            "Next run"
        } else if floors {
            "Valve or loop"
        } else {
            "Valve"
        },
        if settings {
            " Set is where it was set for the run, a floor loop in l/min."
        } else {
            ""
        },
        if settings {
            "<th scope=\"col\">Set</th>"
        } else {
            ""
        },
        if moving {
            " To go is how far a room still had to go by how it was slowing."
        } else {
            ""
        },
        if moving { "Read at" } else { "Settled at" },
        if moving {
            "<th scope=\"col\">To go</th>"
        } else {
            ""
        }
    );
    let to_go = |room: usize| -> String {
        if !moving {
            return String::new();
        }
        let cell = match view.settled.settling.rooms[room] {
            Some(settling) if settling.share < 1.0 => format_kelvin(settling.to_go),
            _ => "-".to_string(),
        };
        format!("<td>{}</td>", escape(&cell))
    };
    for room in view.members {
        let label = view.rooms[*room];
        let _ = write!(
            html,
            "<tr><th scope=\"row\">{}<span class=\"floor\"> {}</span></th>",
            escape(label.name),
            escape(&view.aside(*room))
        );
        match view.settled.rooms[*room] {
            Some(result) => {
                let action = view.action(*room);
                let next = match (view.next(*room), view.to(*room)) {
                    (_, Some(to)) => format!("{action} → {to}"),
                    (Next::AtLimit, None) => format!("{action}: as far as it goes"),
                    _ => action.to_string(),
                };
                let _ = write!(
                    html,
                    "<td>{}</td><td>{}</td><td>{}</td><td>{}</td>{}{}<td class=\"text{}\">{}\
                     </td></tr>",
                    escape(&table_celsius(result.temperature)),
                    escape(&table_celsius(targets[*room])),
                    escape(&format_kelvin(result.deviation)),
                    escape(&format_from_reference(result.above_reference)),
                    to_go(*room),
                    if settings {
                        format!("<td>{}</td>", escape(&setting_cell(view.run, *room)))
                    } else {
                        String::new()
                    },
                    if action.starts_with("throttle")
                        || action.starts_with("open")
                        || action.starts_with("short")
                    {
                        " act"
                    } else {
                        ""
                    },
                    escape(&next)
                );
            }
            None => {
                let _ = write!(
                    html,
                    "<td>-</td><td>{}</td><td>-</td><td>-</td>{}{}<td class=\"text\">not \
                     recorded</td></tr>",
                    escape(&table_celsius(targets[*room])),
                    if moving { "<td>-</td>" } else { "" },
                    if settings {
                        format!("<td>{}</td>", escape(&setting_cell(view.run, *room)))
                    } else {
                        String::new()
                    }
                );
            }
        }
    }
    html.push_str("</tbody></table></div>");
    html
}

/// Where a room's valve or loop was set in a run, its flow without the unit the column
/// gives: `4`, `N`, `1.5`, `-` for not known.
fn setting_cell(run: &Run, room: usize) -> String {
    match run.settings[room] {
        Some(Setting::Flow(flow)) => format!("{flow:.1}"),
        Some(setting) => setting.to_string(),
        None => "-".to_string(),
    }
}

/// Every day of the run: the outside's mean and every room's against its target, the days
/// the run is read over marked, and a day a thermometer covered too little of shown with
/// it missing. Open while a run has not settled: it is the day-by-day answer to whether it
/// has yet.
fn day_table(
    result: &RunResult,
    rooms: &[Label<'_>],
    targets: &[f64],
    undersupplied: &[usize],
) -> String {
    let from = match result.status {
        Status::Read { from } => Some(from),
        _ => None,
    };
    // Every day read, in order: those that counted, by their place among them, and those
    // a thermometer covered too little of.
    let mut columns: Vec<Column<'_>> = result
        .days
        .iter()
        .enumerate()
        .map(|(index, day)| Column {
            date: day.date,
            outside: Some(day.outside),
            rooms: &day.rooms,
            counted: Some(index),
        })
        .chain(result.missed.iter().map(|day| Column {
            date: day.date,
            outside: day.outside,
            rooms: &day.rooms,
            counted: None,
        }))
        .collect();
    columns.sort_by_key(|column| column.date);
    let class = |counted: Option<usize>| match counted {
        None => " class=\"missed\"",
        Some(index) => settled_class(from, index),
    };
    let mut html = format!(
        "<details class=\"days\"{}><summary>Day by day: {} day{}</summary>\
         <div class=\"table-scroll\"><table><caption>Every room's daily mean against its target, \
         in kelvin, and the outside's in °C.{}{}</caption><thead><tr><th scope=\"col\">Day</th>",
        if from.is_none() { " open" } else { "" },
        columns.len(),
        if columns.len() == 1 { "" } else { "s" },
        if from.is_some() {
            " The marked days are the settled ones the run is read over."
        } else {
            ""
        },
        if result.missed.is_empty() && result.unrecorded.is_empty() {
            ""
        } else {
            " Missing is a thermometer that covered too little of the day."
        }
    );
    for column in &columns {
        let _ = write!(
            html,
            "<th scope=\"col\"{}>{}</th>",
            class(column.counted),
            escape(&day_month(column.date))
        );
    }
    html.push_str("</tr></thead><tbody><tr class=\"outside\"><th scope=\"row\">Outside</th>");
    for column in &columns {
        match column.outside {
            Some(outside) => {
                let _ = write!(
                    html,
                    "<td{}>{}</td>",
                    class(column.counted),
                    escape(&table_celsius(outside))
                );
            }
            None => html.push_str("<td class=\"missing\">missing</td>"),
        }
    }
    html.push_str("</tr>");
    for (room, label) in rooms.iter().enumerate() {
        let _ = write!(
            html,
            "<tr><th scope=\"row\">{}<span class=\"floor\"> {}</span></th>",
            escape(label.name),
            escape(&if undersupplied.contains(&room) {
                format!("{} · undersupplied", label.aside())
            } else {
                label.aside()
            })
        );
        for column in &columns {
            let counted = column.counted;
            match column.rooms[room] {
                Some(mean) => {
                    let deviation = mean - targets[room];
                    let strength = (deviation.abs() / 3.0).min(1.0) * 0.45;
                    let _ = write!(
                        html,
                        "<td class=\"dev {}{}\" style=\"--a:{strength:.2}\" title=\"{}\">{}</td>",
                        if deviation >= 0.0 { "warm" } else { "cool" },
                        if counted.is_some_and(|index| from.is_some_and(|from| index >= from)) {
                            " settled"
                        } else {
                            ""
                        },
                        escape(&table_celsius(mean)),
                        escape(&format_kelvin(deviation).replace(" K", ""))
                    );
                }
                None => html.push_str("<td class=\"missing\">missing</td>"),
            }
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table></div></details>");
    html
}

/// One day of the day-by-day table.
struct Column<'a> {
    date: NaiveDate,
    /// The outside's mean, `None` where its thermometer covered too little of the day.
    outside: Option<f64>,
    /// Every room's mean, `None` where its thermometer did.
    rooms: &'a [Option<f64>],
    /// Its place among the days that counted, `None` for a day a thermometer missed.
    counted: Option<usize>,
}

fn settled_class(from: Option<usize>, index: usize) -> &'static str {
    if from.is_some_and(|from| index >= from) {
        " class=\"settled\""
    } else {
        ""
    }
}

/// What a run with data missing lacks, and what to do about it.
fn missing_box(result: &RunResult, options: &ReportOptions) -> String {
    let rooms: Vec<&str> = options.rooms().iter().map(|room| room.name).collect();
    let mut html = String::from(
        "<div class=\"verdict error\"><p><strong>Data missing: this run is not read.</strong> \
         With a thermometer's day missing, a room's mean is no longer its own, so the run says \
         nothing about the valves or the curve.</p><ul>",
    );
    for line in missing(result, &rooms, options.settings.min_coverage) {
        let _ = write!(html, "<li>{}</li>", escape(&line));
    }
    html.push_str("</ul>");
    if !result.missed.is_empty() || !result.unrecorded.is_empty() {
        let _ = write!(
            html,
            "<p>Check the thermometers named - a flat battery, a lost connection, Home \
             Assistant down. If the missing days lie at the start or the end of the run, move \
             its first_day or last_day past them: {} days are still enough to read it. \
             Otherwise repeat the run.</p>",
            in_words(result.min_days)
        );
    }
    if let (Some(_), Some(last)) = (result.ends_early(), result.run.last_day) {
        let _ = write!(
            html,
            "<p>Take a fresh copy of the database, made after the run's last day, {}.</p>",
            escape(&day_month(last))
        );
    }
    html.push_str("</div>");
    html
}

/// What is missing from a run, a plain sentence each: the days a thermometer covered too
/// little of - days in a row with the same thermometers together - the rooms with no
/// reading at all, and a database that ends before the run did.
pub fn missing(result: &RunResult, rooms: &[&str], min_coverage: f64) -> Vec<String> {
    let mut lines = Vec::new();
    let missed = &result.missed;
    let mut index = 0;
    while index < missed.len() {
        let first = &missed[index];
        let mut last = index;
        while last + 1 < missed.len()
            && missed[last].date.succ_opt() == Some(missed[last + 1].date)
            && missed[last + 1].outside.is_none() == first.outside.is_none()
            && missed[last + 1].short == first.short
        {
            last += 1;
        }
        let mut who: Vec<String> = Vec::new();
        if first.outside.is_none() {
            who.push("the outside thermometer".to_string());
        }
        who.extend(first.short.iter().map(|room| rooms[*room].to_string()));
        lines.push(if last == index {
            format!(
                "{}: {} covered less than {:.0}% of the day",
                day_month(first.date),
                joined(&who),
                min_coverage * 100.0
            )
        } else {
            format!(
                "{} to {}: {} covered less than {:.0}% of each day",
                day_month(first.date),
                day_month(missed[last].date),
                joined(&who),
                min_coverage * 100.0
            )
        });
        index = last + 1;
    }
    if !result.unrecorded.is_empty() {
        let names: Vec<String> = result
            .unrecorded
            .iter()
            .map(|room| rooms[*room].to_string())
            .collect();
        lines.push(format!(
            "{}: no reading on any day of the run",
            joined(&names)
        ));
    }
    if let (Some(end), Some(last)) = (result.ends_early(), result.run.last_day) {
        lines.push(format!(
            "the database ends on {}, before the run's last day, {}",
            day_month(end),
            day_month(last)
        ));
    }
    lines
}

/// What else is worth knowing about a run: weather that would not hold still, and how far
/// a run still going was read.
fn run_notes(result: &RunResult) -> String {
    let mut notes = Vec::new();
    if let Some(range) = result.outside_range
        && range > STEADY_OUTSIDE
    {
        notes.push(format!(
            "The outside's daily means lay {} apart over the run - more than {}: a house follows \
             the weather a day or more behind, so its rooms' figures are worth a little less.",
            format_spread(range),
            format_spread(STEADY_OUTSIDE)
        ));
    }
    let read_to = result.days.last().map(|day| day.date);
    match (read_to, result.until, result.run.last_day) {
        (Some(end), Some(until), Some(last)) => notes.push(format!(
            "Read up to {}, as --to ends the reading on {}; the run goes on to {}.",
            day_month(end),
            day_month(until),
            day_month(last)
        )),
        (Some(end), _, None) => notes.push(format!(
            "Still going: read up to {}, the last day on record.",
            day_month(end)
        )),
        _ => {}
    }
    notes
        .iter()
        .map(|note| format!("<p class=\"note\">{}</p>", escape(note)))
        .collect()
}

/// The Heizkurve the runs ask for, drawn against the ones they ran on.
fn curve_section(reading: &CurveReading, options: &ReportOptions, listed: &[usize]) -> String {
    let mut html = String::from("<section class=\"panel curve\" id=\"curve\"><h2>Heizkurve</h2>");
    let rooms = options.rooms();
    let mixed = options.mixed();
    let now = format!(
        "Neigung {}, Niveau {}",
        format_neigung(reading.now.neigung),
        format_niveau(reading.now.niveau)
    );
    let Some(reference) = reading.reference else {
        let _ = write!(
            html,
            "<p>No run has settled enough yet: the curve is read from what the runs settled \
             enough needed. Set now, in run {}: {}.</p></section>",
            reading.now_run,
            escape(&now)
        );
        return html;
    };
    let reference_name = escape(rooms[reference].name);
    let first = reading.points.first().map_or(0, |point| point.run);
    let _ = write!(
        html,
        "<p>The curve is set for <strong>{reference_name}</strong>: {} in run {first}, the \
         first to settle - with every {} open, as a balancing begins. Its {} stays fully open, \
         every other room is throttled down to it, and what each run needed to put it on target \
         is a point on the curve the house wants.</p>",
        coldest(mixed, !listed.is_empty()),
        options.valves(),
        rooms[reference].valve()
    );
    if mixed {
        html.push_str(
            "<p>The house heats floors as well as radiators. A floor is brought to its target \
             at its loop, and the curve follows the radiators.</p>",
        );
    }
    if !listed.is_empty() {
        let names: Vec<String> = listed
            .iter()
            .map(|room| rooms[*room].name.to_string())
            .collect();
        let one = names.len() == 1;
        let _ = write!(
            html,
            "<p>{} {} listed as undersupplied: the curve is set for the other rooms, and leaves \
             {} short of {} target{}.</p>",
            escape(&joined(&names)),
            if one { "is" } else { "are" },
            if one { "it" } else { "them" },
            if one { "its" } else { "their" },
            if one { "" } else { "s" }
        );
    }
    let text = match &reading.suggestion {
        Suggestion::Waiting => String::new(),
        Suggestion::Level {
            curve: suggested,
            from,
            disagree,
        } => {
            let point = reading
                .points
                .iter()
                .find(|point| point.run == *from)
                .expect("the run the level is read from is a point");
            format!(
                "<p>Run {from}, at {} outside, needed about {} from the curve. At the Neigung set \
                 now, {}, that is <strong>Niveau {}</strong>{}.</p><p>{}</p>",
                escape(&format_celsius(point.outside)),
                escape(&format_celsius(point.needed.round())),
                escape(&format_neigung(reading.now.neigung)),
                escape(&format_niveau(suggested.niveau)),
                if *suggested == reading.now {
                    " - as it is set now"
                } else {
                    ""
                },
                if *disagree {
                    format!(
                        "The runs further apart outside disagree on the slope - they ask for one \
                         no Vitotronic can be set to - so the level alone is read, from the \
                         latest. More runs, {} or more apart outside, settle it.",
                        format_spread(MIN_OUTSIDE_SPREAD)
                    )
                } else {
                    format!(
                        "One outside temperature tells the Niveau only. A run at least {} milder \
                         or colder tells the Neigung as well; the valves can stay as they are \
                         for it.",
                        format_spread(MIN_OUTSIDE_SPREAD)
                    )
                }
            )
        }
        Suggestion::Fit {
            curve: suggested,
            runs,
            outside_spread,
        } => {
            let names: Vec<String> = runs.iter().map(|run| run.to_string()).collect();
            // The slope set against the one the latest run read ran on.
            let read_on = reading
                .points
                .iter()
                .rfind(|point| point.used)
                .map_or(reading.now, |point| point.heizkurve);
            let slope = if suggested.neigung < read_on.neigung {
                format!(
                    "flatter than the Neigung of {} they were read on, which gives too much in \
                     the cold against the mild",
                    format_neigung(read_on.neigung)
                )
            } else if suggested.neigung > read_on.neigung {
                format!(
                    "steeper than the Neigung of {} they were read on, which gives too little \
                     in the cold against the mild",
                    format_neigung(read_on.neigung)
                )
            } else {
                "the slope they were read on".to_string()
            };
            let set = if *suggested == reading.now {
                format!("As set now, in run {}.", reading.now_run)
            } else {
                format!("Set now, in run {}: {}.", reading.now_run, escape(&now))
            };
            format!(
                "<p>Runs {}, {} apart outside, ask for <strong>Neigung {} and Niveau {}</strong> \
                 at a Raumsoll of {}: the curve closest to what each needed - {}. {set}</p>",
                escape(&joined(&names)),
                escape(&format_spread(*outside_spread)),
                escape(&format_neigung(suggested.neigung)),
                escape(&format_niveau(suggested.niveau)),
                escape(&format_celsius(suggested.raumsoll)),
                escape(&slope)
            )
        }
    };
    html.push_str(&text);
    for point in &reading.points {
        if !point.used {
            let _ = write!(
                html,
                "<p>Run {} is left out: {reference_name} was not recorded in it.</p>",
                point.run
            );
        } else if point.above_coldest > options.settings.tolerance {
            let _ = write!(
                html,
                "<p class=\"note\">In run {}, {} settled {} below {reference_name}: a valve \
                 throttled a little too far, or the weather moving the rooms apart - the run says \
                 which to open. The curve is still read for {reference_name}, whose {} stays \
                 fully open.</p>",
                point.run,
                escape(rooms[point.coldest].name),
                escape(&format_spread(point.above_coldest)),
                rooms[reference].valve()
            );
        }
    }
    html.push_str(&curve_key(reading));
    html.push_str(&curve_chart(reading));
    html.push_str(&point_table(reading, &rooms));
    let _ = write!(
        html,
        "<p class=\"note\">The curves are the Vitotronic's: the supply it asks for at every \
         outside temperature, from its Neigung, Niveau and Raumsoll. What a run needed is worked \
         out from the supply it gave and where the reference room settled with it: {}, and the \
         room loses it in step with the outside. An estimate - closest for runs that were close \
         already.</p></section>",
        match rooms[reference].heating {
            Heating::Radiator => {
                "a radiator gives off heat with the water's excess over the room to the power 1.3"
            }
            Heating::Underfloor => {
                "a heated floor gives off heat with the water's excess over the room to the \
                 power of about 1.1, nearly in step"
            }
        }
    );
    html
}

fn suggested(reading: &CurveReading) -> Option<Heizkurve> {
    match &reading.suggestion {
        Suggestion::Waiting => None,
        Suggestion::Level { curve, .. } | Suggestion::Fit { curve, .. } => Some(*curve),
    }
}

fn curve_key(reading: &CurveReading) -> String {
    let mut html = String::from(
        "<ul class=\"key\"><li><span class=\"swatch now\" aria-hidden=\"true\"></span>A curve \
         the runs ran on, Neigung / Niveau</li>",
    );
    match suggested(reading) {
        Some(curve) if curve == reading.now => html.push_str(
            "<li><span class=\"swatch suggested\" aria-hidden=\"true\"></span>Suggested, and \
             set now</li>",
        ),
        Some(_) => html.push_str(
            "<li><span class=\"swatch suggested\" aria-hidden=\"true\"></span>Suggested</li>",
        ),
        None => {}
    }
    html.push_str(
        "<li><span class=\"swatch set\" aria-hidden=\"true\"></span>What a run's curve \
         gave</li><li><span class=\"swatch needed\" aria-hidden=\"true\"></span>What it \
         needed</li>",
    );
    if reading.points.iter().any(|point| !point.used) {
        html.push_str(
            "<li><span class=\"swatch needed open\" aria-hidden=\"true\"></span>Left out: the \
             reference room not recorded</li>",
        );
    }
    html.push_str("</ul>");
    html
}

// The curve chart's geometry.
const CURVE_LEFT: f64 = 52.0;
const CURVE_RIGHT: f64 = 64.0;
const CURVE_TOP: f64 = 34.0;
const CURVE_HEIGHT: f64 = 240.0;
const CURVE_BOTTOM: f64 = 40.0;

/// Supply against outside temperature, colder to the right as a Viessmann chart has it:
/// the curve set now, the one suggested, and what every settled run gave and needed.
fn curve_chart(reading: &CurveReading) -> String {
    let warmest = 20.0_f64.max(
        reading
            .points
            .iter()
            .map(|point| point.outside + 3.0)
            .fold(f64::MIN, f64::max),
    );
    let coldest = (-15.0_f64).min(
        reading
            .points
            .iter()
            .map(|point| point.outside - 3.0)
            .fold(f64::MAX, f64::min),
    );
    let suggested = suggested(reading);
    // Every curve the runs ran on, the one set now among them, and the suggested one over
    // them.
    let mut curves: Vec<(Heizkurve, &str)> = Vec::new();
    for curve in reading
        .points
        .iter()
        .map(|point| point.heizkurve)
        .chain([reading.now])
    {
        if Some(curve) != suggested && !curves.iter().any(|(seen, _)| *seen == curve) {
            curves.push((curve, "now"));
        }
    }
    if let Some(curve) = suggested {
        curves.push((curve, "suggested"));
    }
    let mut top = f64::MIN;
    let mut low = 20.0_f64;
    for (curve, _) in &curves {
        top = top.max(curve.supply(coldest));
        low = low.min(curve.supply(warmest));
    }
    for point in &reading.points {
        top = top.max(point.supply).max(point.needed);
    }
    let low = (low / 10.0).floor() * 10.0;
    let high = ((top + 2.0) / 10.0).ceil() * 10.0;
    let plot_width = CHART_WIDTH - CURVE_LEFT - CURVE_RIGHT;
    let x = |outside: f64| CURVE_LEFT + (warmest - outside) / (warmest - coldest) * plot_width;
    let y = |supply: f64| CURVE_TOP + (high - supply) / (high - low) * CURVE_HEIGHT;
    let height = CURVE_TOP + CURVE_HEIGHT + CURVE_BOTTOM;
    let bottom = CURVE_TOP + CURVE_HEIGHT;

    let mut svg = format!(
        "<svg class=\"curve-chart\" viewBox=\"0 0 {CHART_WIDTH:.0} {height:.0}\" role=\"img\" \
         aria-label=\"The Heizkurve: supply temperature against outside temperature\" \
         preserveAspectRatio=\"xMidYMid meet\"><g class=\"grid\">"
    );
    let mut supply = low;
    while supply <= high + 1e-9 {
        let at = y(supply);
        let _ = write!(
            svg,
            "<line x1=\"{CURVE_LEFT:.1}\" y1=\"{at:.1}\" x2=\"{:.1}\" y2=\"{at:.1}\"/>\
             <text class=\"tick\" x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{supply:.0}</text>",
            CURVE_LEFT + plot_width,
            CURVE_LEFT - 6.0,
            at + 4.0
        );
        supply += 10.0;
    }
    let mut outside = (warmest / 5.0).floor() * 5.0;
    while outside >= coldest - 1e-9 {
        let at = x(outside);
        let _ = write!(
            svg,
            "<line class=\"vertical\" x1=\"{at:.1}\" y1=\"{CURVE_TOP:.1}\" x2=\"{at:.1}\" \
             y2=\"{bottom:.1}\"/><text class=\"tick\" x=\"{at:.1}\" y=\"{:.1}\" \
             text-anchor=\"middle\">{}</text>",
            bottom + 16.0,
            escape(&format!("{outside:.0}"))
        );
        outside -= 5.0;
    }
    let _ = write!(
        svg,
        "<text class=\"axis-title\" x=\"{CURVE_LEFT:.1}\" y=\"{:.1}\">supply °C</text>\
         <text class=\"axis-title\" x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">outside °C, \
         colder to the right</text></g>",
        CURVE_TOP - 8.0,
        CURVE_LEFT + plot_width,
        bottom + 32.0
    );

    let path = |curve: &Heizkurve| {
        let mut path = String::new();
        let mut outside = warmest;
        let mut first = true;
        while outside >= coldest - 1e-9 {
            let _ = write!(
                path,
                "{}{:.1},{:.1}",
                if first { "M" } else { "L" },
                x(outside),
                y(curve.supply(outside))
            );
            first = false;
            outside -= 0.5;
        }
        path
    };
    // Each curve named at its cold end.
    let mut labels: Vec<(f64, f64)> = Vec::new();
    let place = |x: f64, y: f64, labels: &mut Vec<(f64, f64)>| {
        let y = [0.0, -13.0, 13.0, -26.0, 26.0]
            .iter()
            .map(|nudge| y + nudge)
            .find(|y| {
                labels
                    .iter()
                    .all(|(lx, ly)| (lx - x).abs() > 34.0 || (ly - y).abs() > 12.0)
            })
            .unwrap_or(y);
        labels.push((x, y));
        y
    };
    for (curve, class) in &curves {
        let _ = write!(svg, "<path class=\"{class}\" d=\"{}\"/>", path(curve));
    }
    for (curve, _) in &curves {
        let at = place(
            x(coldest) + 6.0,
            y(curve.supply(coldest)) + 4.0,
            &mut labels,
        );
        let _ = write!(
            svg,
            "<text class=\"curve-label\" x=\"{:.1}\" y=\"{at:.1}\">{}</text>",
            x(coldest) + 6.0,
            escape(&format!(
                "{} / {}",
                format_neigung(curve.neigung),
                format_niveau(curve.niveau)
            ))
        );
    }

    svg.push_str("<g class=\"series\">");
    for point in &reading.points {
        let (px, set, needed) = (x(point.outside), y(point.supply), y(point.needed));
        let label_y = place(px + 8.0, needed + 4.0, &mut labels);
        let _ = write!(
            svg,
            "<g class=\"slot\"><circle class=\"hit\" cx=\"{px:.1}\" cy=\"{needed:.1}\" r=\"12\"/>\
             <line class=\"difference\" x1=\"{px:.1}\" y1=\"{set:.1}\" x2=\"{px:.1}\" y2=\"{needed:.1}\"/>\
             <circle class=\"set\" cx=\"{px:.1}\" cy=\"{set:.1}\" r=\"3.5\"/>\
             <circle class=\"needed{}\" cx=\"{px:.1}\" cy=\"{needed:.1}\" r=\"5\"/>\
             <text class=\"run-label\" x=\"{:.1}\" y=\"{:.1}\">{}</text>\
             <text class=\"readout\" x=\"{CURVE_LEFT:.1}\" y=\"{READOUT_BASELINE:.1}\">{}</text></g>",
            if point.used { "" } else { " open" },
            px + 8.0,
            label_y,
            point.run,
            escape(&describe_point(point))
        );
    }
    svg.push_str("</g></svg>");
    svg
}

fn describe_point(point: &Point) -> String {
    format!(
        "Run {}: {} outside - its curve gave {}, it needed {}{}",
        point.run,
        format_celsius(point.outside),
        format_celsius(point.supply),
        format_celsius(point.needed),
        if point.used {
            ""
        } else {
            " (left out: the reference room not recorded)"
        }
    )
}

/// The table twin of the curve chart.
fn point_table(reading: &CurveReading, rooms: &[Label<'_>]) -> String {
    let mut html = String::from(
        "<div class=\"table-scroll\"><table><caption>Every settled run: the supply its curve \
         gave, the supply that would have put the reference room on its target, and the room \
         that settled coldest.</caption><thead>\
         <tr><th scope=\"col\">Run</th><th scope=\"col\">Outside</th><th scope=\"col\">Curve \
         gave</th><th scope=\"col\">Needed</th><th scope=\"col\" class=\"text\">Coldest room\
         </th><th scope=\"col\" class=\"text\">Read</th></tr></thead><tbody>",
    );
    for point in &reading.points {
        let _ = write!(
            html,
            "<tr><th scope=\"row\"><a href=\"#run-{0}\">Run {0}</a></th><td>{1}</td><td>{2}</td>\
             <td>{3}</td><td class=\"text\">{4}</td><td class=\"text\">{5}</td></tr>",
            point.run,
            escape(&table_celsius(point.outside)),
            escape(&table_celsius(point.supply)),
            escape(&table_celsius(point.needed)),
            escape(rooms[point.coldest].name),
            if point.used { "yes" } else { "left out" }
        );
    }
    html.push_str("</tbody></table></div>");
    html
}

/// What every run has to make sure of, so that its rooms say something about the valves
/// and the curve and nothing else.
fn checklist(options: &ReportOptions) -> String {
    let floors = options.floors();
    let mut html = String::from(
        "<section class=\"panel checklist\"><h2>Before every run</h2><p>A run only says \
         something about the valves and the Heizkurve if nothing else moves the rooms. For \
         every run, from its first day to its last:</p><ol>\
         <li><strong>Every valve open.</strong> Thermostat heads off, or turned to their highest \
         setting; smart thermostats set to their maximum so they never close. The valves' \
         presettings stay where the runs file records them - fully open, at N, on the first \
         run.",
    );
    if floors {
        html.push_str(
            " <strong>Every floor loop open</strong> too: the actuators on the manifold taken \
             off or powered open, every room thermostat of the underfloor heating at its \
             highest, and every loop's flow meter where the runs file records it.",
        );
    }
    html.push_str(
        "</li><li><strong>Interior doors shut</strong>, so a warm room cannot heat the one next \
         to it.</li>\
         <li><strong>No night setback.</strong> The boiler on permanent normal heating, no \
         reduced phases, no holiday programme; and no room thermostat steering it, should it \
         have one.</li>",
    );
    html.push_str(
        "<li><strong>The Heizkurve as written down.</strong> Neigung, Niveau and Raumsoll \
         stay as the run records them, from the first day to the last.</li>",
    );
    html.push_str(
        "<li><strong>Windows shut, nothing else heating.</strong> No airing beyond the usual, no \
         stove, fan heater or open oven; the household as on any other day.</li>\
         <li><strong>Steady weather.</strong> Days of about the same outside temperature, best \
         cold and overcast: sun through a south window warms that room and not the rest.</li>\
         <li><strong>Thermometers in the room, not on the radiator</strong> - at 1 to 1.5 m, away \
         from radiators, outside walls and direct sun. A radiator thermostat reads the air \
         beside the radiator, warmest just when its valve is open.</li>",
    );
    let read = options.settings.settled_days;
    let _ = write!(
        html,
        "<li><strong>{} days at least, better a week:</strong> a day or two for the house to \
         find its level - old walls hold days of heat, a heated floor's screed more - and {} to \
         read it over. Read the report every day; it says how settled the rooms are, and the \
         run counts once they have come {} of the way.</li>",
        capitalised(&in_words(read + 2)),
        in_words(read),
        settled_percent(options.settings.min_settled)
    );
    html.push_str(
        "<li><strong>Every change between runs written down.</strong> The runs file keeps every \
         run's days, Heizkurve and targets, where every valve and loop was set, and in its \
         comment anything else that changed.</li></ol>",
    );
    if options.mixed() {
        let names: Vec<String> = options
            .rooms()
            .iter()
            .filter(|room| room.heating == Heating::Underfloor)
            .map(|room| room.name.to_string())
            .collect();
        let _ = write!(
            html,
            "<p class=\"note\">{} {} heated from the floor on the same curve as the radiators, so \
             the curve is read from the radiator rooms and a floor is set at its loop - or its \
             return temperature limiter.</p>",
            escape(&joined(&names)),
            if names.len() == 1 { "is" } else { "are" }
        );
    }
    if !options.thermostats.is_empty() {
        let _ = write!(
            html,
            "<p class=\"caution\">{} {} measured by a thermometer with an offset setting, as a \
             radiator thermostat has. If that is the thermostat on its radiator, its readings run \
             warm while the valve is open: put a thermometer in the room for the runs.</p>",
            escape(&joined(&options.thermostats)),
            if options.thermostats.len() == 1 {
                "is"
            } else {
                "are"
            }
        );
    }
    for (room, note) in &options.room_notes {
        let _ = write!(
            html,
            "<p class=\"note\"><strong>{}</strong> {}.</p>",
            escape(room),
            escape(note)
        );
    }
    html.push_str("</section>");
    html
}

/// `two`, `three`: a small count in words.
fn in_words(count: usize) -> String {
    const WORDS: [&str; 10] = [
        "no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ];
    WORDS
        .get(count)
        .map_or_else(|| count.to_string(), |word| (*word).to_string())
}

/// The same with its first letter a capital.
fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// `a`, `a and b`, `a, b and c`.
pub fn joined(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `12 °C`, `-3.5 °C`.
pub fn format_celsius(celsius: f64) -> String {
    let text = format!("{celsius:.1}");
    let text = text.strip_suffix(".0").unwrap_or(&text);
    let text = if text == "-0" { "0" } else { text };
    format!("{text} °C")
}

/// A temperature in a table column: always one decimal, so the column lines up.
pub fn table_celsius(celsius: f64) -> String {
    let text = format!("{celsius:.1}");
    let text = if text == "-0.0" { "0.0" } else { &text };
    format!("{text} °C")
}

/// A deviation, with its sign: `+2.4 K`, `-0.8 K`, `0.0 K`.
pub fn format_kelvin(kelvin: f64) -> String {
    let text = format!("{kelvin:+.1}");
    match text.as_str() {
        "+0.0" | "-0.0" => "0.0 K".to_string(),
        _ => format!("{text} K"),
    }
}

/// A distance between temperatures, without a sign: `1.9 K`.
pub fn format_spread(kelvin: f64) -> String {
    format!("{:.1} K", kelvin.abs())
}

/// An axis tick: `+1`, `-0.5`.
fn format_kelvin_tick(kelvin: f64) -> String {
    let text = format!("{kelvin:+.1}");
    text.strip_suffix(".0").unwrap_or(&text).to_string()
}

/// `6 January 2025`, `6 to 10 January 2025`, `27 January to 2 February 2025`, and a run
/// still going: `from 26 February 2025`.
pub fn date_range(first: NaiveDate, last: Option<NaiveDate>) -> String {
    let Some(last) = last else {
        return format!("from {}", first.format("%-d %B %Y"));
    };
    if first == last {
        first.format("%-d %B %Y").to_string()
    } else if first.format("%Y-%m").to_string() == last.format("%Y-%m").to_string() {
        format!("{} to {}", first.format("%-d"), last.format("%-d %B %Y"))
    } else if first.format("%Y").to_string() == last.format("%Y").to_string() {
        format!("{} to {}", first.format("%-d %B"), last.format("%-d %B %Y"))
    } else {
        format!(
            "{} to {}",
            first.format("%-d %B %Y"),
            last.format("%-d %B %Y")
        )
    }
}

/// The days of a run in a table cell: `6-10 Jan 2025`, `27 Jan-2 Feb 2025`.
fn short_range(first: NaiveDate, last: Option<NaiveDate>) -> String {
    let Some(last) = last else {
        return format!("from {}", first.format("%-d %b %Y"));
    };
    if first == last {
        first.format("%-d %b %Y").to_string()
    } else if first.format("%Y-%m").to_string() == last.format("%Y-%m").to_string() {
        format!("{}-{}", first.format("%-d"), last.format("%-d %b %Y"))
    } else {
        format!("{}-{}", first.format("%-d %b"), last.format("%-d %b %Y"))
    }
}

/// `6 Jan`.
pub fn day_month(date: NaiveDate) -> String {
    date.format("%-d %b").to_string()
}

fn stylesheet() -> String {
    // Warm red above a target and cool blue below: the diverging pair heating-energy draws
    // its degree days with, validated together for colour vision deficiency. The curve
    // takes violet, which nothing else here wears and which never shares a chart with
    // the blue.
    let mut css = theme_stylesheet(
        "  --warm: #e34948;\n  --cool: #2a78d6;\n  --curve: #6a4ce2;\n  --good: #0a8a1f;\n\
         \x20 --wait: #b87800;\n  --error: #b3261e;\n",
        "  --warm: #e66767;\n  --cool: #3987e5;\n  --curve: #9887ef;\n  --good: #0aac23;\n\
         \x20 --wait: #fbb315;\n  --error: #f2726b;\n",
    );
    css.push_str(CHROME_CSS);
    css.push_str(BALANCING_CSS);
    css
}

/// The rules only this report needs; the chrome it shares lives in
/// [`ha_report::layout::CHROME_CSS`].
const BALANCING_CSS: &str = "
.panel {
  margin: 1.25rem 0 0;
  padding: 0.85rem 1rem;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 10px;
}
.panel p { margin: 0 0 0.5rem; color: var(--ink-secondary); max-width: 78ch; }
.panel p:last-child { margin-bottom: 0; }
.panel p strong { color: var(--ink); }
.panel .note { font-size: 0.8rem; color: var(--ink-muted); }
.panel .caution { color: var(--ink); }
.panel .cost { font-size: 0.85rem; }
.panel a { color: inherit; }
.run-head { display: flex; flex-wrap: wrap; align-items: baseline; gap: 0.4rem 0.75rem; }
.run h2 { font-size: 1rem; color: var(--ink); margin-bottom: 0.5rem; }
.chip {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
  padding: 0.05rem 0.55rem;
  border: 1px solid var(--border);
  border-radius: 999px;
  font-size: 0.72rem;
  color: var(--ink-secondary);
}
.chip::before { content: ''; width: 7px; height: 7px; border-radius: 50%; background: var(--ink-muted); }
.chip.settled::before { background: var(--good); }
.chip.settling::before { background: var(--wait); }
.chip.missing { color: var(--ink); border-color: var(--error); }
.chip.missing::before { background: var(--error); }
.verdict.error { border-color: var(--error); margin-bottom: 0.5rem; }
.verdict.error ul { margin: 0 0 0.5rem; padding-left: 1.2rem; color: var(--ink); }
.comment {
  margin: 0.25rem 0 0.6rem;
  padding: 0.1rem 0 0.1rem 0.75rem;
  border-left: 3px solid var(--grid);
  color: var(--ink-secondary);
  white-space: pre-line;
  max-width: 78ch;
}
.facts { display: flex; flex-wrap: wrap; gap: 0.35rem 2rem; margin: 0 0 0.75rem; }
.facts dt { font-size: 0.7rem; text-transform: uppercase; letter-spacing: 0.04em; color: var(--ink-muted); margin: 0; }
.facts dd { margin: 0; font-variant-numeric: tabular-nums; }
.verdicts { display: grid; grid-template-columns: repeat(auto-fit, minmax(17rem, 1fr)); gap: 0.75rem; margin: 0 0 0.5rem; }
.verdict { padding: 0.65rem 0.8rem; border: 1px solid var(--border); border-radius: 8px; background: var(--plane); }
.verdict h3 { margin: 0 0 0.4rem; font-size: 0.8rem; font-weight: 600; color: var(--ink-secondary); }
.verdict h3 .figure { margin-left: 0.35rem; color: var(--ink); font-variant-numeric: tabular-nums; }
.verdict.waiting { margin-bottom: 0.5rem; }
.verdict.settling { display: flex; flex-wrap: wrap; align-items: center; gap: 0.5rem 1.5rem; margin-bottom: 0.5rem; }
.settling-text { flex: 1 1 22rem; min-width: 0; }
.settling-figure { flex: 1 1 18rem; max-width: 30rem; margin: 0; }
.settling-figure .key { margin: 0.2rem 0 0; font-size: 0.75rem; gap: 0.25rem 1rem; }
.settling-chart { width: 100%; height: auto; display: block; }
.settling-chart .grid line { stroke: var(--grid); stroke-width: 1; }
.settling-chart .tick { fill: var(--ink-muted); font-size: 11px; font-variant-numeric: tabular-nums; }
.settling-chart .corridor-band { fill: var(--good); opacity: 0.12; }
.settling-chart .corridor { stroke: var(--good); stroke-width: 1.5; }
.settling-chart .target { stroke: var(--axis); stroke-width: 1.5; }
.settling-chart .label { fill: var(--ink-secondary); font-size: 11px; paint-order: stroke; stroke: var(--plane); stroke-width: 3px; stroke-linejoin: round; }
.settling-chart .fit { fill: none; stroke: var(--ink-muted); stroke-width: 2; stroke-dasharray: 5 4; }
.settling-chart .counts-line { stroke: var(--ink-muted); stroke-width: 1; stroke-dasharray: 2 3; }
.settling-chart .reading { stroke: var(--ink-secondary); stroke-width: 4; stroke-linecap: round; opacity: 0.6; }
.settling-chart .means { fill: none; stroke: var(--ink); stroke-width: 2; stroke-linejoin: round; }
.settling-chart .day { fill: var(--plane); stroke: var(--ink); stroke-width: 2; }
.settling-chart .day.read { fill: var(--ink); stroke: var(--plane); }
.settling-chart .hit { fill: transparent; }
.settling-chart .slot:hover .hit { fill: var(--grid); opacity: 0.45; }
.settling-chart .slot:hover .day { stroke-width: 3; }
.settling-chart .readout { display: none; fill: var(--ink); font-size: 11px; font-variant-numeric: tabular-nums; pointer-events: none; }
.settling-chart .slot:hover .readout { display: block; }
.swatch.means { width: 9px; height: 9px; border-radius: 50%; background: var(--ink); }
.swatch.reading { width: 16px; height: 4px; border-radius: 2px; background: var(--ink-secondary); opacity: 0.6; }
.swatch.fit { width: 16px; height: 0; border-radius: 0; border-top: 2px dashed var(--ink-muted); }
.swatch.corridor { width: 14px; height: 8px; border-radius: 0; background: color-mix(in srgb, var(--good) 12%, transparent); border-top: 1.5px solid var(--good); border-bottom: 1.5px solid var(--good); }
.next { margin-top: 0.6rem; padding-top: 0.5rem; border-top: 1px solid var(--border); }
.next h4 { margin: 0 0 0.3rem; font-size: 0.75rem; font-weight: 600; color: var(--ink-secondary); text-transform: uppercase; letter-spacing: 0.04em; }
.next ul { margin: 0 0 0.5rem; padding-left: 1.1rem; color: var(--ink-secondary); font-variant-numeric: tabular-nums; }
.next li { margin: 0 0 0.2rem; }
.next li strong { color: var(--ink); }
.key { list-style: none; margin: 0.6rem 0 0.25rem; padding: 0; display: flex; flex-wrap: wrap; gap: 0.35rem 1.25rem; font-size: 0.8rem; color: var(--ink-secondary); }
.key li { display: flex; align-items: center; gap: 0.4rem; }
.swatch { display: inline-block; width: 12px; height: 12px; border-radius: 3px; }
.swatch.warm { background: var(--warm); }
.swatch.cool { background: var(--cool); }
.swatch.band { background: var(--grid); }
.swatch.reference { width: 14px; height: 0; border-radius: 0; border-top: 2px dashed var(--ink-secondary); }
.swatch.now { width: 16px; height: 0; border-radius: 0; border-top: 2px dashed var(--ink-secondary); }
.swatch.suggested { width: 16px; height: 2px; border-radius: 1px; background: var(--curve); }
.swatch.set { width: 8px; height: 8px; border-radius: 50%; background: var(--surface); box-shadow: inset 0 0 0 1.5px var(--ink-muted); }
.swatch.needed { width: 10px; height: 10px; border-radius: 50%; background: var(--curve); }
.swatch.needed.open { background: transparent; box-shadow: inset 0 0 0 2px var(--curve); }
.deviation-chart, .curve-chart { width: 100%; height: auto; display: block; margin: 0.25rem 0 0.5rem; }
.deviation-chart .band { fill: var(--grid); opacity: 0.6; }
.deviation-chart .grid line, .curve-chart .grid line { stroke: var(--grid); stroke-width: 1; }
.curve-chart .grid line.vertical { opacity: 0.6; }
.deviation-chart .tick, .curve-chart .tick { fill: var(--ink-muted); font-size: 11px; font-variant-numeric: tabular-nums; }
.curve-chart .axis-title { fill: var(--ink-muted); font-size: 10px; }
.deviation-chart .target { stroke: var(--axis); stroke-width: 1.5; }
.deviation-chart .reference { stroke: var(--ink-secondary); stroke-width: 1.5; stroke-dasharray: 6 4; }
.deviation-chart .reference-label { fill: var(--ink-secondary); font-size: 11px; }
.deviation-chart .warm { fill: var(--warm); }
.deviation-chart .cool { fill: var(--cool); }
.deviation-chart .value { fill: var(--ink-secondary); font-size: 11px; font-variant-numeric: tabular-nums; }
.deviation-chart .room { fill: var(--ink); font-size: 12px; }
.deviation-chart .room .floor { fill: var(--ink-muted); font-size: 10px; }
.deviation-chart .hit, .curve-chart .hit { fill: transparent; }
.deviation-chart .slot:hover .hit { fill: var(--grid); opacity: 0.45; }
.deviation-chart .readout, .curve-chart .readout {
  display: none;
  fill: var(--ink);
  font-size: 11px;
  font-variant-numeric: tabular-nums;
  pointer-events: none;
}
.deviation-chart .slot:hover .readout, .curve-chart .slot:hover .readout { display: block; }
.curve-chart .now { fill: none; stroke: var(--ink-secondary); stroke-width: 1.5; stroke-dasharray: 6 4; }
.curve-chart .suggested { fill: none; stroke: var(--curve); stroke-width: 2; stroke-linejoin: round; stroke-linecap: round; }
.curve-chart .difference { stroke: var(--ink-muted); stroke-width: 1; }
.curve-chart .set { fill: var(--surface); stroke: var(--ink-muted); stroke-width: 1.5; }
.curve-chart .needed { fill: var(--curve); stroke: var(--surface); stroke-width: 2; }
.curve-chart .needed.open { fill: var(--surface); stroke: var(--curve); stroke-width: 2; }
.curve-chart .run-label { fill: var(--ink-secondary); font-size: 11px; }
.curve-chart .curve-label { fill: var(--ink-muted); font-size: 10px; font-variant-numeric: tabular-nums; }
.curve-chart .slot:hover .needed { stroke-width: 3; }
.table-scroll { overflow-x: auto; margin-top: 0.5rem; }
.panel table { border-collapse: collapse; width: 100%; font-size: 0.8rem; font-variant-numeric: tabular-nums; }
.panel caption { text-align: left; color: var(--ink-muted); padding-bottom: 0.4rem; font-size: 0.78rem; }
.panel th, .panel td { padding: 0.2rem 0.5rem; text-align: right; white-space: nowrap; }
.panel td.text { text-align: left; }
.overview td:last-child { white-space: normal; min-width: 12rem; }
.panel td.act { color: var(--ink); font-weight: 600; }
.panel thead th { color: var(--ink-muted); font-weight: 500; border-bottom: 1px solid var(--border); }
.panel thead th:first-child, .panel thead th.text { text-align: left; }
.panel tbody th { text-align: left; font-weight: 500; color: var(--ink-secondary); }
.panel tbody tr:nth-child(even) { background: var(--plane); }
.panel .floor { color: var(--ink-muted); font-weight: 400; font-size: 0.72rem; margin-left: 0.25rem; }
.days { margin-top: 0.6rem; }
.days summary { cursor: pointer; color: var(--ink-secondary); font-size: 0.85rem; }
.days thead th.settled { color: var(--ink); font-weight: 600; box-shadow: inset 0 -2px 0 var(--ink-secondary); }
.days td.dev { position: relative; }
.days td.dev::before {
  content: '';
  position: absolute;
  inset: 2px;
  border-radius: 4px;
  opacity: var(--a);
}
.days td.dev.warm::before { background: var(--warm); }
.days td.dev.cool::before { background: var(--cool); }
.days td.settled { color: var(--ink); font-weight: 600; }
.days tr.outside td { color: var(--ink-muted); }
.days td.missing { color: var(--error); font-weight: 600; }
.days thead th.missed { color: var(--error); }
.checklist ol { margin: 0.25rem 0 0.75rem; padding-left: 1.3rem; max-width: 80ch; color: var(--ink-secondary); }
.checklist li { margin: 0 0 0.4rem; }
.checklist li strong { color: var(--ink); }
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_days_read_naturally() {
        assert_eq!(format_kelvin(2.36), "+2.4 K");
        assert_eq!(format_kelvin(-0.81), "-0.8 K");
        assert_eq!(format_kelvin(-0.01), "0.0 K");
        assert_eq!(format_spread(-1.94), "1.9 K");
        assert_eq!(format_celsius(-0.04), "0 °C");
        assert_eq!(format_celsius(51.24), "51.2 °C");
        assert_eq!(format_kelvin_tick(1.0), "+1");
        assert_eq!(format_kelvin_tick(-0.5), "-0.5");
        let date = |text: &str| NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap();
        assert_eq!(
            date_range(date("2025-01-06"), Some(date("2025-01-10"))),
            "6 to 10 January 2025"
        );
        assert_eq!(
            date_range(date("2025-01-27"), Some(date("2025-02-02"))),
            "27 January to 2 February 2025"
        );
        assert_eq!(
            date_range(date("2024-12-30"), Some(date("2025-01-02"))),
            "30 December 2024 to 2 January 2025"
        );
        assert_eq!(
            date_range(date("2025-02-26"), None),
            "from 26 February 2025"
        );
        assert_eq!(
            short_range(date("2025-01-27"), Some(date("2025-02-02"))),
            "27 Jan-2 Feb 2025"
        );
        assert_eq!(day_month(date("2025-02-03")), "3 Feb");
        assert_eq!(joined(&["a".into(), "b".into(), "c".into()]), "a, b and c");
        assert_eq!(in_words(3), "three");
        assert_eq!(in_words(12), "12");
        assert_eq!(capitalised("one"), "One");
        assert_eq!(format_from_reference(-2.46), "-2.5 K");
        assert_eq!(format_from_reference(0.7), "0.7 K");
    }

    #[test]
    fn the_settling_chart_draws_the_days_the_curve_and_the_corridor() {
        use chrono::Datelike;
        use ha_rooms::daily::DayMean;

        use crate::analysis::analyse;
        use crate::curve::DEFAULT_RAUMSOLL;
        use crate::valves::Valve;

        let date = |text: &str| NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap();
        let days = |means: &[f64]| -> Vec<DayMean> {
            date("2025-01-06")
                .iter_days()
                .zip(means)
                .map(|(date, mean)| DayMean {
                    day: date.num_days_from_ce(),
                    mean: *mean,
                    covered_seconds: 86_400.0,
                    day_seconds: 86_400.0,
                })
                .collect()
        };
        // The living room warming from 21 °C towards 25 °C, a quarter of the way left a day.
        let climb: Vec<f64> = (0..5).map(|day| 25.0 - 4.0 * 0.75_f64.powi(day)).collect();
        let run = Run {
            number: 1,
            first_day: date("2025-01-06"),
            last_day: None,
            heizkurve: Heizkurve {
                neigung: 1.4,
                niveau: 0.0,
                raumsoll: DEFAULT_RAUMSOLL,
            },
            raumsoll_given: false,
            targets: vec![21.0, 18.0],
            undersupplied: Vec::new(),
            settings: vec![None; 2],
            changed: Vec::new(),
            comment: String::new(),
        };
        let settings = Settings {
            tolerance: 0.5,
            settled_within: 0.4,
            settled_days: 3,
            min_settled: 0.8,
            min_coverage: 0.9,
            until: None,
        };
        let results = analyse(
            &[run],
            &[Heating::Radiator; 2],
            Valve::RaN15,
            &days(&[0.0; 5]),
            &[days(&climb), days(&[19.0; 5])],
            settings,
        );
        let settled = results[0].settled.as_ref().unwrap();
        let svg = settling_chart(&results[0], settled, 0, "Living room", settings);
        assert!(svg.starts_with("<svg class=\"settling-chart\""), "{svg}");
        assert!(svg.contains("role=\"img\"") && svg.contains("aria-label=\"Living room"));
        // The two lines of the corridor, every day on record, and the curve they follow.
        assert_eq!(svg.matches("class=\"corridor\"").count(), 2, "{svg}");
        assert_eq!(svg.matches("<g class=\"slot\">").count(), 5, "{svg}");
        assert_eq!(
            svg.matches("class=\"day read\"").count(),
            3,
            "the days read"
        );
        assert!(svg.contains("class=\"fit\""));
        // Its mean over the days read, across them: what has to reach the corridor.
        assert_eq!(svg.matches("<line class=\"reading\"").count(), 1, "{svg}");
        assert!(
            svg.contains("6 Jan: 21.0 °C, 0.0 K against its target"),
            "{svg}"
        );
        // By the curve, the run would count on the eighth day.
        assert!(svg.contains(">counts 13 Jan</text>"), "{svg}");
        assert!(
            svg.contains(">13 Jan</text>"),
            "the days to come on the axis: {svg}"
        );
    }

    #[test]
    fn a_run_settled_outright_says_how_far_its_slowest_room_had_come() {
        use chrono::Datelike;
        use ha_rooms::daily::DayMean;

        use crate::analysis::analyse;
        use crate::curve::DEFAULT_RAUMSOLL;
        use crate::valves::Valve;

        let date = |text: &str| NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap();
        let days = |means: &[f64]| -> Vec<DayMean> {
            date("2025-01-06")
                .iter_days()
                .zip(means)
                .map(|(date, mean)| DayMean {
                    day: date.num_days_from_ce(),
                    mean: *mean,
                    covered_seconds: 86_400.0,
                    day_seconds: 86_400.0,
                })
                .collect()
        };
        let run = Run {
            number: 1,
            first_day: date("2025-01-06"),
            last_day: Some(date("2025-01-12")),
            heizkurve: Heizkurve {
                neigung: 1.4,
                niveau: 0.0,
                raumsoll: DEFAULT_RAUMSOLL,
            },
            raumsoll_given: false,
            targets: vec![21.0, 18.0],
            undersupplied: Vec::new(),
            settings: vec![None; 2],
            changed: Vec::new(),
            comment: String::new(),
        };
        // The living room halves the way left to 23 °C every day: within the band from the
        // fourth day on, 94% of the way there by its curve.
        let living = [21.0, 22.0, 22.5, 22.75, 22.875, 22.9375, 22.968_75];
        let read = |min_settled: f64| {
            let settings = Settings {
                tolerance: 0.5,
                settled_within: 0.4,
                settled_days: 3,
                min_settled,
                min_coverage: 0.9,
                until: None,
            };
            let results = analyse(
                std::slice::from_ref(&run),
                &[Heating::Radiator; 2],
                Valve::RaN15,
                &days(&[0.0; 7]),
                &[days(&living), days(&[19.0; 7])],
                settings,
            );
            let settled = results[0].settled.clone().unwrap();
            let rooms = [
                Label {
                    name: "Living room",
                    floor: "Ground floor",
                    heating: Heating::Radiator,
                },
                Label {
                    name: "Bedroom",
                    floor: "First floor",
                    heating: Heating::Radiator,
                },
            ];
            format!(
                "{}{}",
                days_read(&settled),
                curve_slowest(&settled, &rooms, settings)
            )
        };
        assert_eq!(
            read(0.8),
            "4 settled days, 94% of the way - by how it was slowing, Living room got within \
             about 0.1 K of where it settles"
        );
        // Short of what counts a run still settling, it counts all the same.
        assert!(
            read(0.95).ends_with("; its daily means within 0.4 K, the run counts all the same"),
            "{}",
            read(0.95)
        );
    }

    #[test]
    fn bars_are_rounded_at_the_data_end_only() {
        let right = bar(100.0, 160.0, 10.0, 14.0);
        assert!(
            right.starts_with("M100.0,10.0H156.0A4.0,4.0 0 0 1 160.0,14.0"),
            "{right}"
        );
        assert!(
            right.ends_with("H100.0Z"),
            "square at the target line: {right}"
        );
        let left = bar(100.0, 40.0, 10.0, 14.0);
        assert!(
            left.starts_with("M100.0,10.0H44.0A4.0,4.0 0 0 0 40.0,14.0"),
            "{left}"
        );
        assert!(bar(100.0, 101.0, 10.0, 14.0).contains("A1.0,1.0"));
    }
}
