//! The runway dataset of the connector.
//!
//! The original connector downloads the runway list of OurAirports, keeps it
//! below `%APPDATA%\efbX\cache\runway_cache.dat` and publishes it in
//! `/efbx/runways`. The port reads the same cache, applies the same
//! overrides and writes the same JSON.
//!
//! The source is the decompiled `WebServer.cs`, `GetRunwayData.cs` and
//! `RunwayOverrides.cs` of `efbPro_Connector` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde::Deserialize;
use serde_json::Value;

use super::airports::{csv_lines, parse_csv_line};

/// The dataset that the original downloads.
pub(crate) const RUNWAYS_DATA_URL: &str =
    "https://davidmegginson.github.io/ourairports-data/runways.csv";

/// The identifier overrides of the original.
///
/// The original corrects the two airports that changed their identifier.
const AIRPORT_IDENTIFIER_OVERRIDES: [(&str, &str); 2] = [("SPIM", "SPJC"), ("KPBI", "KDJT")];

/// The fields that the overrides of the original may change.
const EDITABLE_FIELDS: [&str; 15] = [
    "length_ft",
    "width_ft",
    "surface",
    "lighted",
    "closed",
    "le_latitude_deg",
    "le_longitude_deg",
    "le_elevation_ft",
    "le_heading_degT",
    "le_displaced_threshold_ft",
    "he_latitude_deg",
    "he_longitude_deg",
    "he_elevation_ft",
    "he_heading_degT",
    "he_displaced_threshold_ft",
];

/// The runway overrides of the original assembly.
///
/// The original reads them from the embedded resource
/// `efbX.RunwayOverrides.json` of `efbX.dll`. The resource was extracted
/// with `tools/work/extract_resources.py`.
const RUNWAY_OVERRIDES: &str = r#"{
  "EIDW": {
    "10L/28R": {
      "le_displaced_threshold_ft": 919,
      "he_displaced_threshold_ft": 1476
    }
  },
  "EKVG": {
    "12/30": {
      "_replace_existing": true,
      "length_ft": 5902,
      "width_ft": 98,
      "surface": "ASP",
      "le_latitude_deg": 62.0670416667,
      "le_longitude_deg": -7.2909722222,
      "le_elevation_ft": 264,
      "le_heading_degT": 117.8,
      "le_displaced_threshold_ft": 0,
      "he_latitude_deg": 62.0594888889,
      "he_longitude_deg": -7.2605666667,
      "he_elevation_ft": 235,
      "he_heading_degT": 297.8,
      "he_displaced_threshold_ft": 0
    }
  }
}"#;

/// One runway of the dataset.
///
/// The original names the properties with the snake case names of the
/// OurAirports dataset.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Runway {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub airport_ref: i64,
    #[serde(default)]
    pub airport_ident: String,
    #[serde(default)]
    pub length_ft: Option<i64>,
    #[serde(default)]
    pub width_ft: Option<i64>,
    #[serde(default)]
    pub surface: String,
    #[serde(default)]
    pub lighted: i64,
    #[serde(default)]
    pub closed: i64,
    #[serde(default)]
    pub le_ident: String,
    #[serde(default)]
    pub le_latitude_deg: Option<f64>,
    #[serde(default)]
    pub le_longitude_deg: Option<f64>,
    #[serde(default)]
    pub le_elevation_ft: Option<f64>,
    #[serde(default, rename = "le_heading_degT")]
    pub le_heading_deg_t: Option<f64>,
    #[serde(default)]
    pub le_displaced_threshold_ft: Option<f64>,
    #[serde(default)]
    pub he_ident: String,
    #[serde(default)]
    pub he_latitude_deg: Option<f64>,
    #[serde(default)]
    pub he_longitude_deg: Option<f64>,
    #[serde(default)]
    pub he_elevation_ft: Option<f64>,
    #[serde(default, rename = "he_heading_degT")]
    pub he_heading_deg_t: Option<f64>,
    #[serde(default)]
    pub he_displaced_threshold_ft: Option<f64>,
}

