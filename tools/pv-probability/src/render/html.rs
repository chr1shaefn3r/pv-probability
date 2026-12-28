//! The page: header, scale legend, one heatmap per facet, and a table view of the same
//! numbers so nothing is readable only by colour or only on hover.

use std::fmt::Write as _;

use chrono_tz::Tz;
use rayon::prelude::*;

use ha_recorder::coverage::Coverage;
use ha_report::color;
use ha_report::layout::{
    CHROME_CSS, Shell, coverage_section, document, metadata_list, theme_stylesheet,
};
use ha_report::{escape, format_percent, format_watts};

use crate::aggregate::{Analysis, Facet, ReliableWindow, SeasonColumns};
use crate::model::{BucketSpec, HOURS_PER_DAY, Metric};
use crate::render::svg::{NO_DATA_PATTERN_ID, SvgOptions, axis_ticks, facet_svg};

/// Everything the page needs beyond the analysis itself.
#[derive(Debug, Clone, PartialEq)]
pub struct PageOptions {
    /// Entity the report is about, shown in the header.
    pub entity: String,
    /// Facts about the run: source table, timezone, date range and so on.
    pub metadata: Vec<(String, String)>,
    /// What the recorder actually covered, and where the outages are.
    pub coverage: Option<Coverage>,
    /// Timezone the coverage dates are stated in.
    pub tz: Tz,
    pub levels: usize,
    pub gamma: f64,
    pub min_probability: f64,
    /// Power the "reliable window" block asks about.
    pub reliable_watts: f64,
    /// How much of the observed time has to reach it, 1.0 being "always".
    pub reliable_probability: f64,
}

impl Default for PageOptions {
    fn default() -> Self {
        Self {
            entity: String::new(),
            metadata: Vec::new(),
            coverage: None,
            tz: Tz::UTC,
            levels: color::DEFAULT_LEVELS,
            gamma: 0.6,
            min_probability: 0.005,
            reliable_watts: DEFAULT_RELIABLE_WATTS,
            reliable_probability: DEFAULT_RELIABLE_PROBABILITY,
        }
    }
}

/// Defaults for the reliable window, shared with the command line so the two cannot
/// drift apart.
pub const DEFAULT_RELIABLE_WATTS: f64 = 100.0;
pub const DEFAULT_RELIABLE_PROBABILITY: f64 = 1.0;

/// Render the complete HTML document.
pub fn page(analysis: &Analysis, options: &PageOptions) -> String {
    let svg_options = SvgOptions {
        levels: options.levels,
        gamma: options.gamma,
        min_probability: options.min_probability,
        metric: analysis.metric,
    };

    // Facets are independent, so they are drawn in parallel and joined in order.
    let facets: Vec<String> = analysis
        .facets
        .par_iter()
        .map(|facet| {
            let window = analysis.window(
                &facet.columns,
                options.reliable_watts,
                options.reliable_probability,
            );
            facet_section(
                facet,
                &analysis.buckets,
                analysis.metric,
                &svg_options,
                &window,
            )
        })
        .collect();

    let title = format!("PV probability - {}", options.entity);
    let mut body = String::with_capacity(64 * 1024 + facets.iter().map(String::len).sum::<usize>());

    body.push_str(&metadata_list(&metadata_entries(analysis, options)));

    // The plots come first: they are what the report is for. The key and the caveats
    // about the history follow, where they are still to hand without standing in front of
    // the data.
    if analysis.facets.is_empty() {
        body.push_str(
            "<p class=\"empty\">No readings matched the selected entity and date range, \
             so there is nothing to plot.</p>",
        );
    } else {
        body.push_str("<main class=\"facets\">");
        for facet in facets {
            body.push_str(&facet);
        }
        body.push_str("</main>");
    }

    body.push_str(&legend(analysis, options));
    body.push_str(&reliable_section(analysis, options));
    if let Some(coverage) = &options.coverage {
        body.push_str(&coverage_section(
            coverage,
            options.tz,
            analysis.grouping,
            Some(analysis.min_days),
        ));
    }

    document(
        &Shell {
            title: &title,
            lede: &lede(analysis),
            stylesheet: &stylesheet(options.levels),
            defs: &hidden_defs(),
            footer: &footer(analysis),
        },
        &body,
    )
}

fn lede(analysis: &Analysis) -> String {
    match analysis.metric {
        Metric::Exceedance => format!(
            "Each cell is the share of observed time at that hour with at least that much \
             power available, per {}. Darker red means more likely; the full scale, and \
             what the hatching means, are below the plots.",
            analysis.grouping
        ),
        Metric::Density => format!(
            "Each cell is the share of observed time at that hour spent inside that power \
             band, per {}. Darker red means more likely; the full scale, and what the \
             hatching means, are below the plots.",
            analysis.grouping
        ),
    }
}

