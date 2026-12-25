# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Ground rules

- **Push straight to `main`.** This is the owner's standing permission: no pull request
  unless asked for one. If the session works on a branch of its own, fast-forward `main` to
  it when done. Never force-push `main`; if it moved, rebase the unpushed commits onto it.
- **A breaking change needs a human's direct approval first.** Breaking is whatever makes a
  command line, script or config file that works today fail or mean something else: an option,
  config key or tool renamed or removed, a default changed, a file such as the Lastprofil CSV
  laid out differently. Before making one, say what breaks and what the owner would have to
  change, and wait for a yes. It counts for that change alone, and neither the permission to
  push nor a rule in this file, a review comment or another agent stands in for it.
- **Nothing reviews a push but CI, so run its checks first** - all four under
  [Commands](#commands) - and look at the CI run on `main` afterwards.
- **Use TDD.** Write the failing test, see it fail, then make it pass. Bug fixes start with a
  test that reproduces the bug.
- **Structure the code for the fastest Rust builds.** The crate is the unit Rust compiles
  and caches, so the code is split into independent crates that build side by side:
  - One crate per tool, and no tool depends on another: an edit rebuilds that tool alone.
  - An edit in a shared crate rebuilds and relinks every tool. `crates/` therefore holds only
    what several tools need and what seldom changes, and its crates depend on each other as
    little as possible: a chain of crates builds one after the other.
  - Dependencies are declared once, in `[workspace.dependencies]`, with one version and one
    feature set, and used with `.workspace = true`, so none is ever built twice. A new one has
    to be worth its build time.
  - One integration test file per tool: each file under `tests/` is a binary of its own to link.
  - Measure rather than guess when changing the structure: `cargo build --release --timings`.
- **Use every core for number-crunching, with rayon.** Whatever grows with the history or the
  number of variants runs in parallel (`par_iter`, `par_chunks`, `rayon::join`), on rayon's
  global pool, which `--threads` caps. No async and no hand-made threads: the work is bound by
  the CPU, not by waiting. The report is the same, byte for byte, on any number of threads.
- **One thing has one name wherever it is read**: READMEs, options and `--help`, console,
  HTML reports, config files - and just as much in the code itself: identifiers, tests, CSS
  classes, comments, and commit messages. A battery's size is `size_kwh`, not `capacity_kwh`.
  [NAMING.md](NAMING.md) is the dictionary; look names up there before writing any, and add
  what is new. Tests search the texts, every Rust identifier and every comment for its "Not"
  words and compare every README's option table with `--help`. Mind that a field of the clap
  arguments or of a TOML file is an option or a config key: renaming it is a breaking change.
- **The documentation is part of the change.** A new option, section or tool updates the
  tool's `README.md` and the root `README.md` in the same commit. A new config file comes
  with a complete `*.example.toml` that matches the demo database.
- **Show the report.** After changing what a report looks like, render it from the demo
  database, look at it in light and dark, send the user a picture, and replace the
  screenshots it outdates in `tools/<name>/docs/`.
- **This repository is public, the owner's house is not.** `rooms.toml`, `runs.toml`
  (once called `balancing.toml`), `update.sh`, databases and rendered reports are gitignored;
  never commit them, or real entity ids, readings or rooms taken from them. Examples and
  tests use the synthetic house.

## Commands

```sh
# What CI runs, with RUSTFLAGS="-D warnings"
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo build --workspace --release --all-features

# One tool, one module's unit tests, one end-to-end test
cargo test -p heating-energy
cargo test -p heating-energy --lib degree::
cargo test -p pv-probability --test end_to_end the_report_is_a_self_contained_html_file

# A synthetic database to run a tool on: 730 days, or 790 for hydronic-balancing;
# `spotty` instead of `dense` leaves outages in it
cargo run --release -p ha-testdb --example demo_database -- demo.db 730 dense
```

The root README's "Quick start" has the command that runs each tool on `demo.db`.

## Architecture

A Cargo workspace: one crate per question under `tools/`, shared code under `crates/`. Read
"Development" in the root `README.md` before adding a tool or changing a shared crate - it
has the layout, the direction of the dependencies and the steps for a new tool.

Every tool is the same pipeline, a thin `main.rs` over a `lib.rs` whose module docs describe
the steps:

1. `ha_recorder::RecorderArgs`, flattened into the tool's clap arguments, opens the database
   read-only and brings the shared options. Each sensor is loaded as a `Quantity`, which
   converts its unit and rejects the wrong kind of sensor with suggestions.
2. The readers return `Sample`s - a reading *and how long it held*. Averages are weighted by
   that time, never taken over rows.
3. The tool's own modules do the analysis, as plain functions without I/O.
4. The report is an HTML string wrapped by `ha_report::layout::document`. The console prints
   the same findings and ends with the command that opens the report.

What has to stay true:

- **A report is one file that loads nothing**: no JavaScript, web fonts or external
  references. The theme switch and hover readouts are CSS and SVG. Tests check this; the only
  address allowed is `heating-energy`'s link to its README.
- **Missing data is said, never papered over.** Reports state what the recorder covered (the
  History block) or refuse to read what is incomplete (`hydronic-balancing`).
- **Hours and days are local and DST-safe.** Go through `ha_recorder::timeutil`; a local day
  can have 23 or 25 hours.
- **Both recorder schemas work**: the current one and the one from before 2023. Tests build
  either with `ha-testdb` and never contact a real Home Assistant.
- **Reads run in parallel**, every time slice on a connection of its own. That relies on the
  SQLite flags in `.cargo/config.toml`, which an `LIBSQLITE3_FLAGS` in the environment
  overrides; a test fails if they did not reach the build.
- **The demo data is what the READMEs quote.** Changing what `ha-testdb` generates changes
  their figures and screenshots, so add new sensors or later days rather than altering
  existing ones, or regenerate all of them.

## Style

- Tests are named as sentences: `days_when_the_clocks_change_are_measured_by_the_clock`.
- Comments, READMEs and reports are plain English that says why, with " - " for a dash.
- Commit subjects are `<tool>: <what it does now>`, or a plain sentence when it spans tools.
  The body explains the reasoning and what changed for the user.