/// The value of a field of a runway.
#[derive(Debug, Clone, PartialEq)]
enum FieldValue {
    /// A whole number.
    Integer(i64),
    /// A number with a fraction.
    Number(f64),
    /// Text.
    Text(String),
}

/// The runway dataset of the running connector.
#[derive(Debug)]
pub struct RunwayDataset {
    /// The runways of the dataset.
    pub rows: Vec<Runway>,
    /// The JSON of the dataset, the way the original writes it.
    pub json: String,
}

/// The runway dataset of the running connector.
#[derive(Debug, Default)]
pub struct RunwayStore {
    dataset: RwLock<Option<Arc<RunwayDataset>>>,
}

impl RunwayStore {
    /// The current dataset.
    ///
    /// The original answers `503` until the dataset is built.
    pub(crate) fn snapshot(&self) -> Option<Arc<RunwayDataset>> {
        self.dataset.read().ok().and_then(|dataset| dataset.clone())
    }

    /// Publishes a dataset.
    pub(crate) fn publish(&self, dataset: RunwayDataset) {
        if let Ok(mut current) = self.dataset.write() {
            *current = Some(Arc::new(dataset));
        }
    }

    /// The memory that the runways use.
    ///
    /// The original publishes the same numbers in the section of the runways
    /// of its diagnostics of the memory.
    pub(crate) fn diagnostics(&self) -> RunwayDiagnostics {
        let Some(dataset) = self.snapshot() else {
            return RunwayDiagnostics::default();
        };
        let mut airports: Vec<&str> = dataset
            .rows
            .iter()
            .map(|runway| runway.airport_ident.as_str())
            .collect();
        airports.sort_unstable();
        airports.dedup();
        RunwayDiagnostics {
            json_string_bytes: dataset.json.len() as u64 * 2,
            landing_airport_count: airports.len(),
            landing_runway_count: dataset.rows.len(),
        }
    }
}

/// The memory that the runways use.
///
/// The original publishes the same numbers in the section of the runways of
/// its diagnostics of the memory.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct RunwayDiagnostics {
    /// The number of the bytes of the JSON of the runways.
    pub json_string_bytes: u64,
    /// The number of the airports that have runways.
    pub landing_airport_count: usize,
    /// The number of the runways.
    pub landing_runway_count: usize,
}

/// The cache of the runway dataset.
///
/// The original keeps the dataset and the AIRAC state below
/// `%APPDATA%\efbX\cache`.
#[derive(Debug, Clone)]
pub struct RunwayCache {
    /// `runway_cache.dat`.
    pub dataset: PathBuf,
    /// `airac_cycle.json`.
    pub cycle_state: PathBuf,
}

impl RunwayCache {
    /// The cache of the current account.
    pub fn in_app_data(app_data_root: &Path) -> Self {
        let cache = app_data_root.join("cache");
        Self {
            dataset: cache.join("runway_cache.dat"),
            cycle_state: cache.join("airac_cycle.json"),
        }
    }
}

