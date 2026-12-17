//! The airport lookup of the original connector.
//!
//! The original downloads the airport list of OurAirports, caches it below
//! `%APPDATA%\efbX\cache` and publishes it in `/efbx/airports`. The port
//! reads the same cache, rebuilds the same lookup table and downloads the
//! dataset when the cache belongs to an older AIRAC cycle.

use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::SystemTime;

use serde::Serialize;
use serde_json::Value;

use super::utc::days_from_civil;

/// The dataset that the original downloads.
pub(crate) const AIRPORTS_DATA_URL: &str =
    "https://davidmegginson.github.io/ourairports-data/airports.csv";

/// The first day of the AIRAC cycle calendar of the original.
const AIRAC_CYCLE_EPOCH: (i64, u32, u32) = (2025, 1, 23);

/// One airport of the lookup table.
///
/// The original names the properties with the snake case names of the
/// OurAirports dataset.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AirportLookupItem {
    #[serde(rename = "ident")]
    pub ident: String,
    #[serde(rename = "iata_code")]
    pub iata_code: Option<String>,
    #[serde(rename = "name")]
    pub name: Option<String>,
    #[serde(rename = "municipality")]
    pub municipality: Option<String>,
    #[serde(rename = "iso_country")]
    pub iso_country: Option<String>,
    #[serde(rename = "iso_region")]
    pub iso_region: Option<String>,
    #[serde(rename = "type")]
    pub airport_type: Option<String>,
    #[serde(rename = "latitude_deg")]
    pub latitude_deg: f64,
    #[serde(rename = "longitude_deg")]
    pub longitude_deg: f64,
}

/// The airport lookup of the running connector.
#[derive(Debug, Default)]
pub struct AirportStore {
    lookup: RwLock<Option<Vec<AirportLookupItem>>>,
}

impl AirportStore {
    /// The current lookup table.
    ///
    /// The original answers `503` until the lookup table is built.
    pub(crate) fn snapshot(&self) -> Option<Vec<AirportLookupItem>> {
        self.lookup.read().ok().and_then(|lookup| lookup.clone())
    }

    /// Publishes a lookup table.
    pub(crate) fn publish(&self, items: Vec<AirportLookupItem>) {
        if let Ok(mut lookup) = self.lookup.write() {
            *lookup = Some(items);
        }
    }

    /// The memory that the airports use.
    ///
    /// The original publishes the same numbers in the section of the airports
    /// of its diagnostics of the memory.
    pub(crate) fn diagnostics(&self) -> AirportDiagnostics {
        let Some(items) = self.snapshot() else {
            return AirportDiagnostics::default();
        };
        let mut countries: Vec<&str> = items
            .iter()
            .map(|item| item.iso_country.as_deref().unwrap_or_default())
            .filter(|country| !country.is_empty())
            .collect();
        countries.sort_unstable();
        countries.dedup();
        let mut idents: Vec<&str> = items.iter().map(|item| item.ident.as_str()).collect();
        idents.sort_unstable();
        idents.dedup();
        AirportDiagnostics {
            airport_count: items.len(),
            airport_country_count: countries.len(),
            airport_ident_count: idents.len(),
        }
    }
}

/// The memory that the airports use.
///
/// The original publishes the same numbers in the section of the airports of
/// its diagnostics of the memory.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct AirportDiagnostics {
    /// The number of the airports.
    pub airport_count: usize,
    /// The number of the countries of the airports.
    pub airport_country_count: usize,
    /// The number of the identifiers of the airports.
    pub airport_ident_count: usize,
}

/// Names the airport that is closest to a position.
///
/// The original walks the whole lookup table and keeps the closest airport
/// that lies within the requested distance. An empty name means that the
/// position lies too far away from every airport of the table.
pub(crate) fn find_nearest_airport_ident(
    airports: &[AirportLookupItem],
    latitude: f64,
    longitude: f64,
    max_distance_nm: f64,
) -> String {
    let mut best: Option<&AirportLookupItem> = None;
    let mut best_distance = f64::MAX;
    for airport in airports {
        let distance = great_circle_distance_nm(
            latitude,
            longitude,
            airport.latitude_deg,
            airport.longitude_deg,
        );
        if distance < best_distance {
            best_distance = distance;
            best = Some(airport);
        }
    }

    match best {
        Some(airport) if best_distance <= max_distance_nm => airport.ident.clone(),
        _ => String::new(),
    }
}

