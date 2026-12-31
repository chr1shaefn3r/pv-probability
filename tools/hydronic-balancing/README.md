# hydronic-balancing

A hydronic balancing done by hand comes down to one test, repeated: open every valve and
every floor loop, shut the interior doors, turn the night setback off, and wait for a few
days of steady weather. The rooms then settle where their radiators and floors put them,
and how far apart they settle says everything:

* **The spread** between the rooms is what the valves are for. With everything open, the
  radiator room that settles coldest against its target is the one the heating has to
  reach - the reference room. Every room that settles warmer than it gets throttled, the
  furthest first - a radiator at its valve, a floor at its loop on the manifold - until they
  all settle together.
* **The level** they settle at together is what the Heizkurve is for. If even the reference
  room, fully open, settles above its target, the curve gives more than the rooms need;
  below it, too little.

`hydronic-balancing` reads every room's thermometer from a Home Assistant recorder
database over the days of each run, and says both: what to throttle, and where the
Heizkurve of a Viessmann Vitotronic should go. Runs at different outside temperatures
together tell the curve's slope as well as its level. You keep the record - the days, the
curve, every room's target, where every valve and floor loop was set and what else was
changed - in a [runs file](#the-runs-file) beside the rooms file, and the report reads it
back run by run. With the settings recorded, every run also says [where to set each valve and
loop](#valve-settings) for the next one: a Danfoss RA-N presetting, a flow in l/min.

![The runs at a glance, and what the first run says: throttle the bedroom, the living room and the kitchen's floor, with the presettings and the flow to try, and lower the Niveau](docs/example-light.png)

*(From the synthetic [demo database](../../README.md#quick-start) with 790 days: a
two-storey house with radiators, and underfloor heating in the kitchen and the bathroom on
the same curve, balanced over five runs in January and February 2025. Made up - but the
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
  --rooms rooms.toml --runs runs.toml --tz Europe/Berlin
```

```
wrote hydronic-balancing.html: 5 runs, 4 settled, 83 kB, 7.47ms
run 1 (6 to 12 January 2025): settled over 3 days at -0.5 °C outside (91% of the way: Bathroom +0.2 K to go) - spread 2.2 K: throttle Bedroom, Living room and Kitchen; Office coldest radiator room against its target at +2.2 K (Office needs 2.1 K more supply than Living room would): Niveau 0 to -4
  set for the next run: Bedroom N to 4.5, Living room N to 5.5 and Kitchen 2.0 to 1.5 l/min
run 2 (15 to 21 January 2025): settled over 5 days at 0.1 °C outside (86% of the way: Kitchen +0.1 K to go) - spread 1.2 K: throttle Bedroom and Living room; Office coldest radiator room against its target at +0.1 K: the curve fits
  set for the next run: Bedroom 4.5 to 3.5 and Living room 5.5 to 4
run 3 (24 to 30 January 2025): settled over 5 days at -0.5 °C outside (85% of the way: Kitchen +0.1 K to go) - spread 0.6 K: balanced; Office coldest radiator room against its target at +0.2 K: the curve fits
run 4 (8 to 14 February 2025): settled over 4 days at 7.6 °C outside (88% of the way: Bathroom -0.2 K to go) - spread 1.4 K: throttle Bedroom and Kitchen; Living room coldest radiator room against its target at -1.0 K: Niveau -4 to -2
  a mild run: set the valves by a run below 5 °C
run 5 (from 26 February 2025): 53% settled so far over 3 days at 3 °C outside (Bedroom -0.6 K to go) - spread 0.8 K: throttle Bedroom; Office coldest radiator room against its target at -0.1 K: the curve fits
  so far, set for the next run: Bedroom 2 to 1.5
heizkurve: Neigung 1.1, Niveau +2 - runs 1, 2, 3 and 4 (8.1 K apart outside) ask for Neigung 1.1, Niveau +2

open /home/you/hydronic-balancing.html
```

Run it every day of a run, on a fresh copy of the database: every day it says how settled
the rooms are - how far the slowest still has to go, and what share of the way it has come -
and what the run says so far. Once they are settled enough, the run counts.

The report has, from the top:

* **Runs**: every run in one table - its days, its curve, the outside, how many days it
  was read over and how settled they were, the reference room against its target, the
  spread, and what to do next.
* **One panel per run**, in the file's order: its comment as written, the curve, the supply
  it gave and the outside; then two verdicts side by side - **Spread**, for the valves and
  loops, and **Heizkurve**, for the curve - and a chart of every room against its target,
  the reference room's line dashed and the band within the tolerance of it shaded. A bar
  reaching past the band is a valve or a loop to set; hovering a bar says by how much. With
  the settings recorded, **Spread** ends with where to set each for the next run. The table
  below gives the same in figures, where every valve and loop was set among them, and every
  day of the run opens below that, each room's daily mean against its target.
* **Heizkurve**: the curve the runs together ask for, drawn against the curves they ran on,
  with what each run gave and what it needed.
* **Before every run**: what every run has to make sure of, so that its rooms say
  something about the valves and the curve and nothing else.

![A mild run: every room below its target, the curve giving too little, and the note that a mild run is for the curve rather than the valves](docs/mild-run-light.png)

## Radiators and floors

The [rooms file](../heating-energy/README.md#the-rooms-file) says which rooms are heated
from the floor; a room without it has radiators:

```toml
rooms = [
  { name = "Kitchen", sensor = "sensor.kitchen_temperature", heating = "underfloor" },
]
```

[`rooms-from-ha`](../rooms-from-ha/README.md#underfloor-heating) writes it for every area
labelled *Underfloor heating* in Home Assistant.

A room with both - a bathroom floor and a towel radiator - takes the one that does most of
the heating. Floors fed from the same curve as the radiators - through return temperature
limiters, say - change three things:

* **The curve follows the radiators.** The reference room is the coldest radiator room: a
  floor's temperature is set at its loop or its limiter rather than by the curve, so the
  curve is not raised for one.
* **A floor is set at its loop.** Throttling a floor means turning down its loop's flow
  meter on the manifold, and a floor more than the tolerance colder than the reference is
  opened further there; the report says which.
* **It follows the water nearly in step.** What a floor needed from the curve is worked out
  with its exponent, about 1.1, rather than a radiator's 1.3.

A house heated from the floor alone has no radiator to follow: its reference room is then
the coldest floor.

![The first run's rooms, floors among the radiators: where each valve and loop was set, the kitchen's loop to be turned down to 1.5 l/min, the bathroom's as it is](docs/floors-light.png)

## Undersupplied rooms

The lowest curve that heats every room is the one the coldest room needs, which is why it
is the reference. On a low supply temperature that room may just have the smallest
radiator: an old radiator sized for 70 °C water gives off a sixth of its rated heat at
35 °C. Setting the curve for it raises the supply for the whole house and has every other
room throttled down to match.

So every run says what its reference room costs: how much less supply the next coldest room
would need to be on its target - "Office needs 2.1 K more supply than Living room would".
Whether that is worth paying is yours to decide. To set the curve for the others instead,
list the room at the top of the runs file, before `[targets]`:

```toml
undersupplied = ["Office"]
```

The reference is then the coldest of the other rooms, and a listed room more than the
tolerance below it is named as short: once the curve puts the reference on its target, it
stays about that far short of its own, its valve fully open - until a bigger radiator goes
in. A listed room that keeps up is said to. A run's own `undersupplied` replaces the list
for that run, and a room is named alone or as `"First floor / Bathroom"`.

![The first run read with the office listed as undersupplied: the living room sets the curve, the office stays 1.3 K short, and the floors are to be opened at their loops](docs/undersupplied-light.png)

## Valve settings

Write down where every valve and floor loop was set, and every run says where to set them
for the next:

```toml
valve = "RA-N 15"

[[run]]
settings = { "Living room" = "N", Bedroom = "N", Kitchen = 2.0, Bathroom = 2.0 }

[[run]]
settings = { Bedroom = 4.5, Kitchen = 1.5 }
```

A radiator is set by its valve's presetting: 1 to 7 in half steps, or `"N"` for none -
fully open, as a Danfoss RA-N comes. A floor loop is set by its flow meter on the manifold,
in l/min. The first run names every room; a later run names the ones it changed, and every
other keeps its setting from the run before. `valve`, at the top of the file, is the
radiators' valve body, which the presettings are read by - `"RA-N 15"` for ½" pipe, the
usual one and the default, `"RA-N 10"` for ⅜", `"RA-N 20"` for ¾". The size is the pipe's
at the valve.

* **A room too warm is throttled until it would settle level with the reference room**,
  a floor below a radiator reference opened until it would, and a throttled reference
  opened to N again - unless the run is balanced. The setting closest to that is suggested,
  with how far the room should move; of two about as close, the smaller step.
* **Less water does not cut a radiator's heat in step.** The water cools further on its way
  through, and at a generous flow hardly at all: by the textbook law of a heat exchanger, a
  radiator gives off `(1 - e^-ν) / ν` of what unlimited water would give, ν growing as the
  flow falls. So a valve does little between N and 5 and a lot between 3 and 1 - which is
  why balancing by hand takes so many runs. The flow at each presetting is Danfoss's kv from
  the [RA-N data sheet](https://assets.danfoss.com/documents/latest/74948/AI147386403838de-010402.pdf).
* **The first suggestion for a valve is a guess.** How far a radiator's water cools at N
  depends on the radiator and the pump, and is not known until the valve has been moved. It
  is taken to be a quarter of the supply's excess over the room - a half for a floor loop
  at 1 l/min: more than in most houses, so a valve is taken to act more strongly than it
  likely does, and a first step falls short rather than overshooting.
* **Every later one is measured.** Once a room has run at two settings, in runs settled
  enough, how far it moved says how strongly its valve acts, and the next suggestion is read from that. Its
  balance - how much it loses to the outside for what its heating gives off - is taken
  against the reference room's in every run, which takes up whatever moved every room
  alike: the weather, the sun, the curve. A room that moved as no valve moves a room - too
  little, too far or the wrong way - is named, and gets a guess again: was its setting
  really changed, and written down as it is?
* **A mild run suggests nothing.** Above 5 °C outside the spread shifts with the weather,
  and the valves have to suit the cold; a mild run's rooms do not count towards how a valve
  acts either.

In the demo house, the first run's guesses land the kitchen's floor and leave the bedroom
and the living room still warm - their old radiators' water barely cools - and the second
run's measured steps balance them.

![The second run's spread verdict: the bedroom and the living room still warm, and their next presettings read from how they moved since the first run](docs/settings-light.png)

## The runs file

The balancing's record, one `[[run]]` after the other, in TOML:

```toml
valve = "RA-N 15"

[targets]
default = 20
"Living room" = 21
Bedroom = 18.5
Bathroom = 22

[[run]]
first_day = 2025-01-06
last_day = 2025-01-12
heizkurve = { neigung = 1.4, niveau = 0 }
settings = { "Living room" = "N", Kitchen = 2.0, Office = "N", Bedroom = "N", Bathroom = 2.0 }
comment = """
Everything as found: every thermostat head off and every valve at N, fully open; every floor
loop's actuator off, its flow meter as the installer set it."""

[[run]]
first_day = 2025-01-15
heizkurve = { neigung = 1.4, niveau = -4 }
targets = { Bedroom = 18 }
settings = { "Living room" = 5.5, Kitchen = 1.5, Bedroom = 4.5 }
comment = "Niveau 0 to -4, and the valves, as run 1 suggested."
```

* **`first_day`** and **`last_day`**: the days the conditions held, both included. The last
  run may leave out its `last_day` while it is still going; it is then read up to the last
  day on record. Runs go in order and do not overlap.
* **`heizkurve`**: the curve set on the boiler for the whole run - `neigung` (0.2 to
  3.5) and `niveau` (-13 to +40 K), and `raumsoll` where it is not the 20 °C a Vitotronic
  comes set to.
* **`[targets]`**: the temperature every room should settle at, for every run. A room is
  named alone, or within its floor where two floors have one of the same name -
  `"First floor" = { Bathroom = 22 }` - and `default` stands for every room not named. A
  run's own `targets` override them for that run alone. Every room in the rooms file needs
  one, from 10 to 30 °C.
* **`settings`**: where every radiator valve and floor loop was set - [see
  above](#valve-settings). A run names the ones it changed; every other keeps its setting
  from the run before. A room is named alone or as `"First floor / Bathroom"`.
* **`comment`**: what was changed before the run and anything else worth knowing later.
  The report shows it as written, line breaks included.
* **`undersupplied`**: the rooms the curve is not raised for - [see
  above](#undersupplied-rooms). At the top of the file it holds for every run, and below
  `[[run]]` for that run alone.
* **`valve`**: at the top of the file, the radiators' valve body - `"RA-N 15"` if left
  out.

[`runs.example.toml`](runs.example.toml) is a complete one, matching the demo
database. Mistakes are named rather than guessed around: an unknown key, a room the rooms
file does not have, a room without a target, a curve no Vitotronic can be set to, runs out
of order or overlapping, a run without a `last_day` that is not the last, a presetting
between half steps, a flow for a radiator or a presetting for a floor, and `undersupplied`
or `valve` written below `[targets]` - where TOML counts it as a target - all stop the tool
with the run or the room named in the message.

Without `settings`, the tool never knows how far a valve is open: it says which to throttle
but not to what, and assumes the reference room's valve stays fully open.

## How a run is read

* **Every day has to be on record.** The outside thermometer and every room's have to have
  covered `--min-day-coverage` of every day of a run (90% by default), and a run that has
  ended has to end before the database does. Otherwise the run has [data
  missing](#data-missing) and is not read.
* **A run is read over its last days, and says how settled it is.** The house takes a day or
  two to find its level after the valves open, and old solid walls - or a heated floor's
  screed - hold days of heat, so a room can creep on a little each day long after. A run is
  read over its last days on which every room's daily mean stayed within
  `--settled-within` (0.4 K), three of them at least (`--settled-days`), or else over its
  last three days.
* **A room still moving is read by how it was slowing.** A room settles by closing about
  the same share of the way left every day, so the curve of that kind closest to its daily
  means since the run's first day says where it started and where it was heading. Its mean
  over the days read - the figure it is read at - then says how far it still had to go,
  and what share of the way it had come. A room whose means stayed within the 0.4 K, or
  that moved less than that all told, has settled. The run is as settled as its slowest
  room - "85% settled: Bedroom got within about 0.2 K of where it settles" - and the report
  says how far apart that room's means still lay over the days read.
* **A run settled outright still says how far its rooms had come.** Their means stayed
  within the 0.4 K, so the run counts whatever their curves say, but the curve each room
  follows still gives the share of the way it had come - "Settled · 86%" - and the report
  names the room furthest from where it settles. The demo's settled runs came 85 to 91% of
  the way: a feel for what `--min-settled` asks of a run still settling.
* **The verdicts come either way; a run counts once it is settled enough.** Every run read
  says what to throttle, where to set every valve and loop and what the curve should do,
  from where the rooms were - a run still settling as what it says so far. It counts
  towards the Heizkurve and towards how the valves act once its slowest room has come
  `--min-settled` (80%) of the way: short of that, the last of the way could still change
  the figures by more than a valve or the curve should move for.
* **The reference room is the coldest radiator room against its target**, of those not
  listed as undersupplied. The spread is how far apart the rooms settled. A room more than
  `--tolerance` (0.5 K) above the reference is throttled, the furthest first, a floor more
  than that below it opened further, and the run is balanced when none is; a listed room
  below it is named as short. A reference room 1.5 K or more below the next coldest
  radiator room is worth a look before the curve is raised for it alone: a radiator not
  bled, not hot all over, or too small for its room.
* **The reference room's cost is always shown**: how much less supply the next coldest
  room it could be would need, from the same estimate as below. From 2 K on, the report
  asks whether its radiator is too small for the supply you want.
* **The curve fits when the reference room is within the tolerance of its target.**
  Otherwise the report gives the Niveau change, in whole kelvin as the boiler takes it,
  that would have put the reference room on its target - and the Raumsoll change that moves
  the supply as far.
* **What it would have needed comes from its heating.** A radiator gives off heat with the
  water's excess over the room to the power 1.3, a floor to about 1.1, and the room loses it
  in step with how much warmer it is than the outside. From the supply the curve gave and
  where the reference room settled, that says what supply would have put it on its target -
  with no assumption about whether the curve set was the right one. It is an estimate,
  closest for runs that were close already, which is why a run follows every change.
* **Weather.** A run's outside daily means more than 3 K apart are noted: a house follows
  the weather a day or more behind. A run milder than 5 °C is noted too, where it calls for
  throttling: the spread between rooms shifts with the weather, a room kept cooler running
  warmer in the mild, and the valves have to suit the cold. A mild run is worth most for
  the curve's slope.

A run not settled all the way draws its slowest room beside what it says about it: the
room's daily means against its target since the run's first day, their mean over the days
read across those days, the curve they follow carried on past the last day, and the
corridor its mean has to reach for the run to count - 80% of the way to where the room
settles, on either side of it. Where the run is still going, the curve runs on to the day
it would count, and the text says when that is. Hovering a day gives its mean.

![A run 53% settled: the bedroom's daily means falling towards where it settles, their mean over the three days read still above the corridor that counts, and the day the run would count by how it was slowing](docs/settling-light.png)

## Data missing

A run is only worth reading if every thermometer covered every day of it: with a day
missing, a room's mean is no longer its own, and the run says nothing about the valves or
the curve. So a run is not read at all - no verdicts, and no point on the curve - when:

* a thermometer, the outside's or a room's, covered less than `--min-day-coverage` (90%)
  of one of its days;
* a room has no reading on any day of it;
* it has ended, and the database ends before its last day.

The report marks such a run "Data missing" and lists what is: the days and the
thermometers that fell short, days in a row together, the rooms never recorded, and where
the database ends. Its day-by-day table shows the missing days. On the console the run's
line says the same, an `error:` line follows the others, and the tool exits with status 1 -
after writing the report, so it can be read.

```
run 3 (24 to 30 January 2025): data missing, not read - 27 Jan: Kitchen covered less than 90% of the day
error: run 3 has data missing and is not read; the report says what is missing
```

Missing days at the start or the end of a run are dropped by moving its `first_day` or
`last_day` past them - three days are still enough to read it - and a database that ends
too soon is replaced by a fresh copy. A day missing in the middle means repeating the run. A
run still going is read up to the last day on record, which is not data missing; nor is a
run read only up to `--to`.

![A run with a day missing: not read, the kitchen's thermometer named, and the missing day in the day-by-day table](docs/missing-light.png)

## The Heizkurve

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

Every run settled enough is a point: at its outside temperature, the supply that would have
put the reference room on its target - the reference room of the first such run, whose valve
stays open throughout. Runs that lie at least 5 K apart outside give a curve through those points
by least squares - a Neigung to a tenth and a Niveau to a kelvin, as the boiler takes them.
Fewer give the level only: the Neigung set now, with the Niveau that meets the latest run's
need. Where another room settled more than the tolerance below the reference in a run, the
report says so.

![The Heizkurve the runs ask for, against the ones they ran on, with what each run gave and needed](docs/curve-light.png)

Raising the Niveau and lowering it are not the only answer: a reference room needing more
in the mild than the cold provides is a curve too steep, and lowering the Niveau to make
up for it leaves the rooms cold in mild weather. That is what the demo house shows: run 3
fits at -0.5 °C on Neigung 1.4 and Niveau -4, run 4 at 7.6 °C on the same curve is 1 K
short, and the runs together ask for Neigung 1.1 and Niveau +2.

## Before every run

The report ends with what every run has to make sure of - and the run's comment is where
to note anything that did not hold:

1. **Every valve open.** Thermostat heads off, or turned to their highest setting; smart
   thermostats set to their maximum, so they never close. The valves' presettings stay
   where the runs file records them - fully open, at N, on the first run. With floors,
   **every floor loop open** too: the actuators on the manifold off or powered open, and
   every loop's flow meter where the runs file records it.
2. **Interior doors shut**, so a warm room cannot heat the one next to it.
3. **No night setback.** The boiler on permanent normal heating, no reduced phases, no
   holiday programme, and no room thermostat steering it.
4. **The Heizkurve as written down**, from the first day to the last.
5. **Windows shut, nothing else heating**: no stove, fan heater or open oven.
6. **Steady weather**, best cold and overcast: sun through a south window warms that room
   and not the rest.
7. **Thermometers in the room, not on the radiator.** A radiator thermostat reads the air
   beside the radiator, warmest just when its valve is open. A room whose thermometer has
   an offset setting, as a radiator thermostat does, is named under the list.
8. **Five days at least, better a week**: a day or two for the house to find its level, and
   three to read it over. The run counts once its rooms have come 80% of the way.
9. **Every change between runs written down**: where every valve and loop was set, and
   anything else in the comment.

![A run still going, in the dark theme: 53% settled so far, the bedroom about 0.6 K from where it settles, and what the run says so far](docs/settling-dark.png)

## Options

| Option | Default | What it does |
|---|---|---|
| `--outside-entity <ENTITY_ID>` | required | The outside thermometer, e.g. `sensor.outdoor_temperature` |
| `--rooms <FILE>` | required | The [rooms file](../heating-energy/README.md#the-rooms-file): floors, rooms, their thermometers, and which are heated from the floor |
| `--runs <FILE>` | required | The [runs file](#the-runs-file): every run's days, curve, targets, valve settings and comment |
| `--tolerance <KELVIN>` | `0.5` | How far apart rooms may settle against their targets and count as balanced, and how far the reference room may sit from its target before the curve should move |
| `--settled-within <KELVIN>` | `0.4` | How far a room's daily means may stray over the days a run is read over for the room to count as settled |
| `--settled-days <N>` | `3` | How many whole days a run is read over at least: 2 for a light house in a hurry, 4 for a very heavy one |
| `--min-settled <F>` | `0.8` | How far every room must have come towards where it settles for a run to count towards the Heizkurve and how the valves act: 0.8 for 80% of the way |
| `--min-day-coverage <F>` | `0.9` | How much of a day a thermometer must cover; less is data missing, and the run is not read |
| `--threads <N>` | one per core | Cap the rayon worker threads |
| `-o, --out <FILE>` | `hydronic-balancing.html` | Where to write the report |
| `-v, --verbose` | off | Print row counts, thread count and timings, and room by room the [thermostat offsets](../heating-energy/README.md#thermostats-with-an-offset) taken out and the days only some of its thermometers covered |

Plus the [options every tool shares](../../README.md#shared-options): `--db`,
`--list-entities`, `--source`, `--stat`, `--tz`, `--from` / `--to`, `--max-gap`, `--scale`
and `--outage-threshold-hours`. Only the runs' days are read; `--from` and `--to` narrow them
further, and leave out a run that lies wholly outside them.

Cheap thermometers are accurate to a few tenths of a degree, so a `--tolerance` much
below 0.3 asks more of them than they can tell. What counts is that they are consistent:
a thermometer reading half a degree high reads it high in every run, so put the same
thermometer in the same room for every run.

## Limits

* **One Heizkurve.** Every room is read against the one curve the runs file records.
* **The supply the curve asks for, not the one delivered.** The tool works the supply out
  from the curve recorded for the run, not from the boiler, so a boiler that cannot reach
  it shows up as a curve that seems to give too little.
* **A floor is judged against the radiators.** Its loop sets it, not the curve; the report
  says how far to turn its flow meter where the runs file records it, and which way where
  it does not. A floor set by a return temperature limiter has no setting the tool reads.
* **Danfoss RA-N valves.** The presettings are read by Danfoss's kv table, taken with a
  thermostat head 2 K from closing; with the head off a valve passes a little more, most at
  its highest settings. Each room's own runs correct for that, as they do for a valve of
  another make given as the RA-N presetting that lets about as much through. A suggested
  floor flow goes up to 5 l/min, whether the loop gets there or not.
* **A room with two kinds of heating counts as one.** Name the one that does most of the
  heating.
