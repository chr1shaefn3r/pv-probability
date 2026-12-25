//! Holding what a user reads, and the code itself, to `NAMING.md`, for the tests.
//!
//! The dictionary there gives every thing one name, and beside it the words that are not
//! used for it. [`out_of_line`] finds those words in a README, in `--help`, on the console,
//! in a report or in the code's [`comments`] and [`identifiers`], and [`option_mismatches`]
//! sets a README's option table against `--help`.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::LazyLock;

/// The dictionary itself, so a row added to it is held to at once.
const NAMING: &str = include_str!("../../../NAMING.md");

/// A row of the dictionary: the name, and the words not to use for it, all in lower case.
struct Entry {
    name: String,
    not: Vec<String>,
    /// Whether the name contains a word that is not used for another, as "max gap" does.
    holds_another: bool,
}

static DICTIONARY: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    let mut entries: Vec<Entry> = NAMING
        .lines()
        .filter(|line| line.starts_with("| **"))
        .map(|line| {
            let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
            Entry {
                name: plain(cells[0]),
                not: cells[2]
                    .split(',')
                    .map(plain)
                    .filter(|word| word != "-")
                    .collect(),
                holds_another: false,
            }
        })
        .collect();
    assert!(!entries.is_empty(), "NAMING.md has no dictionary");
    let not: Vec<String> = entries.iter().flat_map(|entry| entry.not.clone()).collect();
    for entry in &mut entries {
        entry.holds_another = not.iter().any(|word| !places(&entry.name, word).is_empty());
    }
    entries
});

