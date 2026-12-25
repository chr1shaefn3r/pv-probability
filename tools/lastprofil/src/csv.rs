//! The calculator's own file format, down to the byte.
//!
//! Its template, `verbrauch_2020_lastprofil_beispiel.csv`, is a semicolon-separated table
//! of "Stündlicher Verbrauch in Wh, Spalten Datetime und Power": quoted column names,
//! quoted hours written `YYYYMMDD:HH`, bare values, CRLF between the lines and none after
//! the last.

use std::fmt::Write as _;

use crate::year::Profile;

/// The profile as the calculator's CSV. An hour that was neither measured nor filled in is
/// left empty, as every hour of the template is.
///
/// Values are whole watt hours: nothing a decimal could add survives the calculator's
/// arithmetic, and a decimal point is a comma in half of Germany's spreadsheets.
pub fn write(profile: &Profile) -> String {
    let mut csv = String::with_capacity(24 * (profile.slots.len() + 1));
    csv.push_str("\"Datetime\";\"Power\"");
    for slot in &profile.slots {
        let _ = write!(
            csv,
            "\r\n\"{}:{:02}\";",
            slot.date.format("%Y%m%d"),
            slot.hour
        );
        if let Some(watt_hours) = slot.watt_hours {
            let _ = write!(csv, "{watt_hours:.0}");
        }
    }
    csv
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hours::Consumption;

    #[test]
    fn a_profile_without_values_is_the_template() {
        let csv = write(&Profile::new(2020, &Consumption::default()));
        assert!(csv.is_ascii());
        assert!(
            csv.starts_with("\"Datetime\";\"Power\"\r\n\"20200101:00\";\r\n\"20200101:01\";\r\n")
        );
        assert!(
            csv.ends_with("\r\n\"20201231:22\";\r\n\"20201231:23\";"),
            "no line end after the last line"
        );
        let lines: Vec<&str> = csv.split("\r\n").collect();
        assert_eq!(lines.len(), 1 + 8_784);
        assert!(!csv.replace("\r\n", "").contains(['\r', '\n']));
        assert_eq!(csv.len(), 140_562, "the template's size in bytes");
        assert!(csv.contains("\"20200329:02\";"), "the hour the clocks skip");
    }

    #[test]
    fn values_are_bare_whole_watt_hours() {
        let mut profile = Profile::new(2020, &Consumption::default());
        profile.slots[0].watt_hours = Some(412.4);
        profile.slots[1].watt_hours = Some(0.0);
        profile.slots[2].watt_hours = Some(12_345.6);
        let csv = write(&profile);
        assert!(csv.starts_with(
            "\"Datetime\";\"Power\"\r\n\"20200101:00\";412\r\n\"20200101:01\";0\r\n\
             \"20200101:02\";12346\r\n\"20200101:03\";\r\n"
        ));
    }
}