/// Builds the runways of the dataset.
///
/// The original reads the document of OurAirports with a reader of CSV and
/// keeps the order of the rows.
pub(crate) fn build_runways_from_csv(csv_text: &str) -> Vec<Runway> {
    let mut runways = Vec::new();
    // The original writes the dataset with a byte order mark and reads it
    // with a reader that removes the mark again.
    let csv_text = csv_text.strip_prefix('\u{feff}').unwrap_or(csv_text);
    if csv_text.trim().is_empty() {
        return runways;
    }

    let lines = csv_lines(csv_text);
    let Some(header_line) = lines.first() else {
        return runways;
    };
    if header_line.trim().is_empty() {
        return runways;
    }

    let header = parse_csv_line(header_line);
    let find = |name: &str| {
        header
            .iter()
            .position(|column| column.eq_ignore_ascii_case(name))
    };
    let id = find("id");
    let airport_ref = find("airport_ref");
    let airport_ident = find("airport_ident");
    let length_ft = find("length_ft");
    let width_ft = find("width_ft");
    let surface = find("surface");
    let lighted = find("lighted");
    let closed = find("closed");
    let le_ident = find("le_ident");
    let le_latitude_deg = find("le_latitude_deg");
    let le_longitude_deg = find("le_longitude_deg");
    let le_elevation_ft = find("le_elevation_ft");
    let le_heading_deg_t = find("le_heading_degT");
    let le_displaced_threshold_ft = find("le_displaced_threshold_ft");
    let he_ident = find("he_ident");
    let he_latitude_deg = find("he_latitude_deg");
    let he_longitude_deg = find("he_longitude_deg");
    let he_elevation_ft = find("he_elevation_ft");
    let he_heading_deg_t = find("he_heading_degT");
    let he_displaced_threshold_ft = find("he_displaced_threshold_ft");

    for line in lines.iter().skip(1) {
        if line.trim().is_empty() {
            continue;
        }
        let columns = parse_csv_line(line);
        let column = |index: Option<usize>| -> String {
            match index {
                Some(index) => columns.get(index).cloned().unwrap_or_default(),
                None => String::new(),
            }
        };

        runways.push(Runway {
            id: parse_integer(&column(id)).unwrap_or_default(),
            airport_ref: parse_integer(&column(airport_ref)).unwrap_or_default(),
            airport_ident: column(airport_ident),
            length_ft: parse_integer(&column(length_ft)),
            width_ft: parse_integer(&column(width_ft)),
            surface: column(surface),
            lighted: parse_integer(&column(lighted)).unwrap_or_default(),
            closed: parse_integer(&column(closed)).unwrap_or_default(),
            le_ident: column(le_ident),
            le_latitude_deg: parse_number(&column(le_latitude_deg)),
            le_longitude_deg: parse_number(&column(le_longitude_deg)),
            le_elevation_ft: parse_number(&column(le_elevation_ft)),
            le_heading_deg_t: parse_number(&column(le_heading_deg_t)),
            le_displaced_threshold_ft: parse_number(&column(le_displaced_threshold_ft)),
            he_ident: column(he_ident),
            he_latitude_deg: parse_number(&column(he_latitude_deg)),
            he_longitude_deg: parse_number(&column(he_longitude_deg)),
            he_elevation_ft: parse_number(&column(he_elevation_ft)),
            he_heading_deg_t: parse_number(&column(he_heading_deg_t)),
            he_displaced_threshold_ft: parse_number(&column(he_displaced_threshold_ft)),
        });
    }

    runways
}

/// Parses a whole number of the dataset.
///
/// The original leaves the field of a row at its default value when the
/// column does not hold a number.
fn parse_integer(value: &str) -> Option<i64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    value.parse::<i64>().ok()
}

/// Parses a number of the dataset.
fn parse_number(value: &str) -> Option<f64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    value.parse::<f64>().ok().filter(|value| value.is_finite())
}