/// `text` in lower case on one line, without Markdown's marks.
fn plain(text: &str) -> String {
    text.replace(['*', '`'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Where `word`, or its plural, stands in `text` as a word of its own. A hyphen or an
/// underscore makes it part of another: an option, an id.
fn places(text: &str, word: &str) -> Vec<Range<usize>> {
    let part = |character: char| character.is_alphanumeric() || "-_".contains(character);
    // A plural in "-ies" shares all but the last letter.
    let (stem, plural) = match word.strip_suffix('y') {
        Some(stem) => (stem, "ies"),
        None => (word, "s"),
    };
    let endings = [plural, &word[stem.len()..]];
    text.match_indices(stem)
        .filter(|(at, _)| !text[..*at].ends_with(part))
        .filter_map(|(at, _)| {
            let after = at + stem.len();
            let ending = endings.into_iter().find(|ending| {
                text[after..]
                    .strip_prefix(ending)
                    .is_some_and(|rest| !rest.starts_with(part))
            })?;
            Some(at..after + ending.len())
        })
        .collect()
}

/// Every word in `text` that the dictionary has another name for, with what is around it
/// and the name to use instead.
///
/// A name may be explained in brackets behind it: `Heizkurve (heating curve)`.
pub fn out_of_line(text: &str) -> Vec<String> {
    let mut text = plain(text);
    // Such a name is a name all the same.
    for entry in DICTIONARY.iter().filter(|entry| entry.holds_another) {
        text = text.replace(&entry.name, "");
    }
    let mut found = Vec::new();
    for Entry { name, not, .. } in DICTIONARY.iter() {
        for place in not.iter().flat_map(|word| places(&text, word)) {
            let (before, after) = (&text[..place.start], &text[place.end..]);
            if before.ends_with(&format!("{name} (")) && after.starts_with(')') {
                continue;
            }
            let start = before.char_indices().rev().nth(39).map_or(0, |(at, _)| at);
            let end = after
                .char_indices()
                .nth(30)
                .map_or(text.len(), |(at, _)| place.end + at);
            found.push(format!("...{}...: say {name}", &text[start..end]));
        }
    }
    found
}

/// What a report shows and reads out: its text and its labels, without tags and styles.
pub fn visible_text(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        text.push_str(&rest[..open]);
        rest = &rest[open..];
        if rest.starts_with("<style") {
            rest = rest.find("</style>").map_or("", |end| &rest[end..]);
        }
        let end = rest.find('>').map_or(rest.len(), |end| end + 1);
        let tag = &rest[..end];
        if let Some((_, label)) = tag.split_once("aria-label=\"") {
            text.push(' ');
            text.push_str(label.split('"').next().unwrap_or_default());
            text.push(' ');
        }
        // Inline tags sit inside a sentence; every other ends one.
        let inline = ["b", "strong", "em", "a", "code", "span", "tspan"];
        let name = tag.trim_start_matches(['<', '/']);
        let name = name.split([' ', '>']).next().unwrap_or_default();
        if !inline.contains(&name) {
            text.push('\n');
        }
        rest = &rest[end..];
    }
    text.push_str(rest);
    text.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Where the option table of `readme` and the options `help` lists under `section` differ.
///
/// An option is written the same in both, its short form and placeholder included; one
/// with fixed choices lists them in place of the placeholder.
pub fn option_mismatches(help: &str, section: &str, readme: &str) -> Vec<String> {
    let listed: Vec<String> = help
        .lines()
        .skip_while(|line| *line != section)
        .skip(1)
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.trim().split_once("  "))
        .map(|(option, about)| {
            let option = option.trim_end_matches("...");
            match about.split_once("[possible values: ") {
                Some((_, values)) => {
                    let values = values.trim_end_matches(']').replace(", ", "|");
                    let name = option.split(" <").next().unwrap_or(option);
                    format!("{name} <{values}>")
                }
                None => option.to_string(),
            }
        })
        .filter(|option| option != "-h, --help" && option != "-V, --version")
        .collect();
    assert!(!listed.is_empty(), "--help has no options under {section}");

    // The first cell of every row that starts with an option: one in every code span.
    let documented: Vec<String> = readme
        .lines()
        .filter(|line| line.starts_with("| `-"))
        .flat_map(|line| {
            let row = line[2..].replace("\\|", "\u{0}");
            let cell = row.split('|').next().unwrap_or_default().to_string();
            cell.split('`')
                .skip(1)
                .step_by(2)
                .map(|option| option.replace('\u{0}', "|"))
                .collect::<Vec<_>>()
        })
        .collect();

    let missing = listed
        .iter()
        .filter(|option| !documented.contains(option))
        .map(|option| format!("missing from the README: {option}"));
    let unknown = documented
        .iter()
        .filter(|option| !listed.contains(option))
        .map(|option| format!("not in --help: {option}"));
    missing.chain(unknown).collect()
}

/// What the comments in Rust source say, every run of comment lines as one paragraph, without
/// the code they quote: an identifier in backticks is the code's name, not a word.
pub fn comments(source: &str) -> String {
    let mut text = String::new();
    for line in source.lines() {
        let line = line.trim_start();
        let comment = if line.starts_with("//") {
            Some(line)
        } else {
            // Behind code, a comment stands off by a space; the slashes of an address do not.
            line.split_once(" // ").map(|(_, comment)| comment)
        };
        match comment {
            Some(comment) => {
                text.push_str(comment.trim_start_matches(['/', '!']).trim());
                text.push(' ');
            }
            None if !text.ends_with('\n') => text.push('\n'),
            None => {}
        }
    }
    // A code span may run over the end of a line, but not out of its paragraph.
    text.lines()
        .map(|paragraph| {
            paragraph
                .split('`')
                .step_by(2)
                .collect::<Vec<_>>()
                .join("`")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every identifier in Rust source, as it is written. Strings and comments are skipped.
pub fn identifiers(source: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut rest = source;
    while let Some(first) = rest.chars().next() {
        let length = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/").map_or(rest.len(), |end| end + 2)
        } else if first == '"' {
            quoted(rest, '"')
        } else if first == '\'' {
            // A character ends with a quote as well; a lifetime does not.
            let mut inside = rest[1..].chars();
            match (inside.next(), inside.next()) {
                (Some('\\'), _) | (Some(_), Some('\'')) => quoted(rest, '\''),
                _ => 1,
            }
        } else if first.is_alphabetic() || first == '_' {
            let end = rest
                .find(|character: char| !character.is_alphanumeric() && character != '_')
                .unwrap_or(rest.len());
            let (name, after) = rest.split_at(end);
            let hashes = after.len() - after.trim_start_matches('#').len();
            if ["r", "br"].contains(&name) && after[hashes..].starts_with('"') {
                let closing = format!("\"{}", "#".repeat(hashes));
                let text = end + hashes + 1;
                rest[text..]
                    .find(&closing)
                    .map_or(rest.len(), |at| text + at + closing.len())
            } else {
                if name != "b" || !after.starts_with(['"', '\'']) {
                    found.insert(name.to_string());
                }
                end
            }
        } else if first.is_ascii_digit() {
            // The unit behind a number, as in `1_usize`, is part of it.
            rest.find(|character: char| !character.is_alphanumeric() && character != '_')
                .unwrap_or(rest.len())
        } else {
            first.len_utf8()
        };
        rest = &rest[length..];
    }
    found
}

/// How long the string or character that `text` begins with is, both its quotes included.
fn quoted(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (at, character) in text.char_indices().skip(1) {
        match character {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            _ if character == quote => return at + character.len_utf8(),
            _ => {}
        }
    }
    text.len()
}

/// An identifier as the words it is made of: `longest_outage` and `LongestOutage` alike are
/// "longest outage".
pub fn words(identifier: &str) -> String {
    let mut words = String::new();
    let mut before = '_';
    for character in identifier.chars() {
        if character == '_' || (character.is_uppercase() && before.is_lowercase()) {
            words.push(' ');
        }
        if character != '_' {
            words.extend(character.to_lowercase());
        }
        before = character;
    }
    words.trim().to_string()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

    #[test]
    fn a_word_the_dictionary_has_another_name_for_is_found() {
        let found = out_of_line("The plot is a flame graph\nof the last year.");
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].contains("the plot is a flame graph of"),
            "{found:?}"
        );
        assert!(found[0].ends_with("say heatmap"), "{found:?}");
        assert_eq!(out_of_line("Two FLAME GRAPHS").len(), 1, "plural, any case");
        assert_eq!(out_of_line("a flame\n    graph").len(), 1, "across lines");
        assert_eq!(
            out_of_line("two capacities each"),
            ["...two capacities each...: say battery, its size"],
            "plural in -ies"
        );
        assert!(out_of_line("The plot is a heatmap.").is_empty());
    }

    #[test]
    fn a_word_inside_another_is_not_found() {
        assert!(
            out_of_line("sensor.outdoor_temperature").is_empty(),
            "an id"
        );
        assert!(out_of_line("the underfloor heating").is_empty());
        assert!(out_of_line("capped at `--max-gap`").is_empty(), "an option");
        assert!(
            out_of_line("Max gap 15 min").is_empty(),
            "a name of its own"
        );
        assert_eq!(out_of_line("a gap of two days").len(), 1);
    }

    #[test]
    fn a_name_may_be_explained_in_brackets() {
        assert!(out_of_line("the Heizkurve (heating curve) is set").is_empty());
        assert!(out_of_line("the **Heizkurve** (heating curve) is set").is_empty());
        assert_eq!(out_of_line("the heating curve is set").len(), 1);
    }

    #[test]
    fn a_report_is_read_without_its_tags_and_styles() {
        let text = visible_text(
            "<style>.gap { color: red }</style><p class=\"gap\">One &amp; <b>two</b></p>\
             <svg aria-label=\"likelihood by hour\"></svg>",
        );
        assert!(text.contains("One & two"), "{text}");
        assert!(text.contains("likelihood by hour"), "{text}");
        assert!(!text.contains("gap"), "{text}");
    }

    const HELP: &str = "Usage: tool [OPTIONS]

Options:
      --group <GROUP>  By what [default: month] [possible values: month, week]
      --min <KWH>      The smallest
  -o, --out <FILE>     Where to
  -v, --verbose...     Say more
  -h, --help           Print help

Reading the database:
      --db <FILE>  A copy
";

    #[test]
    fn a_table_that_repeats_the_help_has_no_mismatches() {
        let readme = "| Option | Default |\n|---|---|\n| `--group <month\\|week>` | `month` |\n\
                      | `--min <KWH>` | `1` |\n| `-o, --out <FILE>` | |\n| `-v, --verbose` | |\n";
        assert_eq!(option_mismatches(HELP, "Options:", readme), [""; 0]);
        let shared = "| `--db <FILE>` | required |\n";
        assert_eq!(
            option_mismatches(HELP, "Reading the database:", shared),
            [""; 0]
        );
    }

    #[test]
    fn a_table_that_differs_from_the_help_is_told_both_ways() {
        let readme =
            "| `--group <GROUP>` | |\n| `--min <K>` / `--gone` | |\n| `-o, --out <FILE>` | |\n";
        assert_eq!(
            option_mismatches(HELP, "Options:", readme),
            [
                "missing from the README: --group <month|week>",
                "missing from the README: --min <KWH>",
                "missing from the README: -v, --verbose",
                "not in --help: --group <GROUP>",
                "not in --help: --min <K>",
                "not in --help: --gone",
            ]
        );
    }

    #[test]
    fn comments_are_read_without_the_code_around_and_inside_them() {
        let source = [
            "//! About flame",
            "//! graphs.",
            "",
            "let gap = 1; // behind it",
            "    /// Calls [`gaps`] and `time",
            "    /// zone`.",
            "let url = \"http://bought\";",
        ];
        let text = comments(&source.join("\n"));
        assert!(text.contains("About flame graphs."), "{text}");
        assert!(text.contains("behind it"), "{text}");
        assert!(text.contains("Calls"), "{text}");
        for code in ["let", "gap", "zone", "bought"] {
            assert!(!text.contains(code), "{code}: {text}");
        }
    }

    /// Every Rust file below `directory`.
    fn sources(directory: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                found.extend(sources(&path));
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(path);
            }
        }
        found.sort();
        found
    }

    /// What `check` finds in every Rust file of the workspace, behind the file's name.
    fn in_every_crate(check: impl Fn(&str) -> Vec<String>) -> Vec<String> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let files = [sources(&root.join("crates")), sources(&root.join("tools"))].concat();
        assert!(files.len() > 30, "only {} files", files.len());
        files
            .iter()
            .flat_map(|path| {
                let place = path.strip_prefix(&root).unwrap().display().to_string();
                check(&std::fs::read_to_string(path).unwrap())
                    .into_iter()
                    .map(move |found| format!("{place}: {found}"))
            })
            .collect()
    }

    #[test]
    fn the_comments_in_every_crate_use_the_names_of_the_dictionary() {
        let found = in_every_crate(|source| out_of_line(&comments(source)));
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    #[test]
    fn identifiers_are_read_without_the_strings_and_comments_beside_them() {
        let source = [
            "/// Not `this`.",
            "fn longest<'life>(of: &'life str) -> char { // nor this",
            "    let text = \"nor \\\" this\"; /* nor this */",
            "    let raw = r#\"nor \"this\"\"#;",
            "    if text == raw { '\"' } else { 'x' }",
            "}",
        ];
        let found = identifiers(&source.join("\n"));
        for name in ["longest", "life", "of", "text", "raw", "else"] {
            assert!(found.contains(name), "{name}: {found:?}");
        }
        for other in ["this", "nor", "Not", "x", "r"] {
            assert!(!found.contains(other), "{other}: {found:?}");
        }
    }

    #[test]
    fn an_identifier_is_read_as_its_words() {
        assert_eq!(words("longest_outage"), "longest outage");
        assert_eq!(words("LongestOutage"), "longest outage");
        assert_eq!(words("STRIP_SPACE"), "strip space");
        assert_eq!(words("DIN_V18599"), "din v18599");
    }

    /// Names of the standard library and of chrono, which are theirs to choose.
    const NOT_OURS: [&str; 2] = ["with_capacity", "TimeZone"];

    #[test]
    fn the_identifiers_in_every_crate_use_the_names_of_the_dictionary() {
        let found = in_every_crate(|source| {
            identifiers(source)
                .into_iter()
                .filter(|identifier| !NOT_OURS.contains(&identifier.as_str()))
                .flat_map(|identifier| {
                    out_of_line(&words(&identifier))
                        .into_iter()
                        .map(move |found| format!("{identifier}: {found}"))
                })
                .collect()
        });
        assert!(found.is_empty(), "{}", found.join("\n"));
    }
}