/// The facts worth stating at the top of a heatmap report.
fn metadata_entries(analysis: &Analysis, options: &PageOptions) -> Vec<(String, String)> {
    let mut entries = vec![("Entity".to_string(), options.entity.clone())];
    entries.extend(options.metadata.iter().cloned());
    entries.push((
        "Observed".to_string(),
        format!("{} days", analysis.observed_days),
    ));
    entries.push(("Readings".to_string(), analysis.total_samples.to_string()));
    entries.push((
        "Buckets".to_string(),
        format!(
            "{} steps up to {}",
            format_watts(analysis.buckets.step()),
            format_watts(analysis.buckets.top_watts())
        ),
    ));
    entries
}

fn legend(analysis: &Analysis, options: &PageOptions) -> String {
    let edges = color::level_edges(options.levels, options.gamma);
    let mut html =
        String::from("<section class=\"legend\"><h2>Probability</h2><ul class=\"scale\">");
    for (index, edge) in edges.iter().enumerate() {
        let upper = edges.get(index + 1).copied().unwrap_or(1.0);
        let _ = write!(
            html,
            "<li><span class=\"swatch s{index}\" aria-hidden=\"true\"></span>\
             <span class=\"swatch-label\">{}</span></li>",
            escape(&format!(
                "{}-{}",
                format_percent(*edge),
                format_percent(upper)
            ))
        );
    }
    let _ = write!(
        html,
        "</ul><ul class=\"scale extra\">\
         <li><span class=\"swatch blank\" aria-hidden=\"true\"></span>\
         <span class=\"swatch-label\">below {}</span></li>\
         <li><span class=\"swatch hatched thin\" aria-hidden=\"true\"></span>\
         <span class=\"swatch-label\">fewer than {} days recorded</span></li>\
         <li><span class=\"swatch hatched empty\" aria-hidden=\"true\"></span>\
         <span class=\"swatch-label\">never recorded</span></li>\
         </ul><ul class=\"scale extra\">\
         <li><span class=\"swatch-label\">days recorded per hour</span></li>\
         <li><span class=\"swatch cov-none\" aria-hidden=\"true\"></span>\
         <span class=\"swatch-label\">none</span></li>\
         {}\
         </ul>\
         <p class=\"note\">{}</p></section>",
        escape(&format_percent(options.min_probability)),
        analysis.min_days,
        (0..color::COVERAGE_LEVELS)
            .map(|level| format!(
                "<li><span class=\"swatch cov{level}\" aria-hidden=\"true\"></span>\
                 <span class=\"swatch-label\">{}</span></li>",
                if level + 1 == color::COVERAGE_LEVELS {
                    "most days".to_string()
                } else {
                    format!("{}%", (level + 1) * 100 / color::COVERAGE_LEVELS)
                }
            ))
            .collect::<String>(),
        escape(&match analysis.metric {
            Metric::Exceedance => format!(
                "Read a column upwards: the height at which the colour fades is roughly the \
                 power you can count on at that hour. The axis starts at {}, because \"at \
                 least nothing\" is always certain.",
                format_watts(analysis.buckets.step())
            ),
            Metric::Density =>
                "Read a column upwards: the brightest band is the power this hour spends most \
                 of its time at."
                    .to_string(),
        })
    );
    html
}

/// The block that answers "when can I actually count on the panels?".
///
/// It sits after the key because it is a conclusion drawn from the plots, and before the
/// History block because the reader wants the answer before the caveats about the data
/// behind it.
fn reliable_section(analysis: &Analysis, options: &PageOptions) -> String {
    let window = analysis.overall_window(options.reliable_watts, options.reliable_probability);
    let criterion = window_criterion(window.probability);
    let power = format_watts(window.watts);

    let mut html = String::from("<section class=\"reliable-window\"><h2>Reliable window</h2>");
    match window.hours() {
        Some((earliest, latest)) => {
            let _ = write!(
                html,
                "<p>Earliest <strong>{}</strong>, latest <strong>{}</strong>: across the whole \
                 record at least <strong>{}</strong> is available {} of those hours. The window \
                 runs from {} to the end of the {} hour.</p>",
                escape(&hour_label(earliest)),
                escape(&hour_label(latest)),
                escape(&power),
                escape(&criterion),
                escape(&hour_label(earliest)),
                escape(&hour_label(latest))
            );
            if !window.contiguous {
                html.push_str(
                    "<p>Not every hour in between clears it, so the window is a span rather \
                     than an unbroken block; the tables show which hours fall short.</p>",
                );
            }
        }
        None => {
            let _ = write!(
                html,
                "<p>No hour of the day reaches <strong>{}</strong> {} across the whole record.</p>",
                escape(&power),
                escape(&criterion)
            );
        }
    }

    let short: Vec<&str> = analysis
        .facets
        .iter()
        .filter(|facet| {
            analysis
                .window(
                    &facet.columns,
                    options.reliable_watts,
                    options.reliable_probability,
                )
                .is_empty()
        })
        .map(|facet| facet.label.as_str())
        .collect();
    if !analysis.facets.is_empty() {
        if short.is_empty() {
            let _ = write!(
                html,
                "<p>Every {} in the record reaches it at some hour.</p>",
                analysis.grouping
            );
        } else if short.len() == analysis.facets.len() {
            let _ = write!(
                html,
                "<p>No {} in the record reaches it at any hour.</p>",
                analysis.grouping
            );
        } else {
            let _ = write!(
                html,
                "<p>Never reached at any hour in {}.</p>",
                escape(&join_names(&short))
            );
        }
        // The whole record can fall short while every single month clears the bar, because
        // the months need not clear it at the same hour. Say so rather than leaving the
        // reader to reconcile the two.
        if window.is_empty() && short.len() < analysis.facets.len() {
            let _ = write!(
                html,
                "<p>The {}s that do reach it manage it at different hours, and this figure \
                 pools the whole record: an hour counts only when the record as a whole \
                 clears the bar.</p>",
                analysis.grouping
            );
        }
    }

    let mut note = String::new();
    if window.watts > options.reliable_watts {
        let _ = write!(
            note,
            "Rounded up from the {} asked for to the {} bucket edge, so the claim is never \
             overstated. ",
            format_watts(options.reliable_watts),
            power
        );
    }
    if window.probability >= 1.0 {
        let _ = write!(
            note,
            "One recorded hour below {power} rules that hour of the day out entirely - lower \
             the bar to see a gentler answer. "
        );
    }
    let _ = write!(
        note,
        "Hours backed by fewer than {} days are not considered, and each {} has its own window \
         inside its table above.",
        analysis.min_days, analysis.grouping
    );
    let _ = write!(html, "<p class=\"note\">{}</p>", escape(&note));

    // After the note, which they share with the whole record, so it does not read as
    // the last season's.
    for season in &analysis.seasons {
        html.push_str(&season_window(analysis, season, options));
    }
    html.push_str("</section>");
    html
}