/// Applies the overrides of the original to the runways.
///
/// The original corrects the identifiers of two airports and applies the
/// fields of the embedded resource. It reports whether it changed
/// something, because it writes the dataset without indentation then.
pub(crate) fn apply_runway_overrides(runways: &mut [Runway]) -> bool {
    let mut changed = false;

    for runway in runways.iter_mut() {
        let replacement = AIRPORT_IDENTIFIER_OVERRIDES
            .iter()
            .find(|(legacy, _)| runway.airport_ident.trim().eq_ignore_ascii_case(legacy))
            .map(|(_, current)| *current);
        if let Some(current) = replacement {
            runway.airport_ident = current.to_owned();
            changed = true;
        }
    }

    let Ok(overrides) = serde_json::from_str::<Value>(RUNWAY_OVERRIDES) else {
        return changed;
    };
    let Some(overrides) = overrides.as_object() else {
        return changed;
    };

    let mut by_airport_and_ends: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, runway) in runways.iter().enumerate() {
        if runway.airport_ident.trim().is_empty()
            || runway.le_ident.trim().is_empty()
            || runway.he_ident.trim().is_empty()
        {
            continue;
        }
        let key = make_key(&runway.airport_ident, &runway.le_ident, &runway.he_ident);
        by_airport_and_ends.entry(key).or_default().push(index);
    }

    for (airport, runways_of_airport) in overrides {
        let Some(runways_of_airport) = runways_of_airport.as_object() else {
            continue;
        };
        for (name, fields) in runways_of_airport {
            let Some(fields) = fields.as_object() else {
                continue;
            };
            let ends: Vec<&str> = name.split('/').map(str::trim).collect();
            if ends.len() != 2 || ends[0].is_empty() || ends[1].is_empty() {
                continue;
            }
            let key = make_key(airport, ends[0], ends[1]);
            let Some(matches) = by_airport_and_ends.get_mut(&key) else {
                continue;
            };
            if matches.len() != 1 {
                continue;
            }
            let index = matches[0];
            let reversed = !runways[index].le_ident.trim().eq_ignore_ascii_case(ends[0]);
            let replace_existing = fields
                .get("_replace_existing")
                .and_then(Value::as_bool)
                .unwrap_or(false);

            for (field, value) in fields {
                if field.starts_with('_') {
                    continue;
                }
                let field = if reversed {
                    swap_end_prefix(field)
                } else {
                    field.as_str().to_owned()
                };
                if !EDITABLE_FIELDS.contains(&field.as_str()) {
                    continue;
                }
                let Some(new_value) = override_value(&field, value) else {
                    continue;
                };
                if !is_valid_value(&field, &new_value) {
                    continue;
                }
                let current = field_value(&runways[index], &field);
                if current.as_ref() == Some(&new_value) {
                    continue;
                }
                let has_value = current.is_some();
                if !replace_existing && has_value {
                    continue;
                }
                set_field_value(&mut runways[index], &field, new_value);
                changed = true;
            }
        }
    }

    changed
}

/// The key of a runway of the overrides.
///
/// The original writes the two ends of a runway in the same order for every
/// runway of an airport.
fn make_key(airport: &str, end_a: &str, end_b: &str) -> String {
    let a = end_a.trim().to_ascii_uppercase();
    let b = end_b.trim().to_ascii_uppercase();
    let airport = airport.trim().to_ascii_uppercase();
    if a <= b {
        format!("{airport}|{a}|{b}")
    } else {
        format!("{airport}|{b}|{a}")
    }
}

/// The name of the other end of a runway.
///
/// The original swaps the two ends of a field when the runway of the
/// override is the other way round.
fn swap_end_prefix(field: &str) -> String {
    if let Some(rest) = field.strip_prefix("le_") {
        return format!("he_{rest}");
    }
    if let Some(rest) = field.strip_prefix("he_") {
        return format!("le_{rest}");
    }
    field.to_owned()
}

/// The value of an override of a field.
///
/// The original reads the value of the field with the type of the property.
fn override_value(field: &str, value: &Value) -> Option<FieldValue> {
    match field {
        "length_ft" | "width_ft" | "lighted" | "closed" => {
            value.as_i64().map(FieldValue::Integer).or_else(|| {
                value
                    .as_f64()
                    .filter(|number| number.fract() == 0.0)
                    .map(|number| number as i64)
                    .map(FieldValue::Integer)
            })
        }
        "surface" => value.as_str().map(|text| FieldValue::Text(text.to_owned())),
        _ => value.as_f64().map(FieldValue::Number).or_else(|| {
            value
                .as_i64()
                .map(|number| number as f64)
                .map(FieldValue::Number)
        }),
    }
}