/// The distance between two positions in nautical miles.
///
/// The original names this method `GreatCircleDistanceNm` and uses it to
/// find the airport of the aircraft.
pub(crate) fn great_circle_distance_nm(
    latitude_one: f64,
    longitude_one: f64,
    latitude_two: f64,
    longitude_two: f64,
) -> f64 {
    let to_radians = |degrees: f64| degrees * std::f64::consts::PI / 180.0;
    let delta_latitude = to_radians(latitude_two - latitude_one);
    let delta_longitude = to_radians(longitude_two - longitude_one);
    let a = (delta_latitude / 2.0).sin().powi(2)
        + to_radians(latitude_one).cos()
            * to_radians(latitude_two).cos()
            * (delta_longitude / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().atan2((1.0 - a).max(0.0).sqrt());
    3440.065 * c
}

/// The cache of the airport dataset.
///
/// The original keeps the dataset and the AIRAC state below
/// `%APPDATA%\efbX\cache`.
#[derive(Debug, Clone)]
pub struct AirportCache {
    /// `airports_cache.csv`.
    pub dataset: PathBuf,
    /// `airac_cycle.json`.
    pub cycle_state: PathBuf,
}

impl AirportCache {
    /// The cache of the current account.
    pub fn in_app_data(app_data_root: &Path) -> Self {
        let cache = app_data_root.join("cache");
        Self {
            dataset: cache.join("airports_cache.csv"),
            cycle_state: cache.join("airac_cycle.json"),
        }
    }
}

/// The AIRAC cycle that the original publishes.
///
/// The cycles last 28 days and the calendar of the original starts on the
/// 23rd of January 2025.
pub(crate) fn current_airac_cycle(now: SystemTime) -> String {
    let seconds = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default();
    let days = seconds.div_euclid(86_400);
    let base = days_from_civil(
        AIRAC_CYCLE_EPOCH.0,
        AIRAC_CYCLE_EPOCH.1,
        AIRAC_CYCLE_EPOCH.2,
    );
    let elapsed = days - base;
    let cycle = elapsed / 28;
    let year_offset = cycle / 13;
    let cycle_within_year = cycle % 13 + 1;
    let year = 25 + year_offset;
    format!("{year:02}{cycle_within_year:02}")
}

/// Builds the lookup table from the airport dataset.
///
/// The original returns an empty table when the document does not hold the
/// columns it needs, and the connector then reports that the airport data is
/// not ready.
pub(crate) fn build_airport_lookup_from_csv(csv_text: &str) -> Vec<AirportLookupItem> {
    let mut lookup = Vec::new();
    // The original writes the dataset with a byte order mark and reads it
    // with a reader that removes the mark again.
    let csv_text = csv_text.strip_prefix('\u{feff}').unwrap_or(csv_text);
    if csv_text.trim().is_empty() {
        return lookup;
    }

    let lines = csv_lines(csv_text);
    let Some(header_line) = lines.first() else {
        return lookup;
    };
    if header_line.trim().is_empty() {
        return lookup;
    }

    let header = parse_csv_line(header_line);
    let find = |name: &str| {
        header
            .iter()
            .position(|column| column.eq_ignore_ascii_case(name))
            .map(|index| index as isize)
            .unwrap_or(-1)
    };
    let ident_index = find("ident");
    let iata_index = find("iata_code");
    let name_index = find("name");
    let municipality_index = find("municipality");
    let iso_country_index = find("iso_country");
    let iso_region_index = find("iso_region");
    let latitude_index = find("latitude_deg");
    let longitude_index = find("longitude_deg");
    let type_index = find("type");
    let closed_index = find("closed");

    if ident_index < 0 || latitude_index < 0 || longitude_index < 0 || type_index < 0 {
        return lookup;
    }

    for line in lines.iter().skip(1) {
        if line.trim().is_empty() {
            continue;
        }
        let columns = parse_csv_line(line);
        let max_needed = [
            ident_index,
            iata_index,
            latitude_index,
            longitude_index,
            type_index,
            closed_index,
        ]
        .into_iter()
        .max()
        .unwrap_or_default();
        if columns.len() as isize <= max_needed {
            continue;
        }

        let column = |index: isize| -> String {
            if index < 0 {
                return String::new();
            }
            columns
                .get(index as usize)
                .map(|value| value.trim().to_owned())
                .unwrap_or_default()
        };

        let ident = column(ident_index);
        let iata = column(iata_index);
        let name = column(name_index);
        let municipality = column(municipality_index);
        let iso_country = column(iso_country_index);
        let iso_region = column(iso_region_index);
        let airport_type = column(type_index);
        let closed = column(closed_index);

        if !looks_like_icao(&ident) || !is_allowed_airport_type(&airport_type) {
            continue;
        }
        if closed.eq_ignore_ascii_case("yes")
            || closed.eq_ignore_ascii_case("1")
            || closed.eq_ignore_ascii_case("true")
        {
            continue;
        }
        let Some(latitude) = parse_double(&column(latitude_index)) else {
            continue;
        };
        let Some(longitude) = parse_double(&column(longitude_index)) else {
            continue;
        };

        lookup.push(AirportLookupItem {
            ident: ident.to_uppercase(),
            iata_code: non_empty(&iata).map(|value| value.to_uppercase()),
            name: non_empty(&name),
            municipality: non_empty(&municipality),
            iso_country: non_empty(&iso_country).map(|value| value.to_uppercase()),
            iso_region: non_empty(&iso_region).map(|value| value.to_uppercase()),
            airport_type: non_empty(&airport_type),
            latitude_deg: latitude,
            longitude_deg: longitude,
        });
    }

    apply_airport_ident_overrides(&mut lookup);
    lookup
}

/// Applies the two identifier overrides of the original.
fn apply_airport_ident_overrides(lookup: &mut [AirportLookupItem]) {
    apply_airport_ident_override(
        lookup,
        "SPIM",
        "SPJC",
        "Jorge Chávez International Airport",
        "LIM",
    );
    apply_airport_ident_override(
        lookup,
        "KPBI",
        "KDJT",
        "President Donald J. Trump International Airport",
        "DJT",
    );
}

/// Applies one identifier override of the original.
///
/// The original keeps the position of the airport in the table and only
/// replaces the identifier when the current one is not in the table yet.
fn apply_airport_ident_override(
    lookup: &mut [AirportLookupItem],
    legacy_ident: &str,
    current_ident: &str,
    current_name: &str,
    current_iata: &str,
) {
    let mut index = lookup
        .iter()
        .position(|airport| airport.ident.eq_ignore_ascii_case(current_ident));
    if index.is_none() {
        index = lookup
            .iter()
            .position(|airport| airport.ident.eq_ignore_ascii_case(legacy_ident));
        let Some(index) = index else {
            return;
        };
        lookup[index].ident = current_ident.to_owned();
    }

    let index = index.expect("the airport of the override");
    lookup[index].name = Some(current_name.to_owned());
    lookup[index].iata_code = Some(current_iata.to_owned());
}

/// Whether the identifier of an airport is an ICAO code.
fn looks_like_icao(ident: &str) -> bool {
    if ident.is_empty() || ident.chars().count() != 4 {
        return false;
    }
    ident.chars().all(|character| character.is_alphanumeric())
}

/// The airport types the original keeps.
fn is_allowed_airport_type(airport_type: &str) -> bool {
    airport_type.eq_ignore_ascii_case("small_airport")
        || airport_type.eq_ignore_ascii_case("medium_airport")
        || airport_type.eq_ignore_ascii_case("large_airport")
}

/// Splits a document into the lines of a CSV file.
///
/// The original reads the document with a `StringReader`, which ends a line
/// at a line feed, a carriage return or a carriage return followed by a line
/// feed.
pub(crate) fn csv_lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\n' => {
                lines.push(&text[start..index]);
                index += 1;
                start = index;
            }
            b'\r' => {
                lines.push(&text[start..index]);
                index += 1;
                if index < bytes.len() && bytes[index] == b'\n' {
                    index += 1;
                }
                start = index;
            }
            _ => index += 1,
        }
    }
    if start < bytes.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Splits one line of a CSV file into its columns.