/// One half of the year's window, under its own heading: the result sentence alone.
///
/// The block around it has already said what the power, the bar and the pooling mean;
/// all a season changes is which months are pooled.
fn season_window(analysis: &Analysis, season: &SeasonColumns, options: &PageOptions) -> String {
    let span = season.season.span();
    let mut html = format!("<h3>{}</h3>", escape(season.season.label()));
    if !season.is_recorded() {
        let _ = write!(html, "<p>Nothing was recorded from {span}.</p>");
        return html;
    }

    let window = analysis.window(
        &season.columns,
        options.reliable_watts,
        options.reliable_probability,
    );
    let criterion = window_criterion(window.probability);
    let power = format_watts(window.watts);
    match window.hours() {
        Some((earliest, latest)) => {
            let _ = write!(
                html,
                "<p>Earliest <strong>{}</strong>, latest <strong>{}</strong>: from {span} at \
                 least <strong>{}</strong> is available {} of those hours.{}</p>",
                escape(&hour_label(earliest)),
                escape(&hour_label(latest)),
                escape(&power),
                escape(&criterion),
                // A span in which some hours fall short must not read as an unbroken block.
                if window.contiguous {
                    ""
                } else {
                    " Some hours in between fall short."
                }
            );
        }
        None => {
            let _ = write!(
                html,
                "<p>No hour of the day reaches <strong>{}</strong> {} from {span}.</p>",
                escape(&power),
                escape(&criterion)
            );
        }
    }
    html
}

/// One line summary of a window, for the terminal.
///
/// The same wording as the report, so the line printed after a run and the block in the
/// page cannot say different things.
pub fn describe_window(window: &ReliableWindow) -> String {
    let criterion = window_criterion(window.probability);
    let power = format_watts(window.watts);
    match window.hours() {
        Some((earliest, latest)) => format!(
            "{} to the end of the {} hour - at least {power} {criterion}",
            hour_label(earliest),
            hour_label(latest)
        ),
        None => format!("none - no hour reaches {power} {criterion}"),
    }
}

/// How certain "reliable" has to be, as the sentence fragment both blocks share.
fn window_criterion(probability: f64) -> String {
    if probability >= 1.0 {
        "in every recorded minute".to_string()
    } else {
        format!(
            "for at least {} of the recorded time",
            format_percent(probability)
        )
    }
}

fn hour_label(hour: usize) -> String {
    format!("{hour:02}:00")
}

