//! A house's own load profile - its Lastprofil - as the CSV a German solar calculator
//! takes in place of the standard profile H0, from the power sensors a Home Assistant
//! recorder database already holds.
//!
//! 1. [`ha_recorder::source`] loads the power sensors as weighted samples.
//! 2. [`hours`] averages each over every local hour, and balances the meters into what
//!    the house used in it.
//! 3. [`year`] lays those hours over the calendar year the calculator asks for, and fills
//!    what was never measured with averages.
//! 4. [`csv`] writes that year in the calculator's own format.
//! 5. [`h0`] is the standard profile it takes the place of, [`compare`] sets the two side
//!    by side month by month, and [`report`] shows the difference as an HTML page.

pub mod cli;
pub mod compare;
pub mod csv;
pub mod h0;
pub mod hours;
pub mod report;
pub mod year;