///
/// The original understands quoted columns and doubled quotes inside a
/// quoted column.
pub(crate) fn parse_csv_line(line: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut buffer = String::new();
    let mut in_quotes = false;
    let characters: Vec<char> = line.chars().collect();
    let mut index = 0;
    while index < characters.len() {
        match characters[index] {
            '"' => {
                if in_quotes && index + 1 < characters.len() && characters[index + 1] == '"' {
                    buffer.push('"');
                    index += 1;
                } else {
                    in_quotes = !in_quotes;
                }
                index += 1;
                continue;
            }
            ',' if !in_quotes => {
                result.push(std::mem::take(&mut buffer));
                index += 1;
                continue;
            }
            character => buffer.push(character),
        }
        index += 1;
    }
    result.push(buffer);
    result
}

/// Parses a number the way the original parses it.
fn parse_double(value: &str) -> Option<f64> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

/// The empty string of the original is a missing value.
fn non_empty(value: &str) -> Option<String> {
    if value.trim().is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

/// Reads the AIRAC state of the caches.
///
/// The original deletes the file when it is blank, when it holds the old
/// format or when it misses one of the dataset keys.
pub(crate) fn read_airac_cycle_state(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    // The original reads the file with a reader that removes the byte order
    // mark of the strict writer.
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.trim().is_empty() {
        let _ = std::fs::remove_file(path);
        return None;
    }
    let document: Value = serde_json::from_str(text).ok()?;
    let object = document.as_object()?;
    if object.contains_key("current")
        || !object.contains_key("runways")
        || !object.contains_key("airports")
        || !object.contains_key("airspaces")
    {
        let _ = std::fs::remove_file(path);
        return None;
    }
    Some(document)
}

/// Writes the AIRAC state of the caches.
///
/// The original writes the document with the UTF-8 byte order mark, the
/// platform line ending and two spaces of indentation.
pub(crate) fn write_airac_cycle_state(path: &Path, state: &Value) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut document = String::from("\u{feff}");
    let text = serde_json::to_string_pretty(state)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    document.push_str(&text.replace('\n', "\r\n"));
    std::fs::write(path, document)
}