/// Whether the value of an override is valid.
fn is_valid_value(field: &str, value: &FieldValue) -> bool {
    match value {
        FieldValue::Integer(number) => {
            if field == "lighted" || field == "closed" {
                return (0..=1).contains(number);
            }
            if field == "length_ft" || field == "width_ft" {
                return *number > 0 && *number < 100_000;
            }
            true
        }
        FieldValue::Number(number) => {
            if !number.is_finite() {
                return false;
            }
            if field.ends_with("latitude_deg") {
                return (-90.0..=90.0).contains(number);
            }
            if field.ends_with("longitude_deg") {
                return (-180.0..=180.0).contains(number);
            }
            if field.ends_with("heading_degT") {
                return (0.0..=360.0).contains(number);
            }
            if field.ends_with("displaced_threshold_ft") {
                return *number >= 0.0 && *number < 100_000.0;
            }
            true
        }
        FieldValue::Text(text) => {
            if field == "surface" && !text.trim().is_empty() {
                return text.chars().count() <= 32;
            }
            false
        }
    }
}

/// The current value of a field of a runway.
fn field_value(runway: &Runway, field: &str) -> Option<FieldValue> {
    match field {
        "length_ft" => runway.length_ft.map(FieldValue::Integer),
        "width_ft" => runway.width_ft.map(FieldValue::Integer),
        "surface" => Some(FieldValue::Text(runway.surface.clone())),
        "lighted" => Some(FieldValue::Integer(runway.lighted)),
        "closed" => Some(FieldValue::Integer(runway.closed)),
        "le_latitude_deg" => runway.le_latitude_deg.map(FieldValue::Number),
        "le_longitude_deg" => runway.le_longitude_deg.map(FieldValue::Number),
        "le_elevation_ft" => runway.le_elevation_ft.map(FieldValue::Number),
        "le_heading_degT" => runway.le_heading_deg_t.map(FieldValue::Number),
        "le_displaced_threshold_ft" => runway.le_displaced_threshold_ft.map(FieldValue::Number),
        "he_latitude_deg" => runway.he_latitude_deg.map(FieldValue::Number),
        "he_longitude_deg" => runway.he_longitude_deg.map(FieldValue::Number),
        "he_elevation_ft" => runway.he_elevation_ft.map(FieldValue::Number),
        "he_heading_degT" => runway.he_heading_deg_t.map(FieldValue::Number),
        "he_displaced_threshold_ft" => runway.he_displaced_threshold_ft.map(FieldValue::Number),
        _ => None,
    }
}

/// Writes a new value into a field of a runway.
fn set_field_value(runway: &mut Runway, field: &str, value: FieldValue) {
    match (field, value) {
        ("length_ft", FieldValue::Integer(number)) => runway.length_ft = Some(number),
        ("width_ft", FieldValue::Integer(number)) => runway.width_ft = Some(number),
        ("surface", FieldValue::Text(text)) => runway.surface = text,
        ("lighted", FieldValue::Integer(number)) => runway.lighted = number,
        ("closed", FieldValue::Integer(number)) => runway.closed = number,
        ("le_latitude_deg", FieldValue::Number(number)) => runway.le_latitude_deg = Some(number),
        ("le_longitude_deg", FieldValue::Number(number)) => runway.le_longitude_deg = Some(number),
        ("le_elevation_ft", FieldValue::Number(number)) => runway.le_elevation_ft = Some(number),
        ("le_heading_degT", FieldValue::Number(number)) => runway.le_heading_deg_t = Some(number),
        ("le_displaced_threshold_ft", FieldValue::Number(number)) => {
            runway.le_displaced_threshold_ft = Some(number)
        }
        ("he_latitude_deg", FieldValue::Number(number)) => runway.he_latitude_deg = Some(number),
        ("he_longitude_deg", FieldValue::Number(number)) => runway.he_longitude_deg = Some(number),
        ("he_elevation_ft", FieldValue::Number(number)) => runway.he_elevation_ft = Some(number),
        ("he_heading_degT", FieldValue::Number(number)) => runway.he_heading_deg_t = Some(number),
        ("he_displaced_threshold_ft", FieldValue::Number(number)) => {
            runway.he_displaced_threshold_ft = Some(number)
        }
        _ => {}
    }
}