/// "June", "June and July", "June, July and August".
fn join_names(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [only] => (*only).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The caption line under a facet's name: how much calendar it rests on.
fn facet_stats(facet: &Facet) -> String {
    if facet.possible_days > 0 {
        format!(
            "{} of {} days",
            facet.days.min(facet.possible_days.max(facet.days)),
            facet.possible_days
        )
    } else {
        format!("{} days", facet.days)
    }
}

fn facet_section(
    facet: &Facet,
    buckets: &BucketSpec,
    metric: Metric,
    options: &SvgOptions,
    window: &ReliableWindow,
) -> String {
    let mut html = String::with_capacity(16 * 1024);
    let _ = write!(
        html,
        "<figure class=\"facet\"><figcaption><span class=\"facet-name\">{}</span>\
         <span class=\"facet-stats\">{}</span></figcaption>",
        escape(&facet.label),
        escape(&facet_stats(facet))
    );
    html.push_str(&facet_svg(facet, buckets, options));
    html.push_str(&facet_table(facet, buckets, metric, options, window));
    html.push_str("</figure>");
    html
}

/// The facet's own reliable window, the first thing inside its expandable area.
///
/// It lives in the fold rather than under the plot because it is a sentence, not a
/// figure to scan across twelve panels, and the reader who opens a month for its numbers
/// is exactly the one who wants it.
fn facet_window_line(window: &ReliableWindow) -> String {
    let criterion = window_criterion(window.probability);
    let power = format_watts(window.watts);
    let text = match window.hours() {
        Some((earliest, latest)) => {
            let mut text = format!(
                "At least {power} {criterion} from {} to the end of the {} hour.",
                hour_label(earliest),
                hour_label(latest)
            );
            if !window.contiguous {
                text.push_str(" Some hours in between fall short.");
            }
            text
        }
        None => format!("No hour reaches {power} {criterion}."),
    };
    format!("<p class=\"window-line\">{}</p>", escape(&text))
}

/// The table twin of a facet: the same probabilities as text, at the gridline levels.
fn facet_table(
    facet: &Facet,
    buckets: &BucketSpec,
    metric: Metric,
    options: &SvgOptions,
    window: &ReliableWindow,
) -> String {
    let bottom = buckets.lower_edge(options.first_bucket(buckets));
    let thresholds = axis_ticks(bottom, buckets.top_watts());

    let mut html = String::with_capacity(4 * 1024);
    let _ = write!(
        html,
        "<details class=\"table-view\"><summary>{} as a table</summary>{}\
         <div class=\"table-scroll\"><table><caption>{}</caption><thead><tr>\
         <th scope=\"col\">Power</th>",
        escape(&facet.label),
        facet_window_line(window),
        escape(&match metric {
            Metric::Exceedance => format!(
                "{}: probability of at least the given power, by hour of day",
                facet.label
            ),
            Metric::Density => format!(
                "{}: probability of being inside the given power band, by hour of day",
                facet.label
            ),
        })
    );
    for hour in 0..HOURS_PER_DAY {
        let _ = write!(html, "<th scope=\"col\">{hour:02}</th>");
    }
    html.push_str("</tr></thead><tbody>");

    for threshold in thresholds.iter().rev() {
        let bucket = buckets.index(*threshold);
        let _ = write!(
            html,
            "<tr><th scope=\"row\">{}</th>",
            escape(&format_watts(*threshold))
        );
        for hour in 0..HOURS_PER_DAY {
            let sufficient = facet
                .columns
                .get(hour)
                .is_some_and(|column| column.status.is_sufficient());
            let cell = if sufficient {
                format_percent(facet.value(hour, bucket))
            } else {
                "-".to_string()
            };
            let _ = write!(html, "<td>{}</td>", escape(&cell));
        }
        html.push_str("</tr>");
    }
    html.push_str("<tr class=\"days-row\"><th scope=\"row\">days</th>");
    for hour in 0..HOURS_PER_DAY {
        let days = facet.columns.get(hour).map_or(0, |column| column.days);
        let _ = write!(html, "<td>{days}</td>");
    }
    html.push_str("</tr></tbody></table></div></details>");
    html
}

fn footer(analysis: &Analysis) -> String {
    format!(
        "Generated by pv-probability {} - {} facets, {} metric, grouped by {}.",
        env!("CARGO_PKG_VERSION"),
        analysis.facets.len(),
        analysis.metric,
        analysis.grouping
    )
}

/// A zero-sized SVG carrying the hatch pattern every facet references.
fn hidden_defs() -> String {
    format!(
        "<svg class=\"defs\" width=\"0\" height=\"0\" aria-hidden=\"true\" focusable=\"false\">\
         <defs><pattern id=\"{NO_DATA_PATTERN_ID}\" width=\"6\" height=\"6\" \
         patternUnits=\"userSpaceOnUse\" patternTransform=\"rotate(45)\">\
         <line x1=\"0\" y1=\"0\" x2=\"0\" y2=\"6\" class=\"hatch\"/></pattern></defs></svg>"
    )
}

fn stylesheet(levels: usize) -> String {
    let mut css = theme_stylesheet(
        &(color::heat_tokens(levels, false) + &color::coverage_tokens(false)),
        &(color::heat_tokens(levels, true) + &color::coverage_tokens(true)),
    );

    for index in 0..levels {
        let _ = writeln!(
            css,
            ".cells .c{index} {{ fill: var(--heat-{index}); }}\n.swatch.s{index} {{ background: var(--heat-{index}); }}"
        );
    }
    for index in 0..color::COVERAGE_LEVELS {
        let _ = writeln!(
            css,
            ".coverage .cov{index} {{ fill: var(--cov-{index}); }}\n.swatch.cov{index} {{ background: var(--cov-{index}); }}"
        );
    }

    css.push_str(CHROME_CSS);
    css.push_str(HEATMAP_CSS);
    css
}

/// The rules only the heatmap report needs; the chrome it shares lives in
/// [`ha_report::layout::CHROME_CSS`].
const HEATMAP_CSS: &str = "
.legend { margin: 1.25rem 0 0; padding: 0.85rem 1rem; background: var(--surface); border: 1px solid var(--border); border-radius: 10px; }
.scale { display: flex; flex-wrap: wrap; gap: 0.25rem 0.9rem; list-style: none; margin: 0; padding: 0; }
.scale.extra { margin-top: 0.5rem; }
.scale li { display: flex; align-items: center; gap: 0.35rem; font-size: 0.75rem; color: var(--ink-secondary); font-variant-numeric: tabular-nums; }
.swatch { width: 15px; height: 15px; border-radius: 3px; display: inline-block; border: 1px solid var(--border); }
.swatch.blank { background: var(--surface); }
.swatch.hatched {
  background: repeating-linear-gradient(45deg, var(--surface) 0 3px, var(--grid) 3px 5px);
}
.swatch.hatched.empty { opacity: 0.4; }
.facets {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(360px, 1fr));
  gap: 1rem;
  margin-top: 1.25rem;
}
.facet {
  margin: 0;
  padding: 0.75rem 0.75rem 0.5rem;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 10px;
  min-width: 0;
}
.facet figcaption { display: flex; justify-content: space-between; align-items: baseline; gap: 0.75rem; margin-bottom: 0.35rem; }
.facet-name { font-weight: 600; }
.facet-stats { font-size: 0.72rem; color: var(--ink-muted); font-variant-numeric: tabular-nums; }
.facet-plot { width: 100%; height: auto; display: block; }
.facet-plot .grid line { stroke: var(--grid); stroke-width: 1; }
.facet-plot .axis line { stroke: var(--axis); stroke-width: 1; }
.facet-plot .tick { fill: var(--ink-muted); font-size: 11px; font-variant-numeric: tabular-nums; }
.facet-plot .readout {
  display: none;
  fill: var(--ink);
  font-size: 11px;
  font-variant-numeric: tabular-nums;
  pointer-events: none;
}
.facet-plot .cell:hover .readout { display: block; }
.facet-plot .cell:hover rect { stroke: var(--ink); stroke-width: 1; paint-order: stroke; }
.facet-plot .axis-title { fill: var(--ink-muted); font-size: 10px; }
.facet-plot .no-data { stroke: none; opacity: 0.4; }
.facet-plot .thin-data { stroke: none; opacity: 0.9; }
.facet-plot .hatch { stroke: var(--grid); stroke-width: 2; }
.facet-plot .strip-label { fill: var(--ink-muted); font-size: 9px; }
.facet-plot .coverage rect { stroke: none; }
.facet-plot .cov-none { fill: none; }
.reliable-window {
  margin: 1.25rem 0 0;
  padding: 0.85rem 1rem;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 10px;
}
.reliable-window p { margin: 0 0 0.35rem; color: var(--ink-secondary); max-width: 78ch; }
.reliable-window p strong { color: var(--ink); font-variant-numeric: tabular-nums; }
.reliable-window p:last-child { margin-bottom: 0; }
.reliable-window h3 { font-size: 0.8rem; font-weight: 600; margin: 0.85rem 0 0.25rem; color: var(--ink); }
.window-line {
  margin: 0.5rem 0 0;
  color: var(--ink-secondary);
  font-variant-numeric: tabular-nums;
}
.swatch.cov-none { background: var(--surface); }
.table-view { margin-top: 0.5rem; font-size: 0.75rem; }
.table-view summary { cursor: pointer; color: var(--ink-muted); }
.table-scroll { overflow-x: auto; margin-top: 0.5rem; }
.table-view table { border-collapse: collapse; width: 100%; font-variant-numeric: tabular-nums; }
.table-view caption { text-align: left; color: var(--ink-muted); padding-bottom: 0.4rem; }
.table-view th, .table-view td { padding: 0.15rem 0.35rem; text-align: right; white-space: nowrap; }
.table-view thead th { color: var(--ink-muted); font-weight: 500; border-bottom: 1px solid var(--border); }
.table-view tbody th { text-align: left; font-weight: 500; color: var(--ink-secondary); }
.table-view tbody tr:nth-child(even) { background: var(--plane); }
";

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Tz::UTC;

    use crate::aggregate::{analyse, build_grid};
    use crate::model::{DayWindow, Grid};
    use ha_recorder::model::{Grouping, Sample};
    use ha_recorder::timeutil::parse_ha_datetime;

    fn analysis(metric: Metric) -> Analysis {
        let buckets = BucketSpec::new(500.0, 2_000.0).unwrap();
        let samples: Vec<Sample> = (0..24)
            .map(|hour| {
                let start = 1_718_928_000 + hour * 3_600; // 2024-06-21, UTC
                Sample::new(start, start + 3_600, f64::from(hour as i32) * 100.0)
            })
            .collect();
        let grid = build_grid(&samples, Grouping::Month, buckets, UTC);
        analyse(&grid, metric, 1, &[])
    }

    /// The same options, plus a History block, so the order test sees every section.
    fn options_with_coverage() -> PageOptions {
        let samples: Vec<Sample> = (0..24)
            .map(|hour| {
                let start = 1_718_928_000 + hour * 3_600;
                Sample::new(start, start + 3_600, 500.0)
            })
            .collect();
        PageOptions {
            coverage: Coverage::describe(&samples, 1, 1, &[5], Grouping::Month, UTC, 24 * 3_600),
            ..options()
        }
    }

    fn options() -> PageOptions {
        PageOptions {
            entity: "sensor.solar_power".to_string(),
            metadata: vec![("Source".to_string(), "statistics".to_string())],
            ..PageOptions::default()
        }
    }

    #[test]
    fn renders_a_complete_document() {
        let html = page(&analysis(Metric::Exceedance), &options());
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.trim_end().ends_with("</html>"));
        assert!(html.contains("<title>PV probability - sensor.solar_power</title>"));
        assert!(html.contains("<style>"));
        assert!(html.contains("sensor.solar_power"));
        assert!(html.contains("statistics"));
    }

    #[test]
    fn renders_one_plot_per_facet_with_a_table_twin() {
        let analysis = analysis(Metric::Exceedance);
        let html = page(&analysis, &options());
        assert_eq!(analysis.facets.len(), 1, "the sample data is all in June");
        assert_eq!(html.matches("class=\"facet-plot\"").count(), 1);
        assert_eq!(html.matches("<table>").count(), 1);
        assert!(html.contains("June as a table"));
        assert!(html.contains("<figcaption>"));
    }

    #[test]
    fn hovering_a_cell_is_what_reveals_its_readout() {
        let html = page(&analysis(Metric::Exceedance), &options());
        assert!(
            html.contains(".facet-plot .readout {"),
            "the readout is styled"
        );
        assert!(
            html.contains("display: none"),
            "readouts start hidden: {html:.0}"
        );
        assert!(
            html.contains(".facet-plot .cell:hover .readout { display: block; }"),
            "a plain :hover rule reveals it - no script, and no reliance on <title>"
        );
    }

    #[test]
    fn is_self_contained() {
        let html = page(&analysis(Metric::Exceedance), &options());
        // No network references of any kind: the file has to work from a USB stick.
        assert!(!html.contains("http://"), "external reference in output");
        assert!(!html.contains("https://"), "external reference in output");
        assert!(!html.contains("<script"), "the page needs no javascript");
        assert!(!html.contains("<link"), "no external stylesheet");
    }

    #[test]
    fn the_theme_switch_offers_auto_light_and_dark() {
        let html = page(&analysis(Metric::Exceedance), &options());

        assert_eq!(html.matches("name=\"pv-theme\"").count(), 3);
        assert!(
            html.contains("id=\"pv-theme-auto\" checked"),
            "auto is the default"
        );
        assert!(html.contains(">Light</label>"));
        assert!(html.contains(">Dark</label>"));
        assert!(html.contains("Colour theme"), "the group is labelled");
        assert_eq!(html.matches("<label for=\"pv-theme-").count(), 3);
        // Still no script: the switch is the stylesheet reacting to a checked radio.
        assert!(!html.contains("<script"));
    }

    #[test]
    fn an_explicit_choice_beats_the_system_setting_in_both_directions() {
        let html = page(&analysis(Metric::Exceedance), &options());

        // The system setting only decides while "Auto" is selected ...
        assert!(
            html.contains("#pv-theme-auto:checked ~ .page"),
            "the system rule must be scoped to the auto choice"
        );
        // ... and either explicit choice overrides it, in both directions.
        assert!(html.contains("#pv-theme-light:checked ~ .page"));
        assert!(html.contains("#pv-theme-dark:checked ~ .page"));
        assert!(
            !html.contains(":has("),
            "the switch must not depend on :has(), which is too new to rely on"
        );
    }

    #[test]
    fn the_plots_come_before_the_key_and_the_caveats() {
        let html = page(&analysis(Metric::Exceedance), &options_with_coverage());
        let at = |needle: &str| {
            html.find(needle)
                .unwrap_or_else(|| panic!("missing {needle}"))
        };

        assert!(
            at("class=\"meta\"") < at("class=\"facets\""),
            "the plots follow the header"
        );
        assert!(
            at("class=\"facets\"") < at("class=\"legend\""),
            "the key follows the plots"
        );
        assert!(
            at("class=\"legend\"") < at("class=\"coverage-summary\""),
            "the history is last"
        );
        assert!(
            at("class=\"coverage-summary\"") < at("class=\"page-footer\""),
            "the footer stays at the bottom"
        );
    }

    /// One month that is reliably sunny mid-morning to mid-afternoon and one that never
    /// gets anywhere near it, so the block has something to say in both directions.
    fn summer_and_winter() -> Analysis {
        let buckets = BucketSpec::new(500.0, 2_000.0).unwrap();
        let mut samples = Vec::new();
        let mut day = |start: i64, hours: std::ops::Range<i64>, watts: f64| {
            for offset in 0..3 {
                let midnight = start + offset * 86_400;
                for hour in hours.clone() {
                    let from = midnight + hour * 3_600;
                    samples.push(Sample::new(from, from + 3_600, watts));
                }
            }
        };
        day(
            parse_ha_datetime("2024-06-10 00:00:00").unwrap(),
            9..17,
            1_500.0,
        );
        day(
            parse_ha_datetime("2024-12-10 00:00:00").unwrap(),
            11..14,
            800.0,
        );

        let grid = build_grid(&samples, Grouping::Month, buckets, UTC);
        analyse(&grid, Metric::Exceedance, 3, &[])
    }

    #[test]
    fn the_reliable_window_sits_between_the_key_and_the_history() {
        let html = page(&analysis(Metric::Exceedance), &options_with_coverage());
        let at = |needle: &str| {
            html.find(needle)
                .unwrap_or_else(|| panic!("missing {needle}"))
        };

        assert!(
            at("class=\"legend\"") < at("class=\"reliable-window\""),
            "the window follows the key"
        );
        assert!(
            at("class=\"reliable-window\"") < at("class=\"coverage-summary\""),
            "and comes before the history"
        );
        assert!(html.contains("<h2>Reliable window</h2>"));
    }

    #[test]
    fn the_window_block_names_the_hours_and_the_criterion() {
        let mut options = options();
        options.reliable_watts = 1_000.0;
        let html = page(&summer_and_winter(), &options);

        assert!(html.contains("Earliest <strong>09:00</strong>"));
        assert!(html.contains("latest <strong>16:00</strong>"));
        assert!(
            html.contains("in every recorded minute"),
            "the default asks for certainty, and says so"
        );
        assert!(
            html.contains("to the end of the 16:00 hour"),
            "the last hour is inclusive and the wording has to make that plain"
        );
        // December drags the middle of the day down, which the block must not hide.
        assert!(html.contains("Not every hour in between clears it"));
    }

    /// The block's own text from `html`.
    fn reliable_block(html: &str) -> &str {
        let start = html
            .find("<section class=\"reliable-window\">")
            .expect("the block");
        let end = start + html[start..].find("</section>").expect("its end");
        &html[start..end]
    }

    #[test]
    fn summer_and_winter_each_get_one_sentence_after_the_note() {
        let mut options = options();
        options.reliable_watts = 1_000.0;
        let html = page(&summer_and_winter(), &options);
        let block = reliable_block(&html);
        let at = |needle: &str| {
            block
                .find(needle)
                .unwrap_or_else(|| panic!("missing {needle} in {block}"))
        };

        assert!(at("class=\"note\"") < at("<h3>Summer</h3>"));
        assert!(at("<h3>Summer</h3>") < at("<h3>Winter</h3>"));
        let summer = &block[at("<h3>Summer</h3>")..at("<h3>Winter</h3>")];
        let winter = &block[at("<h3>Winter</h3>")..];
        assert_eq!(
            summer,
            "<h3>Summer</h3><p>Earliest <strong>09:00</strong>, latest <strong>16:00</strong>: \
             from April to September at least <strong>1 kW</strong> is available in every \
             recorded minute of those hours.</p>",
            "June alone, without December pulling it apart"
        );
        assert_eq!(
            winter,
            "<h3>Winter</h3><p>No hour of the day reaches <strong>1 kW</strong> in every \
             recorded minute from October to March.</p>"
        );
    }

    #[test]
    fn a_season_with_no_data_says_so_in_place_of_a_window() {
        // Only 21 June.
        let html = page(&analysis(Metric::Exceedance), &options());
        let block = reliable_block(&html);
        assert!(block.contains("<h3>Summer</h3><p>Earliest"));
        assert!(
            block.contains("<h3>Winter</h3><p>Nothing was recorded from October to March.</p>")
        );
    }

    #[test]
    fn a_seasonal_span_with_an_hour_that_falls_short_says_so() {
        let buckets = BucketSpec::new(500.0, 2_000.0).unwrap();
        let samples: Vec<Sample> = (0..3)
            .flat_map(|day| {
                let midnight = parse_ha_datetime("2024-07-10 00:00:00").unwrap() + day * 86_400;
                (9..17).map(move |hour| {
                    let from = midnight + hour * 3_600;
                    // A cloud that comes over at noon every day.
                    let watts = if hour == 12 { 200.0 } else { 1_500.0 };
                    Sample::new(from, from + 3_600, watts)
                })
            })
            .collect();
        let grid = build_grid(&samples, Grouping::Month, buckets, UTC);
        let mut options = options();
        options.reliable_watts = 1_000.0;
        let html = page(&analyse(&grid, Metric::Exceedance, 3, &[]), &options);
        assert!(reliable_block(&html).contains(
            "from April to September at least <strong>1 kW</strong> is available in every \
             recorded minute of those hours. Some hours in between fall short.</p>"
        ));
    }

    #[test]
    fn the_facets_that_never_reach_the_threshold_are_named() {
        let mut options = options();
        options.reliable_watts = 1_000.0;
        let html = page(&summer_and_winter(), &options);
        assert!(
            html.contains("Never reached at any hour in December."),
            "the month that falls short has to be named"
        );
        assert!(!html.contains("in June and December"));

        // With a threshold both months clear, nobody is singled out.
        options.reliable_watts = 500.0;
        let html = page(&summer_and_winter(), &options);
        assert!(html.contains("Every month in the record reaches it"));
    }

    #[test]
    fn a_threshold_nothing_reaches_is_stated_rather_than_left_blank() {
        let mut options = options();
        options.reliable_watts = 1_000.0;
        options.reliable_probability = 1.0;
        let analysis = summer_and_winter();
        // Only December, where the panels never come close.
        let december = analysis.facet(11).expect("December has data");
        let window = analysis.window(&december.columns, 1_000.0, 1.0);
        assert!(window.is_empty());

        let html = page(&analysis, &options);
        assert!(html.contains("No hour reaches 1 kW in every recorded minute."));
        assert!(!html.contains("00:00 to the end of the 00:00"));
    }

    #[test]
    fn each_facet_states_its_window_above_its_table() {
        let mut options = options();
        options.reliable_watts = 1_000.0;
        let html = page(&summer_and_winter(), &options);

        let details = html
            .find("<details class=\"table-view\"")
            .expect("the expandable area");
        let line = html.find("class=\"window-line\"").expect("the window line");
        let table = html.find("<div class=\"table-scroll\"").expect("the table");
        assert!(
            details < line,
            "the line lives inside the fold, not above it"
        );
        assert!(line < table, "and it comes first once the fold is open");
        assert!(
            html.contains(
                "At least 1 kW in every recorded minute from 09:00 to the end of the 16:00 hour."
            ),
            "June's own window reads as a sentence"
        );
        // One line per facet, and no stray copy under the plot.
        assert_eq!(html.matches("class=\"window-line\"").count(), 2);
    }

    #[test]
    fn a_gentler_question_says_so_everywhere_it_is_asked() {
        let mut options = options();
        options.reliable_watts = 1_000.0;
        options.reliable_probability = 0.5;
        let html = page(&summer_and_winter(), &options);

        assert!(html.contains("for at least 50% of the recorded time"));
        assert!(!html.contains("in every recorded minute"));
        // Half the time is a low enough bar for the middle of the day to qualify again.
        assert!(!html.contains("Not every hour in between clears it"));
    }

    #[test]
    fn a_threshold_between_two_buckets_is_reported_at_the_edge_it_used() {
        let mut options = options();
        options.reliable_watts = 600.0; // 500 W buckets: answered from the 1 kW row
        let html = page(&summer_and_winter(), &options);
        assert!(html.contains("Rounded up from the 600 W asked for to the 1 kW bucket edge"));
        assert!(html.contains("At least 1 kW in every recorded minute"));
    }

    #[test]
    fn the_radios_come_before_the_page_they_style() {
        // A sibling selector only reaches forwards, so the inputs have to be first.
        let html = page(&analysis(Metric::Exceedance), &options());
        let first_input = html.find("class=\"theme-input\"").expect("the radios");
        let wrapper = html.find("<div class=\"page\">").expect("the wrapper");
        assert!(first_input < wrapper, "the radios must precede .page");
        assert!(html.contains("</div>\n</body>"), "the wrapper is closed");
    }

    #[test]
    fn defines_a_colour_for_every_level_in_both_themes() {
        let mut options = options();
        options.levels = 7;
        let html = page(&analysis(Metric::Exceedance), &options);
        for index in 0..7 {
            assert!(
                html.contains(&format!("--heat-{index}:")),
                "missing level {index}"
            );
            assert!(
                html.contains(&format!(".cells .c{index}")),
                "missing rule {index}"
            );
        }
        assert!(html.contains("prefers-color-scheme: dark"));
        // Both ramps must be present, not one flipped at runtime.
        assert!(html.contains(color::HEAT_LIGHT[0]));
        assert!(html.contains(color::HEAT_DARK[0]));
    }

    #[test]
    fn legend_covers_the_whole_probability_range() {
        let html = page(&analysis(Metric::Exceedance), &options());
        assert!(html.contains("<h2>Probability</h2>"));
        assert!(html.contains("class=\"swatch s0\""));
        assert!(html.contains(&format!("class=\"swatch s{}\"", color::DEFAULT_LEVELS - 1)));
        assert!(html.contains("fewer than"));
    }

    #[test]
    fn describes_the_metric_that_was_used() {
        let exceedance = page(&analysis(Metric::Exceedance), &options());
        assert!(exceedance.contains("at least that much"));
        assert!(exceedance.contains("exceedance metric"));

        let density = page(&analysis(Metric::Density), &options());
        assert!(density.contains("inside that power band"));
        assert!(density.contains("density metric"));
    }

    #[test]
    fn an_analysis_without_data_says_so() {
        let buckets = BucketSpec::new(50.0, 200.0).unwrap();
        let empty = analyse(
            &Grid::new(Grouping::Month, buckets, DayWindow::empty()),
            Metric::Exceedance,
            1,
            &[],
        );
        let html = page(&empty, &options());
        assert!(html.contains("nothing to plot"));
        assert!(!html.contains("class=\"facet-plot\""));
    }

    #[test]
    fn user_supplied_text_is_escaped() {
        let mut options = options();
        options.entity = "sensor.<script>alert(1)</script>".to_string();
        options.metadata = vec![("Note".to_string(), "a & b".to_string())];
        let html = page(&analysis(Metric::Exceedance), &options);
        assert!(!html.contains("<script>alert"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("a &amp; b"));
    }
}
