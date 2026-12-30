# rooms-from-ha

[`heating-energy`](../heating-energy/README.md) and
[`hydronic-balancing`](../hydronic-balancing/README.md) read the house from a
[rooms file](../heating-energy/README.md#the-rooms-file): every floor, the rooms on it, each
room's thermometers, its floor area and how it is heated. Home Assistant knows most of that
already - its floors, the areas on them, and the devices and sensors in every area - so the
file need not be typed out by hand. `rooms-from-ha` writes it from Home Assistant's own
registries:

| In the rooms file | From Home Assistant |
|---|---|
| a `[[floor]]` | a floor |
| a room on it | an area on that floor |
| its `sensor` or `sensors` | the thermometer chosen for the area's temperature, otherwise every thermometer in the area |
| its `area` | a [Number helper in the area](#floor-areas-in-home-assistant), in m² |
| `heating = "underfloor"` | the label *Underfloor heating* on the area |
| `[house]` | `--heated-area` and `--total-area` |

Change the rooms in Home Assistant, and run it again: the file follows.

It is one of the [Home Assistant energy analyzer](../../README.md) tools, and like them it
only reads copies - nothing is sent anywhere, and Home Assistant is never contacted.

## Running it

Home Assistant keeps its registries as JSON files in `/config/.storage`. Copy the ones the
tool reads into a folder of their own, beside the [copy of the
database](../../README.md#getting-the-database) - with `scp`, or [without
it](#without-scp):

```sh
mkdir ha-storage
scp 'homeassistant.local:/config/.storage/core.*_registry' ha-storage/
scp homeassistant.local:/config/.storage/core.restore_state ha-storage/

rooms-from-ha --storage ha-storage --db ha.db
```

It writes `rooms.toml` and sums it up:

```
Ground floor
  Living room  sensor.living_room_temperature  32 m²
  Kitchen      sensor.kitchen_temperature      14 m²  underfloor
  Office       sensor.office_temperature       12 m²
First floor
  Bedroom      sensor.bedroom_temperature      18 m²
  Bathroom     sensor.bathroom_temperature      8 m²  underfloor
left out:
  Garage: no thermometer
  Bedroom / sensor.bedroom_air_quality_temperature: no hourly statistics in the database - it needs a state class of measurement, and the recorder must not exclude it
  Garden: on no floor
wrote rooms.toml: 2 floors, 5 rooms, 5 thermometers; every room with its floor area
```

Copy only these files, not the whole of `.storage`: beside the registries it holds
`core.config_entries`, with the passwords and tokens of every integration, and the logins
of Home Assistant's own users. The tool opens nothing but `core.area_registry`,
`core.floor_registry`, `core.device_registry`, `core.entity_registry`,
`core.label_registry` and `core.restore_state`; the glob above also brings
`core.category_registry`, which holds nothing secret. A Home Assistant with no floors or no
labels yet has no file for them, which is fine. `--storage` may also be a copy of the
whole configuration folder, `.storage` inside it.

No Home Assistant to hand? [`demo-storage`](demo-storage) holds the registries of the demo
house - a garage with only a light in it, a weather station in the garden, a smart plug
reporting its own chip's temperature and an air quality monitor the recorder keeps no
statistics of included - and writes exactly the rooms of
[`rooms.example.toml`](../heating-energy/rooms.example.toml):

```sh
cargo run --release -p ha-testdb --example demo_database -- demo.db 730 dense
cargo run --release -p rooms-from-ha -- --storage tools/rooms-from-ha/demo-storage \
  --db demo.db --total-area 120
cargo run --release -p heating-energy -- --db demo.db \
  --outside-entity sensor.outdoor_temperature --rooms rooms.toml
```

### Without scp

The File editor app sees the same folder as `/homeassistant`, but hides `.storage` in it:
its `ignore_pattern` option lists it by default, beside `__pycache__`, `.cloud` and `deps`.
To download the registries with it:

1. Settings → Apps → File editor → Configuration: take `.storage` out of `ignore_pattern`,
   save, and restart the app.
2. In the File editor, open `/homeassistant/.storage` and download each of the six files
   from its menu in the file browser.
3. Put `.storage` back into `ignore_pattern`.

Only download them: Home Assistant rewrites these files as it runs, and one edited and
saved beside it can break its registries. And leave `core.config_entries` closed while the
folder shows.

With the Terminal app, copy them into a folder the File editor shows anyway instead,
download them from there, and delete the folder afterwards - no setting to change:

```sh
mkdir -p /homeassistant/rooms-export
cp /homeassistant/.storage/core.*_registry /homeassistant/.storage/core.restore_state \
  /homeassistant/rooms-export/
```

(`/config` rather than `/homeassistant` where the terminal has no `/homeassistant`.)

The Samba share app shows `.storage` in its `config` share, as a hidden folder: show hidden
files to see it - Cmd+Shift+. in the macOS Finder.

However they are copied, the files need their names exactly as Home Assistant gives them,
with no extension: a browser that saves `core.area_registry.txt` needs it renamed, as the
tool looks for each file by its name.

## Floors and rooms

Every floor becomes a floor, and every area on it a room, in the order Home Assistant lists
them under Settings → Areas, labels & zones, which is the order the reports show them in.
Room names are the areas' names.

An area **on no floor** is left out: floors are for the storeys of a house, and what is on
none is usually outside - the garden, the drive. A hallway left out this way only needs a
floor in Home Assistant. If Home Assistant has no floors at all, every area goes on one,
called Home.

An area **without a thermometer** is left out too - the garage with only a light in it.
One that has a thermometer but is not heated, or not a room of the house, is left out with
`--skip-area`, by its name or id:

```sh
rooms-from-ha --storage ha-storage --db ha.db --skip-area Garage --skip-area "Wine cellar"
```

Everything left out is said, both by the run and at the top of the file.

## Thermometers

A room is read from the thermometer **chosen for the area's temperature**, if one is chosen
in the area's settings in Home Assistant. Otherwise it is every thermometer in the area, and
the heating tools read the room as their mean. A thermometer is:

* a `sensor` of device class temperature - the class Home Assistant was told to use, over
  the integration's own;
* in the area, or on a device in it - a thermostat's reading counts in the room the
  thermostat is in, as Home Assistant counts it; a child device without an area of its own
  is where its parent device is;
* enabled, and about the room rather than its device: a smart plug or a router reporting
  the temperature of its own chip marks it *diagnostic*, and it is passed over.

A thermometer chosen for one area's temperature belongs to that area alone, even if its
device is in another; chosen by two areas, it stops the run. `-v` lists every
thermometer passed over, and why.

Where an area holds a thermometer that is not the room's - a heat pump's flow temperature
in the utility room, a fridge's in the kitchen - choose the room's thermometer for the
area's temperature in Home Assistant, which settles it there for every dashboard too, or
leave that one out with
`--skip-sensor sensor.heat_pump_flow_temperature`.

**Given the database**, a thermometer it holds no hourly temperature means of is left out,
and said: the heating tools read months and years, which only the hourly statistics keep,
and Home Assistant compiles those only for a sensor with a state class of measurement that
the recorder does not exclude. Without `--db` it stays in, and the heating tools would stop
at it. A room none of whose thermometers is recorded is left out.

A thermostat with an offset needs nothing here: the heating tools [find its offset by its
id](../heating-energy/README.md#thermostats-with-an-offset) and take it back out.

## Floor areas in Home Assistant

Home Assistant has no field for a room's floor area, so a Number helper in the area holds
it:

1. Settings → Devices & services → Helpers → Create helper → **Number**.
2. Name it, say *Living room floor area*; minimum 0, maximum 500, step 0.5, display mode
   *Input field*, unit of measurement **m²**.
3. In the helper's settings, put it in the **area** whose floor it measures.
4. Set its value, the room's floor area.

The helper's value is the room's `area`. It is read from `core.restore_state`, where Home
Assistant saves its states every fifteen minutes and when it stops, to restore them after a
restart - a helper made a moment ago may not be there yet. A helper in ft² is converted;
one in any other unit, an area with two, or a value that is not a number above zero stops
the run with the helper's name, rather than leave the room without its area unnoticed.

Only a Number helper counts: a robot vacuum's *cleaned area* sensor, also in m² and also in
the living room, is not the living room's floor.

The heat loss coefficient and the annual benchmark need every room's floor area, and the
run says how many rooms have one. The house's own areas are not a room's, so they come from
the command line:

```sh
rooms-from-ha --storage ha-storage --db ha.db --total-area 190
rooms-from-ha --storage ha-storage --db ha.db --heated-area 140 --total-area 190
```

`--heated-area` is for a house with heated rooms that have no thermometer, so are not in
the file; without it the heated floor is the rooms' areas added up. `--total-area` is all
the floor, heated or not. See [the annual benchmark](../heating-energy/README.md#annual-benchmark).

## Underfloor heating

[`hydronic-balancing`](../hydronic-balancing/README.md#radiators-and-floors) needs to know
which rooms are heated from the floor, as they are set at their loops on the manifold rather
than at a valve. Give those areas a label in Home Assistant - Settings → Areas, labels &
zones → Labels → *Underfloor heating* - and the rooms are written with
`heating = "underfloor"`. A label of another name is named with `--underfloor-label`, by its
name or its id:

```sh
rooms-from-ha --storage ha-storage --db ha.db --underfloor-label Fußbodenheizung
```

## The file

The file starts with the command that wrote it and what was left out, so it can be read on
its own later:

```toml
# Written by rooms-from-ha from Home Assistant's floors, areas and thermometers:
#
#   rooms-from-ha --storage ha-storage --db ha.db --total-area 120
#
# Change the rooms in Home Assistant and run it again, rather than editing this file:
# the next run writes over it.
#
# Left out:
#   Garage: no thermometer
#   Bedroom / sensor.bedroom_air_quality_temperature: no hourly statistics in the database - it needs a state class of measurement, and the recorder must not exclude it
#   Garden: on no floor

[house]
total_area = 120

[[floor]]
name = "Ground floor"
rooms = [
  { name = "Living room", sensor = "sensor.living_room_temperature", area = 32 },
  { name = "Kitchen", sensor = "sensor.kitchen_temperature", area = 14, heating = "underfloor" },
  { name = "Office", sensor = "sensor.office_temperature", area = 12 },
]
```

It holds no date: written again from unchanged registries, it comes out the same, and the
run says it is `unchanged` - so it can go into version control, or a script that refreshes
the database copy and the reports together, without churning.

A file at `-o` that this tool did not write - one typed by hand - is left alone, and the run
stops rather than lose it; `--force` replaces it. `-o -` writes the file to standard output
and the summary to standard error.

Before it is written, the file is read back as the heating tools will read it, so a house
they would refuse - a `--total-area` smaller than the rooms' areas, say - stops the run here
instead.

## Options

| Option | Default | What it does |
|---|---|---|
| `--storage <DIR>` | required | A copy of Home Assistant's registries, as [above](#running-it); or of the configuration folder holding `.storage` |
| `--db <FILE>` | none | A copy of the recorder database: leave out thermometers it has no hourly statistics of |
| `--skip-area <AREA>` | none | Leave an area out, by name or id; repeat for several |
| `--skip-sensor <ENTITY_ID>` | none | Leave a thermometer out; repeat for several |
| `--underfloor-label <LABEL>` | `Underfloor heating` | The label marking an area heated from the floor, by name or id |
| `--heated-area <M2>` | the rooms' areas | `[house] heated_area`: the floor the heating heats |
| `--total-area <M2>` | none | `[house] total_area`: all the floor, heated or not |
| `-o, --out <FILE>` | `rooms.toml` | Where to write the file; `-` for standard output |
| `--force` | off | Replace a file at `-o` this tool did not write |
| `-v, --verbose` | off | Also list the thermometers passed over in each room, and why |

A name on the command line that matches nothing - an area, a sensor, a label - stops the
run with the ones that exist, rather than be ignored.

## How it is read

The registries are JSON, written by Home Assistant whenever a floor, area, device, entity or
label changes. The tool reads the few fields it needs from each and passes over everything
else, so the files of a newer Home Assistant still read; a file that is not the registry its
name says - `core.device_registry` copied as `core.area_registry` - is named as such. An
entity is in its own area, or else its device's, or else its parent device's: the order
Home Assistant itself decides it in.