/// Writes the dataset as the original writes it.
///
/// The original writes the dataset of the download with an indentation of two
/// spaces and writes it without an indentation when an override changed
/// something.
pub(crate) fn write_runway_json(runways: &[Runway], pretty: bool) -> String {
    let mut json = String::new();
    if runways.is_empty() {
        json.push_str("[]");
        return json;
    }

    if pretty {
        json.push_str("[\n");
        for (index, runway) in runways.iter().enumerate() {
            json.push_str("  {\n");
            write_fields(runway, &mut json, "    ", true);
            json.push_str("\n  }");
            if index + 1 < runways.len() {
                json.push(',');
            }
            json.push('\n');
        }
        json.push(']');
    } else {
        json.push('[');
        for (index, runway) in runways.iter().enumerate() {
            if index > 0 {
                json.push(',');
            }
            json.push('{');
            write_fields(runway, &mut json, "", false);
            json.push('}');
        }
        json.push(']');
    }

    json
}

/// Writes the fields of a runway.
fn write_fields(runway: &Runway, json: &mut String, indent: &str, pretty: bool) {
    let mut first = true;
    let mut field = |json: &mut String, name: &str, value: String| {
        if !first {
            json.push(',');
            if pretty {
                json.push('\n');
            }
        }
        first = false;
        if pretty {
            json.push_str(indent);
        }
        json.push('"');
        json.push_str(name);
        json.push_str("\":");
        if pretty {
            json.push(' ');
        }
        json.push_str(&value);
    };

    field(json, "id", runway.id.to_string());
    field(json, "airport_ref", runway.airport_ref.to_string());
    field(json, "airport_ident", json_string(&runway.airport_ident));
    field(json, "length_ft", json_integer(runway.length_ft));
    field(json, "width_ft", json_integer(runway.width_ft));
    field(json, "surface", json_string(&runway.surface));
    field(json, "lighted", runway.lighted.to_string());
    field(json, "closed", runway.closed.to_string());
    field(json, "le_ident", json_string(&runway.le_ident));
    field(json, "le_latitude_deg", json_number(runway.le_latitude_deg));
    field(
        json,
        "le_longitude_deg",
        json_number(runway.le_longitude_deg),
    );
    field(json, "le_elevation_ft", json_number(runway.le_elevation_ft));
    field(
        json,
        "le_heading_degT",
        json_number(runway.le_heading_deg_t),
    );
    field(
        json,
        "le_displaced_threshold_ft",
        json_number(runway.le_displaced_threshold_ft),
    );
    field(json, "he_ident", json_string(&runway.he_ident));
    field(json, "he_latitude_deg", json_number(runway.he_latitude_deg));
    field(
        json,
        "he_longitude_deg",
        json_number(runway.he_longitude_deg),
    );
    field(json, "he_elevation_ft", json_number(runway.he_elevation_ft));
    field(
        json,
        "he_heading_degT",
        json_number(runway.he_heading_deg_t),
    );
    field(
        json,
        "he_displaced_threshold_ft",
        json_number(runway.he_displaced_threshold_ft),
    );
}

/// A whole number of the JSON.
fn json_integer(value: Option<i64>) -> String {
    match value {
        Some(value) => value.to_string(),
        None => "null".to_owned(),
    }
}

/// A number of the JSON.
///
/// The original writes the shortest form of a number that reads back to the
/// same number. The zero of a negative number keeps its sign.
fn json_number(value: Option<f64>) -> String {
    match value {
        Some(value) => format!("{value}"),
        None => "null".to_owned(),
    }
}

