# hydronic-balancing

A hydronic balancing done by hand comes down to one test, repeated: open every valve, shut
the interior doors, turn the night setback off, and wait for a few days of steady weather.
The rooms then settle where their radiators put them, and how far apart they settle says
everything:

* **The spread** between the rooms is what the valves are for. With every valve open, the
  room that settles coldest against its target is the one the heating has to reach - the
  reference room. Every room that settles warmer than it gets its valve throttled, the
  furthest first, until they all settle together.
* **The level** they settle at together is what the heating curve is for. If even the
  reference room, its valve fully open, settles above its target, the curve gives more
  than the house needs; below it, too little.

`hydronic-balancing` reads every room's thermometer from a Home Assistant recorder
database over the days of each run, and says both: which valves to throttle, and where
the heating curve of a Viessmann Vitotronic should go. Runs at different outside
temperatures together tell the curve's slope as well as its level. You keep the record -
the days, the curve, every room's target and what was changed - in a
[runs file](#the-runs-file) beside the rooms file, and the report reads it back run by run.

![The runs at a glance, and the first run: every room against its target, the coldest marked, and what to throttle](docs/example-light.png)

*(From the synthetic [demo database](../../README.md#quick-start) with 790 days: a
two-storey house balanced over five runs in January and February 2025, made up - but the
reading is the real one.)*

It is one of the [Home Assistant energy analyzer](../../README.md) tools: see there for
[getting the database](../../README.md#getting-the-database), [finding the right
entity](../../README.md#finding-the-right-entity) and the [options every tool
shares](../../README.md#shared-options). It reads the same [rooms
file](../heating-energy/README.md#the-rooms-file) as `heating-energy`, thermostat offsets
included.

## Running it

```sh
hydronic-balancing --db ha.db --outside-entity sensor.outdoor_temperature \
  --rooms rooms.toml --runs balancing.toml --tz Europe/Berlin
```

```
wrote hydronic-balancing.html: 5 runs, 4 settled, 67 kB, 3.81ms
run 1 (6 to 10 January 2025): settled over 3 days at -0.7 °C outside - spread 1.9 K: throttle Bedroom, Living room and Kitchen; Bathroom coldest against its target at +2.1 K: Niveau 0 to -4
run 2 (13 to 17 January 2025): settled over 4 days at 0.1 °C outside - spread 0.9 K: throttle Bedroom and Living room; Bathroom coldest against its target at -0.1 K: the curve fits
run 3 (20 to 24 January 2025): settled over 5 days at -0.5 °C outside - spread 0.1 K: balanced; Bathroom coldest against its target at 0.0 K: the curve fits
run 4 (10 to 14 February 2025): settled over 3 days at 7.7 °C outside - spread 1.5 K: throttle Bedroom, Kitchen and Office; Bathroom coldest against its target at -1.6 K: Niveau -4 to -1
run 5 (from 27 February 2025): not settled yet - Bedroom -1.0 K from 27 Feb to 28 Feb
heizkurve: Neigung 1.0, Niveau +5 - runs 1, 2, 3 and 4 (8.4 K apart outside) ask for Neigung 1.0, Niveau +5
covers 2025-01-06 to 2025-03-01 (55 days): 55 days observed (54 of them full days), no outage over 24 h

open /home/you/hydronic-balancing.html
```

Run it every day of a run, on a fresh copy of the database: until the rooms have settled
the report says which are still moving and by how much, and once they have, what the run
says.

The report has, from the top:

* **Runs**: every run in one table - its days, its curve, the outside, how many settled
  days it was read over, the reference room against its target, the spread, and what to
  do next.
* **One panel per run**, in the file's order: its comment as written, the curve, the supply
  it gave and the outside; then two verdicts side by side - **Spread**, for the valves, and
  **Heizkurve**, for the curve - and a chart of every room against its target, the
  reference room's line dashed and the band within the tolerance of it shaded. A bar
  reaching past the band is a valve to throttle; hovering a bar says by how much. The
  table below it gives the same in figures, and every day of the run opens below that,
  each room's daily mean against its target.
* **Heizkurve**: the curve the runs together ask for, drawn against the curves they ran on,
  with what each run gave and what it needed.
* **Before every run**: what every run has to make sure of, so that its rooms say
  something about the valves and the curve and nothing else.
* **History**: what the outside thermometer covered over the runs.

![A mild run: every room below its target, the curve giving too little, and the note that a mild run is for the curve rather than the valves](docs/mild-run-light.png)

## The runs file

The balancing's record, one `[[run]]` after the other, in TOML:

```toml
[targets]
default = 20
"Living room" = 21
Bedroom = 18.5
Bathroom = 22

[[run]]
first_day = 2025-01-06
last_day = 2025-01-10
heizkurve = { neigung = 1.4, niveau = 0 }
comment = """
Everything as found: every thermostat head off and every valve insert at 6, fully open."""

[[run]]
first_day = 2025-01-13
heizkurve = { neigung = 1.4, niveau = -4 }
targets = { Bedroom = 18 }
comment = """
Niveau 0 to -4, as run 1 suggested.
Inserts: bedroom 6 to 4, living room 6 to 5, kitchen 6 to 5."""
```

* **`first_day`** and **`last_day`**: the days the conditions held, both included. The last
  run may leave out its `last_day` while it is still going; it is then read up to the last
  day on record. Runs go in order and do not overlap.
* **`heizkurve`**: the heating curve on the boiler for the whole run - `neigung` (0.2 to
  3.5) and `niveau` (-13 to +40 K), and `raumsoll`, the normal room temperature, where it
  is not the 20 °C a Vitotronic comes set to.
* **`[targets]`**: the temperature every room should settle at, for every run. A room is
  named alone, or within its floor where two floors have one of the same name -
  `"First floor" = { Bathroom = 22 }` - and `default` stands for every room not named. A
  run's own `targets` override them for that run alone. Every room in the rooms file needs
  one, from 10 to 30 °C.
* **`comment`**: what was changed before the run, valve by valve, and anything else worth
  knowing later. The report shows it as written, line breaks included.

[`balancing.example.toml`](balancing.example.toml) is a complete one, matching the demo
database. Mistakes are named rather than guessed around: an unknown key, a room the rooms
file does not have, a room without a target, a curve no Vitotronic can be set to, runs out
of order or overlapping, and a run without a `last_day` that is not the last all stop the
tool with the run or the room named in the message.

The tool never knows how far a valve is open - only you do, so write it in the comment. It
assumes the reference room's valve stays fully open, and says so.

## How a run is read

* **A day counts when it was recorded.** The outside thermometer and every room's have to
  have covered `--min-day-coverage` of it (90% by default); days that fall short are left
  out and named. A room with no reading on any day of a run is left out of that run rather
  than every day of it.
* **A run is read once it has settled.** The house takes a day or two to find its level
  after the valves open. A run is read over its last days on which every room's daily mean
  stayed within `--settled-within` (0.4 K), two days at least: the earlier days are the
  house still moving. Until then the run is "not settled yet", and the report names the
  rooms that moved most between its last two days.
* **The reference room is the coldest against its target.** The spread is how far the
  warmest room settled above it. A room more than `--tolerance` (0.5 K) above it gets
  throttled, the furthest first, and the run is balanced when none does. A reference room
  1.5 K or more below the next coldest is worth a look before the curve is raised for it
  alone: a radiator not bled, not hot all over, or too small for its room.
* **The curve fits when the reference room is within the tolerance of its target.**
  Otherwise the report gives the Niveau change, in whole kelvin as the boiler takes it,
  that would have put the reference room on its target - and the Raumsoll change that
  moves the supply as far.
* **What it would have needed comes from the radiator.** A radiator gives off heat with the
  water's excess over the room to the power 1.3, and the room loses it in step with how
  much warmer it is than the outside. From the supply the curve gave and where the
  reference room settled, that says what supply would have put it on its target - with no
  assumption about whether the curve set was the right one. It is an estimate, closest for
  runs that were close already, which is why a run follows every change.
* **Weather.** A run's outside daily means more than 3 K apart are noted: a house follows
  the weather a day or more behind. A run milder than 5 °C is noted too, where it calls for
  throttling: the spread between rooms shifts with the weather, a room kept cooler running
  warmer in the mild, and the valves have to suit the cold. A mild run is worth most for
  the curve's slope.

## The heating curve

A Vitotronic asks for a supply temperature from the outside temperature, by the formula
commonly given for it:

```
supply = Raumsoll + Niveau - Neigung · Δ · (1.4347 + 0.021 · Δ + 247.9·10⁻⁶ · Δ²)
Δ      = outside - Raumsoll
```

At 0 °C outside and the factory settings - Neigung 1.4, Niveau 0, Raumsoll 20 °C - that is
about 51 °C, and at -10 °C about 63 °C. The Niveau moves the whole curve up or down alike;
the Neigung turns it about the Raumsoll, so it decides how much more the cold days get
than the mild ones.

Each settled run whose coldest room is the reference room is a point: at its outside
temperature, the supply that would have put the reference room on its target. Runs that
lie at least 5 K apart outside give a curve through those points by least squares - a
Neigung to a tenth and a Niveau to a kelvin, as the boiler takes them. Fewer give the level
only: the Neigung set now, with the Niveau that meets the latest run's need. A run whose
coldest room is another one is left out of it - most likely a valve throttled too far - and
the report says so.

![The heating curve the runs ask for, against the ones they ran on, with what each run gave and needed](docs/curve-light.png)

Raising the Niveau and lowering it are not the only answer: a reference room needing more
in the mild than the cold provides is a curve too steep, and lowering the Niveau to make
up for it leaves the house cold in mild weather. That is what the demo house shows: run 3
fits at -0.5 °C on Neigung 1.4 and Niveau -4, run 4 at 7.7 °C on the same curve is 1.6 K
short, and the runs together ask for Neigung 1.0 and Niveau +5.

## Before every run

The report ends with what every run has to make sure of - and the run's comment is where
to note anything that did not hold:

1. **Every valve open.** Thermostat heads off, or turned to their highest setting; smart
   thermostats set to their maximum, so they never close. The valve inserts or return
   valves stay where this run tests them - fully open on the first run.
2. **Interior doors shut**, so a warm room cannot heat the one next to it.
3. **No night setback.** The boiler on permanent normal heating, no reduced phases, no
   holiday programme, and no room thermostat steering it.
4. **The heating curve as written down**, from the first day to the last.
5. **Windows shut, nothing else heating**: no stove, fan heater or open oven.
6. **Steady weather**, best cold and overcast: sun through a south window warms that room
   and not the rest.
7. **Thermometers in the room, not on the radiator.** A radiator thermostat reads the air
   beside the radiator, warmest just when its valve is open. A room whose thermometer has
   an offset setting, as a radiator thermostat does, is named under the list.
8. **Three days at least**: a day for the house to settle, and two that agree.
9. **One change between runs, written down**: which valve, from what to what.

![A run still going, in the dark theme: the bedroom still falling towards its new target](docs/settling-dark.png)

## Options

| Option | Default | What it does |
|---|---|---|
| `--outside-entity <ID>` | required | The outdoor thermometer, e.g. `sensor.outdoor_temperature` |
| `--rooms <FILE>` | required | The [rooms file](../heating-energy/README.md#the-rooms-file): floors, rooms and their thermometers |
| `--runs <FILE>` | required | The [runs file](#the-runs-file): every run's days, curve, targets and comment |
| `--tolerance <K>` | `0.5` | How far apart rooms may settle against their targets and count as balanced, and how far the reference room may sit from its target before the curve should move |
| `--settled-within <K>` | `0.4` | How far a room's daily means may stray over the days a run is read over |
| `--min-day-coverage <F>` | `0.9` | How much of a day a thermometer must cover for the day to count |
| `--threads <N>` | one per core | Cap the rayon worker threads |
| `-o, --out <FILE>` | `hydronic-balancing.html` | Where to write the report |
| `-v` | off | Print row counts, thread count and timings |

Plus the [options every tool shares](../../README.md#shared-options): `--db`,
`--list-entities`, `--source`, `--stat`, `--tz`, `--from` / `--to`, `--max-gap`, `--scale`
and `--gap-threshold-hours`. Only the runs' days are read; `--from` and `--to` narrow them
further, and leave out a run that lies wholly outside them.

Cheap thermometers are accurate to a few tenths of a degree, so a `--tolerance` much
below 0.3 asks more of them than they can tell. What counts is that they are consistent:
a thermometer reading half a degree high reads it high in every run, so put the same
thermometer in the same room for every run.

## Limits

* **One heating circuit.** The curve is read for the rooms in the rooms file as one
  circuit; a house with a second circuit - underfloor heating downstairs, say - wants a
  rooms file per circuit.
* **A radiator, not a floor.** The estimate of what a room needed assumes radiators
  (exponent 1.3); underfloor heating answers closer to 1.1, so read its curve suggestion
  as a direction rather than a figure.
* **The supply the curve asks for, not the one delivered.** The tool works the supply out
  from the curve recorded for the run, not from the boiler, so a boiler that cannot reach
  it - or a mixing valve in between - shows up as a curve that seems to give too little.
