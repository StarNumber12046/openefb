//! The minimum usable altitudes of the grid of the route manual.
//!
//! The original connector answers the cells of the minimum usable altitudes
//! of the grid that the viewport of the map holds. The cells come from the
//! archive of the route manual, which holds the table `gridmora`.
//!
//! The port reads the same table from the archive of the route manual, and it
//! falls back to the file of the tree of the frontend, like the original. When
//! neither holds the table, the port answers that the data is not available,
//! like the original answers when the file is missing.
//!
//! The source is the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`: the route at the line 40701
//! and the reading of the table at the line 40824.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::Value;

use super::app_archive::ArchiveLookup;
use super::AppState;

/// The name of the archive of the route manual.
const ROUTE_MANUAL: &str = "routemanual";

/// The entry of the archive of the route manual that holds the table.
const GRID_MORA_ENTRY: &str = "json/gridmora.json";

/// The most degrees of longitude that the viewport may hold.
const MAXIMUM_WIDTH: f64 = 720.0;

/// A cell of the grid of the minimum usable altitudes.
#[derive(Debug, Clone)]
struct GridMoraCell {
    id: String,
    west: f64,
    south: f64,
    mora_feet: i64,
    mora_main: String,
    mora_sup: String,
}

/// The cache of the cells of the grid.
pub(crate) struct GridMoraStore {
    cells: std::sync::RwLock<Option<Vec<GridMoraCell>>>,
}

impl GridMoraStore {
    /// Builds the cache of the cells.
    pub(crate) fn new() -> Self {
        Self {
            cells: std::sync::RwLock::new(None),
        }
    }

    /// Forgets the cells of the grid, so that the next request reads them
    /// again.
    pub(crate) fn invalidate(&self) {
        if let Ok(mut cells) = self.cells.write() {
            *cells = None;
        }
    }

    /// The cells of the grid, read once and kept.
    fn cells(&self) -> Option<Vec<GridMoraCell>> {
        if let Ok(cells) = self.cells.read() {
            if let Some(cells) = cells.as_ref() {
                return Some(cells.clone());
            }
        }
        None
    }

    /// Keeps the cells of the grid.
    fn keep(&self, cells: Vec<GridMoraCell>) {
        if let Ok(mut current) = self.cells.write() {
            *current = Some(cells);
        }
    }

    /// The memory that the cells of the grid use.
    ///
    /// The original publishes the same numbers in the section of the cells of
    /// the grid of its diagnostics of the memory.
    pub(crate) fn diagnostics(&self) -> GridMoraDiagnostics {
        let loaded = self
            .cells
            .read()
            .ok()
            .and_then(|cells| cells.as_ref().map(|cells| cells.len()))
            .unwrap_or_default();
        GridMoraDiagnostics {
            loaded: self
                .cells
                .read()
                .ok()
                .is_some_and(|cells| cells.as_ref().is_some()),
            cell_count: loaded,
        }
    }
}

/// The memory that the cells of the grid use.
///
/// The original publishes the same numbers in the section of the cells of the
/// grid of its diagnostics of the memory.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct GridMoraDiagnostics {
    /// Whether the cells were loaded.
    pub loaded: bool,
    /// The number of the cells.
    pub cell_count: usize,
}

/// Answers `GET /efbx/routemanual/grid-mora`.
///
/// The original answers the cells of the minimum usable altitudes that the
/// viewport of the map holds, both as polygons and as labels.
pub(crate) async fn viewport(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/routemanual/grid-mora");
    }

    let query = request.uri().query().unwrap_or_default();
    let Some((west, south, east, north)) = read_bounds(query) else {
        return failure(
            StatusCode::BAD_REQUEST,
            "west, south, east and north are required",
        );
    };

    let cells = match state.grid_mora.cells() {
        Some(cells) => cells,
        None => match load_cells(&state).await {
            Ok(cells) => {
                state.grid_mora.keep(cells.clone());
                cells
            }
            Err(GridMoraError::Missing) => {
                return failure(StatusCode::NOT_FOUND, "Grid MORA data is unavailable");
            }
            Err(GridMoraError::Invalid(error)) => {
                tracing::warn!(%error, "the table of the grid of the altitudes is invalid");
                return failure(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Grid MORA viewport failed",
                );
            }
        },
    };

    let mut polygon_features: Vec<Value> = Vec::new();
    let mut label_features: Vec<Value> = Vec::new();
    for cell in &cells {
        let cell_east = cell.west + 1.0;
        let cell_north = cell.south + 1.0;
        if cell_north < south || cell.south > north || !intersects(cell.west, cell_east, west, east)
        {
            continue;
        }
        let properties = serde_json::json!({
            "id": cell.id,
            "moraFeet": cell.mora_feet,
            "moraMain": cell.mora_main,
            "moraSup": cell.mora_sup,
        });
        polygon_features.push(serde_json::json!({
            "type": "Feature",
            "properties": properties,
            "geometry": {
                "type": "Polygon",
                "coordinates": [[
                    [cell.west, cell.south],
                    [cell_east, cell.south],
                    [cell_east, cell_north],
                    [cell.west, cell_north],
                    [cell.west, cell.south],
                ]],
            },
        }));
        label_features.push(serde_json::json!({
            "type": "Feature",
            "properties": properties,
            "geometry": {
                "type": "Point",
                "coordinates": [cell.west + 0.5, cell.south + 0.5],
            },
        }));
    }

    let count = polygon_features.len();
    let body = serde_json::json!({
        "cells": {
            "type": "FeatureCollection",
            "features": polygon_features,
        },
        "labels": {
            "type": "FeatureCollection",
            "features": label_features,
        },
        "count": count,
    });
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    response
}