/// Records the cycle of the airport dataset in the AIRAC state.
pub(crate) fn record_airport_cycle(path: &Path, cycle: &str) -> std::io::Result<()> {
    let mut state = read_airac_cycle_state(path).unwrap_or_else(|| {
        let mut document = serde_json::Map::new();
        document.insert("runways".to_owned(), Value::String(String::new()));
        document.insert("airports".to_owned(), Value::String(String::new()));
        document.insert("airspaces".to_owned(), Value::String(String::new()));
        document.insert("airspacesSha256".to_owned(), Value::String(String::new()));
        document.insert(
            "airspacePacks".to_owned(),
            Value::Object(serde_json::Map::new()),
        );
        document.insert(
            "airspacePackFilterVersions".to_owned(),
            Value::Object(serde_json::Map::new()),
        );
        Value::Object(document)
    });

    if let Some(object) = state.as_object_mut() {
        object.insert("airports".to_owned(), Value::String(cycle.to_owned()));
    }
    write_airac_cycle_state(path, &state)
}

/// Records the cycle of the runway dataset in the AIRAC state.
pub(crate) fn record_runway_cycle(path: &Path, cycle: &str) -> std::io::Result<()> {
    let mut state = read_airac_cycle_state(path).unwrap_or_else(|| {
        let mut document = serde_json::Map::new();
        document.insert("runways".to_owned(), Value::String(String::new()));
        document.insert("airports".to_owned(), Value::String(String::new()));
        document.insert("airspaces".to_owned(), Value::String(String::new()));
        document.insert("airspacesSha256".to_owned(), Value::String(String::new()));
        document.insert(
            "airspacePacks".to_owned(),
            Value::Object(serde_json::Map::new()),
        );
        document.insert(
            "airspacePackFilterVersions".to_owned(),
            Value::Object(serde_json::Map::new()),
        );
        Value::Object(document)
    });

    if let Some(object) = state.as_object_mut() {
        object.insert("runways".to_owned(), Value::String(cycle.to_owned()));
    }
    write_airac_cycle_state(path, &state)
}

#[cfg(test)]
mod tests {
    use super::{
        build_airport_lookup_from_csv, current_airac_cycle, parse_csv_line, read_airac_cycle_state,
        record_airport_cycle,
    };
    use std::time::{Duration, UNIX_EPOCH};

    const DATASET: &str = concat!(
        "\"id\",\"ident\",\"type\",\"name\",\"iata_code\",\"municipality\",\"iso_country\",\"iso_region\",\"latitude_deg\",\"longitude_deg\",\"closed\"\n",
        "1,\"KJFK\",\"large_airport\",\"John F Kennedy International Airport\",\"JFK\",\"New York\",\"US\",\"NY\",\"40.6398\",\"-73.7789\",\"\"\n",
        "2,\"EGLL\",\"large_airport\",\"London Heathrow Airport\",\"LHR\",\"London\",\"GB\",\"ENG\",\"51.4706\",\"-0.4619\",\"\"\n",
        "3,\"ZZZZ\",\"small_airport\",\"Closed Field\",\"\",\"Nowhere\",\"US\",\"NY\",\"10.0\",\"20.0\",\"yes\"\n",
        "4,\"LFPG\",\"medium_airport\",\"Paris Charles de Gaulle Airport\",\"CDG\",\"Paris\",\"FR\",\"J\",\"49.0097\",\"2.5479\",\"\"\n",
    );

