//! The country this computer is in, whose charts are shown until another is chosen.
//!
//! The time zone says it without asking anybody, and also where the address on the net is of the
//! country next door. The language does not: many people have their computer in English.

use std::path::Path;
use std::sync::Arc;

/// The country, by its two letters, if there are charts for it. `None` where the system does not
/// say which time zone it has, or keeps no list of them.
pub(crate) fn country() -> Option<Arc<str>> {
    let zone = std::fs::read_link("/etc/localtime").ok()?;
    let table = std::fs::read_to_string("/usr/share/zoneinfo/zone.tab").ok()?;
    of(&zone, &table)
}

/// The country of a time zone, which is named by the end of its path, by the table of them all.
fn of(zone: &Path, table: &str) -> Option<Arc<str>> {
    let (_, zone) = zone.to_str()?.rsplit_once("zoneinfo/")?;
    let lines = table.lines().filter(|line| !line.starts_with('#'));
    let code = lines.map(|line| line.split('\t')).find_map(|mut line| {
        let code = line.next()?;
        (line.nth(1)? == zone).then_some(code)
    })?;
    sung_model::country(code).map(|_| code.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A country without charts is none, and so is a zone that is of no country.
    #[test]
    fn a_time_zone_is_in_a_country() {
        let table = "# code\tplace\tzone\n\
            FR\t+4852+00220\tEurope/Paris\n\
            AR\t-3436-05827\tAmerica/Argentina/Buenos_Aires\tBuenos Aires\n\
            AQ\t-7750+16636\tAntarctica/McMurdo\tNew Zealand time\n";
        for (zone, want) in [
            ("/var/db/timezone/zoneinfo/Europe/Paris", Some("FR")),
            (
                "../usr/share/zoneinfo/America/Argentina/Buenos_Aires",
                Some("AR"),
            ),
            ("/usr/share/zoneinfo/Antarctica/McMurdo", None),
            ("/usr/share/zoneinfo/UTC", None),
            ("/somewhere/Europe/Paris", None),
        ] {
            assert_eq!(of(Path::new(zone), table).as_deref(), want, "{zone}");
        }
    }
}
