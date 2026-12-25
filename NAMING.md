# Naming

One thing has one name wherever a user meets it: the READMEs, the options and their
`--help`, the console, the HTML reports and the config files. Look a name up here before
writing it. Something new gets its row in the same commit, and a name that changes, changes
everywhere at once.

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
- **German only for what the owner's equipment or paperwork calls it.** It is explained in
  English once, where it first appears, and then used alone.

## Dictionary

| Name | What it is | Not |
|---|---|---|
| **report** | the HTML file a tool writes | page |
| **recorder database** | the copy of `home-assistant_v2.db` a tool reads | - |
| **History** | the block that says what the recorder covered | - |
| **sensor** | what measures; **entity** only for its id, as in options and errors | - |
| **thermometer** | a sensor for temperature | temperature sensor |
| **outside** | the air around the house: `--outside-entity`, outside temperature | outdoor |
| **outage** | time in which the recorder has no readings | gap |
| **coverage** | the share of a day or slot that readings stand behind | - |
| **timezone** | one word, as in `--tz <TZ>` | time zone |
| **solar power** | what the solar array makes; PV only in the name `pv-probability` | photovoltaic |
| **import** | energy drawn from the grid: `--import-entity` | bought, drawn |
| **export** | energy fed into the grid: `--export-entity`; it earns the **feed-in price** | fed back |
| **consumption** | all the electricity the house uses: `--consumption-entity` | load |
| **battery**, its **size** | the home battery and its nominal kWh: `--min-size`, `--sizes`; storage only in the tool's name | capacity |
| **probability** | how often a power was reached: `--min-probability` | likelihood |
| **heatmap** | the plot of probabilities by hour and power | flame graph |
| **heating energy** | the energy that heats the rooms; **water heating** is counted apart | - |
| **heat loss coefficient** | W/K the building loses, the slope of the line | - |
| **run** | one stretch of days of a hydronic balancing | - |
| **Heizkurve** | the boiler's heating curve, set by **Neigung**, **Niveau** and **Raumsoll** | heating curve |
| **underfloor** | a room heated by **floor loops** rather than radiators | floor heating |
| **setting** | where a valve or loop is set: a **presetting** for a valve, l/min for a loop | - |
| **Lastprofil** | the hourly load profile a solar calculator takes; **H0** is the standard one | - |

## Not in line yet

Do not copy these. Remove a line once it is fixed.

- `--gap-threshold-hours`, shared by every tool, is about outages.
- `pv-probability` says "Solar power likelihood" and "Likelihood" in its report, and "flame
  graph" in its README and `--help`.
- `lastprofil`'s report is titled "Lastprofil against H0".
- `hydronic-balancing` says both "Heizkurve" and "heating curve" in its report and README, and
  its runs file, `--runs`, is `balancing.toml` in every example.
- `energy-storage-payback-period` says "fed back", "bought" and "capacity" beside export,
  import and size; `lastprofil`'s options say "fed back" and "drawn" as well.
- "Outdoor thermometer" stands beside `--outside-entity` in the heating tools.
- The READMEs' option tables shorten the placeholders (`<ID>`, `<P>`, `<H>`), and all but
  `lastprofil`'s leave out `--verbose`.