/// A text of the JSON.
///
/// The original escapes the characters that the writer of the JSON of .NET
/// escapes for a browser.
fn json_string(value: &str) -> String {
    let mut text = String::with_capacity(value.len() + 2);
    text.push('"');
    for character in value.chars() {
        match character {
            '"' => text.push_str("\\\""),
            '\\' => text.push_str("\\\\"),
            '\n' => text.push_str("\\n"),
            '\r' => text.push_str("\\r"),
            '\t' => text.push_str("\\t"),
            '\u{8}' => text.push_str("\\b"),
            '\u{c}' => text.push_str("\\f"),
            '<' => text.push_str("\\u003C"),
            '>' => text.push_str("\\u003E"),
            '&' => text.push_str("\\u0026"),
            '\'' => text.push_str("\\u0027"),
            '+' => text.push_str("\\u002B"),
            character if (character as u32) < 0x20 => {
                text.push_str(&format!("\\u{:04X}", character as u32));
            }
            character if (character as u32) < 0x80 => text.push(character),
            character => {
                let mut buffer = [0_u16; 2];
                for unit in character.encode_utf16(&mut buffer) {
                    text.push_str(&format!("\\u{:04X}", unit));
                }
            }
        }
    }
    text.push('"');
    text
}

#[cfg(test)]
mod tests {
    use super::{
        apply_runway_overrides, build_runways_from_csv, make_key, write_runway_json, Runway,
    };

    const DATASET: &str = concat!(
        "\"id\",\"airport_ref\",\"airport_ident\",\"length_ft\",\"width_ft\",\"surface\",\"lighted\",\"closed\",\"le_ident\",\"le_latitude_deg\",\"le_longitude_deg\",\"le_elevation_ft\",\"le_heading_degT\",\"le_displaced_threshold_ft\",\"he_ident\",\"he_latitude_deg\",\"he_longitude_deg\",\"he_elevation_ft\",\"he_heading_degT\",\"he_displaced_threshold_ft\"\n",
        "269,31874,\"KJFK\",\"14511\",\"200\",\"ASP\",\"1\",\"0\",\"04L\",\"40.6323\",\"-73.7714\",\"13\",\"43.4\",\"\", \"04R\",\"40.6323\",\"-73.7714\",\"13\",\"223.4\",\"\"\n",
        "270,31874,\"KJFK\",\"14511\",\"200\",\"ASP\",\"1\",\"0\",\"04R\",\"40.6323\",\"-73.7714\",\"13\",\"43.4\",\"\", \"22L\",\"40.6323\",\"-73.7714\",\"13\",\"223.4\",\"\"\n",
        "1,2,\"SPIM\",\"11000\",\"150\",\"ASP\",\"0\",\"0\",\"10\",\"-12.0\",\"-77.0\",\"100\",\"100.0\",\"\", \"28\",\"-12.0\",\"-77.0\",\"100\",\"280.0\",\"\"\n",
    );

    fn runway(ident: &str, low: &str, high: &str) -> Runway {
        Runway {
            id: 1,
            airport_ref: 2,
            airport_ident: ident.to_owned(),
            length_ft: Some(1000),
            width_ft: Some(50),
            surface: "ASP".to_owned(),
            lighted: 1,
            closed: 0,
            le_ident: low.to_owned(),
            le_latitude_deg: Some(1.0),
            le_longitude_deg: Some(2.0),
            le_elevation_ft: Some(3.0),
            le_heading_deg_t: Some(4.0),
            le_displaced_threshold_ft: None,
            he_ident: high.to_owned(),
            he_latitude_deg: Some(5.0),
            he_longitude_deg: Some(6.0),
            he_elevation_ft: Some(7.0),
            he_heading_deg_t: Some(8.0),
            he_displaced_threshold_ft: None,
        }
    }

