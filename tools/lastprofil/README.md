# lastprofil

A solar calculator needs to know not only how much electricity a house uses but *when*:
what is used around noon can come straight from the roof, what is used at night cannot.
German calculators assume the standard load profile **H0** (*Standardlastprofil H0*), the
average household, and some take a profile of your own instead:

> Stündlicher Verbrauch in Wh, Spalten Datetime und Power

`lastprofil` writes exactly that file from the power sensors a Home Assistant recorder
database already holds, fills the hours nobody measured, and draws an HTML report of where
the house differs from H0, month by month.

![What the house uses in every month beside H0, and the difference](docs/example-light.png)

*(From the synthetic [demo database](../../README.md#quick-start): the house is made up,
H0 is the real one.)*

It is one of the [Home Assistant energy analyzer](../../README.md) tools: see there for
[getting the database](../../README.md#getting-the-database), [finding the right
entity](../../README.md#finding-the-right-entity) and the [options every tool
shares](../../README.md#shared-options).

## Running it

```sh
lastprofil --db ha.db --tz Europe/Berlin --consumption-entity sensor.house_power
```

```
wrote lastprofil.csv: 8784 hours of 2020, 8422 kWh in all
consumption is sensor.house_power
8783 of its hours were measured (100%), 1 filled with the average of the measured ones at the same hour of the day
against H0 at the same 8422 kWh: most above it in July by 127 kWh (+22%), most below it in January by 138 kWh (-16%)
covers 2023-01-01 to 2024-12-31 (731 days): 731 days measured (730 of them full days), 0 outages over 24 h
wrote lastprofil.html: the comparison with H0, 106 kB, 14.44ms

xdg-open /home/you/lastprofil.html
```

Upload `lastprofil.csv` to the calculator. If it also asks for the yearly consumption, the
first line has it.

## Which sensors

The profile is what the *house* uses, not what it buys. There are three ways to say where
that is measured:

| The house has | Give |
|---|---|
| a sensor for its whole consumption | `--consumption-entity` |
| a grid meter and no solar power | `--import-entity` |
| a grid meter and a solar array | `--import-entity`, `--export-entity` and `--solar-entity` |

The third works the consumption out of the balance: import + solar - export. Two things
are worth knowing about it:

* **With a home battery, use `--consumption-entity`.** The balance knows nothing of the
  battery: it would count charging it as consumption and miss what the house draws from
  it. Most battery inverters report the house's consumption as a sensor of its own.
* **An inverter that goes to sleep** reports nothing at night. Before its first reading of
  a day and after its last one it counts as making nothing. A hole between two readings,
  or a whole day without any, was not measured.

The balance of an hour can come out slightly below zero where the meters disagree. It
counts as zero, and the tool says how often that happened.

All of them are power sensors, in W or kW. An hour counts as measured if every sensor it
needs covered at least 90% of it.

## The file

Semicolons, quoted column names, quoted hours, whole watt hours, Windows line endings:
apart from the values, byte for byte the calculator's template
`verbrauch_2020_lastprofil_beispiel.csv`.

```
"Datetime";"Power"
"20200101:00";330
"20200101:01";619
```

The template is for **2020**, a leap year of 8,784 hours, and that is the default. If your
calculator's template is for another year, say so with `--year`.

The template names no timezone, and gives both days the clocks change 24 hours. The file
therefore follows the clock on the wall in `--tz`, which is also the clock H0 is defined
in. The hour repeated in autumn is the mean of both, and the one skipped in spring is
taken from another year or averaged, like any hour that was not measured.

### Which day becomes which

Hardly any recorder reaches back to 2020, so every day of it is taken from a measured day:
the one of the **same weekday** nearest to the date, never more than three days off. A
Sunday stays a Sunday, and January stays January. Of several measured years the latest is
used, and an hour it did not record comes from the year before.

### Missing hours

An hour that no year measured gets the **average of the measured hours at the same time of
day**: a missing 18:00 is the mean of every 18:00 in the profile. The console and the
report both say how many hours that was.

This is an average over all the months that were measured, so it knows the time of day but
not the season. For the odd hole that hardly matters. For a whole missing winter it does:
a house with a heat pump, measured from April to September only, gets a January that looks
like its summer. The report draws the months that are mostly averages pale and says so,
and a full year of history cures it. Even that leaves a day or two around New Year to be
averaged, where the matching weekday falls just outside the year.

If some hour of the day was never measured at all, there is nothing to average, and the
tool stops and names the hour rather than make one up.

## The comparison with H0

H0 is only a shape, published for 1,000 kWh a year. The report scales it to the house's
own yearly total, so the differences are purely about *when* the energy is used, and add
up to nothing over the year. A house that uses 20% more than H0 in July uses less than H0
in some other month.

* **Month by month** has both in kWh, the difference below them, and a table with the
  share of every month's hours that were measured.
* **The average day of every month** shows the hours behind it: a peak around noon that H0
  does not have is one a solar array can serve directly, and an evening peak above H0 is
  one that calls for a battery.

![The average day of every month, the house beside H0](docs/days-light.png)

The figures are the BDEW's *Repräsentative Lastprofile VDEW* of 1999: a working day, a
Saturday and a Sunday in winter (1 November to 20 March), in summer (15 May to 14
September) and in the transition between them, by the quarter hour, times the published
factor that smooths them over the year. Public holidays count as the weekday they fall on,
where H0 itself makes Sundays of them: the measured days are lined up by weekday, so the
day laid over a holiday generally was not one.

## Options

| Option | Default | What it does |
|---|---|---|
| `--consumption-entity <ENTITY_ID>` | - | A power sensor for everything the house uses; instead of the other three |
| `--import-entity <ENTITY_ID>` | - | A power sensor for the import from the grid |
| `--export-entity <ENTITY_ID>` | none | A power sensor for the export into the grid; needs `--solar-entity` |
| `--solar-entity <ENTITY_ID>` | none | A power sensor for what the array makes; needs `--export-entity` |
| `--year <YYYY>` | `2020` | The calendar year the calculator expects |
| `--csv <FILE>` | `lastprofil.csv` | Where to write the profile |
| `-o, --out <FILE>` | `lastprofil.html` | Where to write the report |
| `--threads <N>` | one per core | Cap the rayon worker threads |
| `-v, --verbose` | off | Print timings and row counts |

One of `--consumption-entity` and `--import-entity` is required. The options for reading
the database are [the same for every tool](../../README.md#shared-options).