/// The failure of the reading of the table.
#[derive(Debug)]
enum GridMoraError {
    /// The table is not there.
    Missing,
    /// The table is there, but it does not hold the data.
    Invalid(String),
}

/// Reads the cells of the grid.
///
/// The original reads the table from the archive of the route manual, and it
/// falls back to the file of the tree of the frontend.
async fn load_cells(state: &AppState) -> Result<Vec<GridMoraCell>, GridMoraError> {
    if let Ok(ArchiveLookup::Found(bytes)) =
        state.archives.lookup(ROUTE_MANUAL, GRID_MORA_ENTRY).await
    {
        return parse_table(&bytes);
    }
    if let Some(frontend_root) = state.frontend_root.as_ref() {
        let path = frontend_root
            .join(ROUTE_MANUAL)
            .join("json")
            .join("gridmora.json");
        if path.is_file() {
            let bytes = tokio::fs::read(&path)
                .await
                .map_err(|error| GridMoraError::Invalid(error.to_string()))?;
            return parse_table(&bytes);
        }
    }
    Err(GridMoraError::Missing)
}

/// Reads the table of the cells of the grid.
fn parse_table(bytes: &[u8]) -> Result<Vec<GridMoraCell>, GridMoraError> {
    let document: Value =
        serde_json::from_slice(bytes).map_err(|error| GridMoraError::Invalid(error.to_string()))?;
    let rows = document
        .as_array()
        .ok_or_else(|| GridMoraError::Invalid("the table is not a list".to_owned()))?
        .iter()
        .find(|entry| {
            entry
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|value| value.eq_ignore_ascii_case("table"))
                && entry
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|value| value.eq_ignore_ascii_case("gridmora"))
        })
        .and_then(|entry| entry.get("data"))
        .and_then(Value::as_array)
        .ok_or_else(|| GridMoraError::Invalid("the table is missing".to_owned()))?;

    let mut cells: Vec<GridMoraCell> = Vec::with_capacity(rows.len() * 30);
    for row in rows {
        let Some(south) = row
            .get("Latitude")
            .and_then(Value::as_str)
            .and_then(parse_coordinate)
        else {
            continue;
        };
        let Some(west_start) = row
            .get("Longitude")
            .and_then(Value::as_str)
            .and_then(parse_coordinate)
        else {
            continue;
        };
        let id = row
            .get("IdNum")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        for index in 1..=30 {
            let Some(feet) = row
                .get(format!("alt{index}"))
                .and_then(Value::as_str)
                .and_then(|value| value.trim().parse::<i64>().ok())
            else {
                continue;
            };
            if feet <= 0 {
                continue;
            }
            let label = format!(
                "{}",
                super::sim_state::round_to_even(feet as f64 / 100.0, 0)
            );
            let mora_main = if label.chars().count() <= 1 {
                label.clone()
            } else {
                label[..label.len() - 1].to_owned()
            };
            let mora_sup = if label.chars().count() <= 1 {
                String::new()
            } else {
                label[label.len() - 1..].to_owned()
            };
            cells.push(GridMoraCell {
                id: format!("{id}-alt{index}"),
                west: west_start + index as f64 - 1.0,
                south,
                mora_feet: feet,
                mora_main,
                mora_sup,
            });
        }
    }
    Ok(cells)
}