    #[test]
    fn builds_the_lookup_table_of_the_original() {
        let lookup = build_airport_lookup_from_csv(DATASET);
        assert_eq!(lookup.len(), 3);

        assert_eq!(lookup[0].ident, "KJFK");
        assert_eq!(lookup[0].iata_code.as_deref(), Some("JFK"));
        assert_eq!(
            lookup[0].name.as_deref(),
            Some("John F Kennedy International Airport")
        );
        assert_eq!(lookup[0].municipality.as_deref(), Some("New York"));
        assert_eq!(lookup[0].iso_country.as_deref(), Some("US"));
        assert_eq!(lookup[0].iso_region.as_deref(), Some("NY"));
        assert_eq!(lookup[0].airport_type.as_deref(), Some("large_airport"));
        assert_eq!(lookup[0].latitude_deg, 40.6398);
        assert_eq!(lookup[0].longitude_deg, -73.7789);
    }

    #[test]
    fn skips_the_closed_airports() {
        let lookup = build_airport_lookup_from_csv(DATASET);
        assert!(lookup.iter().all(|airport| airport.ident != "ZZZZ"));
    }

    #[test]
    fn needs_the_columns_of_the_original() {
        assert!(build_airport_lookup_from_csv("a,b,c\n1,2,3\n").is_empty());
        assert!(build_airport_lookup_from_csv("").is_empty());
        assert!(build_airport_lookup_from_csv("   \n").is_empty());
    }

    #[test]
    fn applies_the_identifier_overrides_of_the_original() {
        let dataset = concat!(
            "\"ident\",\"type\",\"name\",\"iata_code\",\"municipality\",\"iso_country\",\"iso_region\",\"latitude_deg\",\"longitude_deg\",\"closed\"\n",
            "\"SPIM\",\"small_airport\",\"Jorge Chavez Old\",\"LIM\",\"Lima\",\"PE\",\"LIM\",\"-12.0\",\"-77.0\",\"\"\n",
            "\"KPBI\",\"large_airport\",\"Palm Beach International\",\"PBI\",\"Palm Beach\",\"US\",\"FL\",\"26.0\",\"-80.0\",\"\"\n",
        );
        let lookup = build_airport_lookup_from_csv(dataset);
        assert_eq!(lookup.len(), 2);
        assert_eq!(lookup[0].ident, "SPJC");
        assert_eq!(
            lookup[0].name.as_deref(),
            Some("Jorge Chávez International Airport")
        );
        assert_eq!(lookup[0].iata_code.as_deref(), Some("LIM"));
        assert_eq!(lookup[1].ident, "KDJT");
        assert_eq!(
            lookup[1].name.as_deref(),
            Some("President Donald J. Trump International Airport")
        );
        assert_eq!(lookup[1].iata_code.as_deref(), Some("DJT"));
    }

    #[test]
    fn understands_the_quoted_columns_of_the_original() {
        let columns = parse_csv_line("\"a,1\",\"b\"\"c\",d");
        assert_eq!(columns, vec!["a,1", "b\"c", "d"]);
    }

    #[test]
    fn removes_the_byte_order_mark_of_the_dataset() {
        let lookup = build_airport_lookup_from_csv(&format!("\u{feff}{DATASET}"));
        assert_eq!(lookup.len(), 3);
        assert_eq!(lookup[0].ident, "KJFK");
    }

    #[test]
    fn publishes_the_cycle_of_the_original() {
        let moment = UNIX_EPOCH + Duration::from_secs(1_797_120_000);
        assert_eq!(current_airac_cycle(moment), "2612");
    }

    #[test]
    fn records_the_cycle_beside_the_other_datasets() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-airac-test-{}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::create_dir_all(&directory).expect("the test directory");
        let path = directory.join("airac_cycle.json");

        let state = serde_json::json!({
            "runways": "2612",
            "airports": "2601",
            "airspaces": "2612",
            "airspacesSha256": "",
            "airspacePacks": { "gb_asp": "2612" },
            "airspacePackFilterVersions": { "gb_asp": 1 }
        });
        super::write_airac_cycle_state(&path, &state).expect("the state file");

        record_airport_cycle(&path, "2612").expect("the cycle");
        let state = read_airac_cycle_state(&path).expect("the state");
        assert_eq!(state["airports"], serde_json::json!("2612"));
        assert_eq!(state["runways"], serde_json::json!("2612"));
        assert_eq!(state["airspacePacks"]["gb_asp"], serde_json::json!("2612"));

        std::fs::remove_dir_all(&directory).ok();
    }
}