    #[test]
    fn builds_the_runways_of_the_dataset() {
        let runways = build_runways_from_csv(DATASET);
        assert_eq!(runways.len(), 3);
        assert_eq!(runways[0].airport_ident, "KJFK");
        assert_eq!(runways[0].length_ft, Some(14511));
        assert_eq!(runways[0].width_ft, Some(200));
        assert_eq!(runways[0].surface, "ASP");
        assert_eq!(runways[0].lighted, 1);
        assert_eq!(runways[0].closed, 0);
        assert_eq!(runways[0].le_ident, "04L");
        assert_eq!(runways[0].le_latitude_deg, Some(40.6323));
        assert_eq!(runways[0].le_heading_deg_t, Some(43.4));
        assert_eq!(runways[0].le_displaced_threshold_ft, None);
    }

    #[test]
    fn corrects_the_identifiers_of_the_airports() {
        let mut runways = build_runways_from_csv(DATASET);
        assert!(apply_runway_overrides(&mut runways));
        assert_eq!(runways[2].airport_ident, "SPJC");
    }

    #[test]
    fn writes_the_displaced_threshold_of_the_overrides() {
        let mut runways = vec![runway("EIDW", "10L", "28R")];
        assert!(apply_runway_overrides(&mut runways));
        assert_eq!(runways[0].le_displaced_threshold_ft, Some(919.0));
        assert_eq!(runways[0].he_displaced_threshold_ft, Some(1476.0));
    }

    #[test]
    fn keeps_the_value_of_the_dataset_without_the_permission() {
        let mut runways = vec![runway("EIDW", "10L", "28R")];
        runways[0].le_displaced_threshold_ft = Some(100.0);
        apply_runway_overrides(&mut runways);
        assert_eq!(runways[0].le_displaced_threshold_ft, Some(100.0));
    }

    #[test]
    fn replaces_the_value_of_the_dataset_with_the_permission() {
        let mut runways = vec![runway("EKVG", "12", "30")];
        assert!(apply_runway_overrides(&mut runways));
        assert_eq!(runways[0].length_ft, Some(5902));
        assert_eq!(runways[0].width_ft, Some(98));
        assert_eq!(runways[0].surface, "ASP");
        assert_eq!(runways[0].le_latitude_deg, Some(62.0670416667));
        assert_eq!(runways[0].he_displaced_threshold_ft, Some(0.0));
    }

    #[test]
    fn writes_the_dataset_the_way_the_original_writes_it() {
        let runways = vec![runway("KJFK", "04L", "22R")];
        let json = write_runway_json(&runways, true);
        assert!(json.starts_with("[\n  {\n    \"id\": 1,\n"));
        assert!(json.contains("\"le_heading_degT\": 4,"));
        assert!(json.contains("\"le_displaced_threshold_ft\": null,"));
        assert!(json.ends_with("\n  }\n]"));

        let json = write_runway_json(&runways, false);
        assert_eq!(
            json,
            "[{\"id\":1,\"airport_ref\":2,\"airport_ident\":\"KJFK\",\"length_ft\":1000,\"width_ft\":50,\"surface\":\"ASP\",\"lighted\":1,\"closed\":0,\"le_ident\":\"04L\",\"le_latitude_deg\":1,\"le_longitude_deg\":2,\"le_elevation_ft\":3,\"le_heading_degT\":4,\"le_displaced_threshold_ft\":null,\"he_ident\":\"22R\",\"he_latitude_deg\":5,\"he_longitude_deg\":6,\"he_elevation_ft\":7,\"he_heading_degT\":8,\"he_displaced_threshold_ft\":null}]"
        );
    }

    #[test]
    fn writes_the_key_of_a_runway_the_way_the_original_writes_it() {
        assert_eq!(make_key("kjfk", "22R", "04L"), "KJFK|04L|22R");
        assert_eq!(make_key("KJFK", "04L", "22R"), "KJFK|04L|22R");
    }
}
