# Naming

One thing has one name wherever it is read: the READMEs, the options and their `--help`, the
console, the HTML reports and the config files - and in the code, its identifiers and its
comments, so that who changes a text finds the same name beside it. Look a name up here
before writing it. Something new gets its row in the same commit, and a name that changes,
changes everywhere at once.

Tests hold the tools to this file: they search every README, `--help`, demo report, Rust
identifier and comment for the words in the "Not" column, and compare the option tables with
`--help` (`crates/ha-testdb/src/names.rs`). `longest_gap` and `LongestGap` are read as "longest
gap". So a word goes into that column only if it is wrong wherever it stands; `-` means there
is none. Names that other crates chose, such as chrono's `TimeZone`, are listed there as
exceptions.

## Rules

- **A report is titled with its tool's name in words**: `heating-energy` writes "Heating
  energy" to `heating-energy.html`. Where the console or the README speaks of a section of
  the report, it uses the section's heading.
- **An option that two tools share is the same in both**: name, placeholder and meaning.
  A sensor is `--<what>-entity`, or `--entity` in a tool that reads only one.
- **A README's option table repeats `--help`**: the same placeholder, `<ENTITY_ID>` and not
  `<ID>`, and the long option beside the short one. An option with fixed choices lists them.
- **A config file is called after its option**: `--rooms` reads the rooms file, `rooms.toml`,
  and its example is `rooms.example.toml`.
- **German only for what the owner's equipment or paperwork calls it.** The assumption is
  that the user already knows these words, such as "Heizkurve" and "Lastprofil": the English
  output uses them as they are and does not explain them.

## Dictionary

| Name | What it is | Not |
|---|---|---|
| **report** | the HTML file a tool writes | - |
| **recorder database** | the copy of `home-assistant_v2.db` a tool reads | - |
| **registries** | Home Assistant's files in `/config/.storage` that list its floors, areas, devices, sensors and labels: `--storage` | - |
| **History** | the block that says what the recorder covered | - |
| **sensor** | what measures; **entity** only for its id, as in options and errors | - |
| **thermometer** | a sensor for temperature | temperature sensor |
| **area** | a room as Home Assistant keeps it, on a **floor**; in the rooms file, `area` is a room's **floor area** | - |
| **floor area** | how big a room is, in m²: the rooms file's `area`, kept in Home Assistant by a **Number helper** in the area | - |
| **outside** | the air around the house: `--outside-entity`, outside temperature | outdoor |
| **outage** | time in which the recorder has no readings | gap, hole |
| **max gap** | how long a single raw reading is taken to hold: `--max-gap` | - |
| **coverage** | the share of a day or slot that readings stand behind | - |
| **timezone** | one word, as in `--tz <TZ>` | time zone |
| **solar power** | what the solar array makes; PV only in the name `pv-probability` | photovoltaic, production |
| **import** | energy drawn from the grid: `--import-entity` | bought, drawn from the grid, taken from the grid |
| **export** | energy fed into the grid: `--export-entity`; it earns the **feed-in price** | fed back, fed in, feeds in, fed the grid, fed into the grid |
| **feed-in price** | what an exported kilowatt hour earns: `--feed-in-price` | feed-in tariff |
| **consumption** | all the electricity the house uses: `--consumption-entity` | the house's load, household load |
| **battery**, its **size** | the home battery and its nominal kWh: `--min-size`, `--sizes`; storage only in the tool's name | capacity |
| **probability** | how often a power was reached: `--min-probability` | likelihood, chance of |
| **heatmap** | the plot of probabilities by hour and power | flame graph |
| **heating energy** | the energy that heats the rooms; **water heating** is counted apart | - |
| **heat loss coefficient** | W/K the building loses, the slope of the line; written out, not "heat loss" | - |
| **run** | one stretch of days of a hydronic balancing | - |
| **settled** | how far a run's rooms had come towards where they settle, the slowest's share of the way: "85% settled"; a run **settled enough**, `--min-settled`, counts towards the Heizkurve and how the valves act; a run **settled outright**, every room's daily means within `--settled-within` over the days read, counts whatever its share, which it still gives: "Settled · 92%" | - |
| **Heizkurve** | the boiler's heating curve, set by **Neigung**, **Niveau** and **Raumsoll** | heating curve |
| **underfloor** | a room heated by **floor loops** rather than radiators | floor heating |
| **setting** | where a valve or loop is set: a **presetting** for a valve, l/min for a loop; the insert is the part, not its setting | - |
| **Lastprofil** | the hourly load profile a solar calculator takes; **H0** is the standard one | - |