/// Reads a coordinate of the table, like the original reads it.
///
/// The original reads the hemisphere and the degrees, the minutes and the
/// seconds of a coordinate, which the table holds with a dash between them.
fn parse_coordinate(value: &str) -> Option<f64> {
    let value = value.trim();
    if value.len() < 2 {
        return None;
    }
    let parts: Vec<&str> = value[1..].split('-').collect();
    let degrees: f64 = parts.first()?.parse().ok()?;
    let minutes: f64 = parts
        .get(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0.0);
    let seconds: f64 = parts
        .get(2)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0.0);
    let mut coordinate = degrees + minutes / 60.0 + seconds / 3600.0;
    let hemisphere = value.chars().next()?.to_ascii_uppercase();
    if hemisphere == 'S' || hemisphere == 'W' {
        coordinate *= -1.0;
    }
    match hemisphere {
        'E' | 'N' | 'S' | 'W' => Some(coordinate),
        _ => None,
    }
}

/// Reads the bounds of the viewport.
///
/// The original reads the four bounds of the query and refuses the viewport
/// when they do not hold, when the east is not east of the west or when the
/// north is not north of the south.
fn read_bounds(query: &str) -> Option<(f64, f64, f64, f64)> {
    let west = number_parameter(query, "west")?;
    let south = number_parameter(query, "south")?;
    let east = number_parameter(query, "east")?;
    let north = number_parameter(query, "north")?;
    if !west.is_finite() || !south.is_finite() || !east.is_finite() || !north.is_finite() {
        return None;
    }
    if east <= west || north <= south {
        return None;
    }
    let south = south.max(-90.0);
    let north = north.min(90.0);
    if south >= north || east - west > MAXIMUM_WIDTH {
        return None;
    }
    Some((west, south, east, north))
}

/// Whether a cell of the grid meets the viewport of the map.
fn intersects(cell_west: f64, cell_east: f64, viewport_west: f64, viewport_east: f64) -> bool {
    if viewport_east - viewport_west >= 360.0 {
        return true;
    }
    for shift in -1..=1 {
        let shifted_west = cell_west + shift as f64 * 360.0;
        if shifted_west <= viewport_east && shifted_west + (cell_east - cell_west) >= viewport_west
        {
            return true;
        }
    }
    false
}

/// The number of a parameter of a query.
fn number_parameter(query: &str, name: &str) -> Option<f64> {
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key.eq_ignore_ascii_case(name) {
            return super::percent_decode(value).trim().parse::<f64>().ok();
        }
    }
    None
}

/// A JSON response of the route.
fn failure(status: StatusCode, message: &str) -> Response {
    let body = serde_json::to_vec(&serde_json::json!({ "error": message }))
        .unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::{intersects, parse_coordinate, parse_table, read_bounds};

    #[test]
    fn reads_a_coordinate_of_the_table() {
        assert!((parse_coordinate("N52-18-30").unwrap() - 52.308_333).abs() < 1e-6);
        assert!((parse_coordinate("W001-30-00").unwrap() + 1.5).abs() < 1e-6);
        assert!(parse_coordinate("X52-18-30").is_none());
    }

    #[test]
    fn reads_the_bounds_of_the_viewport() {
        assert!(read_bounds("west=1&south=2&east=3&north=4").is_some());
        assert!(read_bounds("west=3&south=2&east=1&north=4").is_none());
        assert!(read_bounds("west=1&south=2&east=3").is_none());
    }

    #[test]
    fn meets_the_viewport() {
        assert!(intersects(0.0, 1.0, 0.5, 2.5));
        assert!(!intersects(10.0, 11.0, 0.5, 2.5));
        // The cell of -1..0 lies east of the meridian and the viewport of
        // -179..-178 lies west of it, so they do not meet.
        assert!(!intersects(-1.0, 0.0, -179.0, -178.0));
        // The cell of 359..360 is the cell of -1..0 of the other side of the
        // meridian, and it meets the viewport of -1..0.
        assert!(intersects(359.0, 360.0, -1.0, 0.0));
    }

    #[test]
    fn reads_the_table_of_the_cells() {
        let table = serde_json::json!([
            {
                "type": "table",
                "name": "gridmora",
                "data": [
                    { "IdNum": "42", "Latitude": "N52-00-00", "Longitude": "W001-00-00", "alt1": "2300", "alt2": "0" },
                ],
            },
        ]);
        let cells = parse_table(table.to_string().as_bytes()).expect("the table");
        assert_eq!(cells.len(), 1);
        assert_eq!(cells[0].id, "42-alt1");
        assert_eq!(cells[0].mora_feet, 2300);
        // The label of the original is the number of the hundreds of feet, and
        // it splits the label into the main part and the part above it.
        assert_eq!(cells[0].mora_main, "2");
        assert_eq!(cells[0].mora_sup, "3");
        assert!((cells[0].west + 1.0).abs() < 1e-9);
    }
}
