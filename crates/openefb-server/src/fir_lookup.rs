//! The lookup of the flight information region of a position.
//!
//! `GET /efbx/fir/lookup` names the flight information region that covers a
//! position of the earth. The original loads the boundaries of the regions
//! and the names of the regions out of the resources of its own assembly
//! `efbX.FIR`, groups the polygons of the small regions into the major
//! regions, and then names the major region with the smallest area that
//! covers the position.
//!
//! The port ships the same two resources in
//! `crates/openefb-server/resources/` and reads them the same way.

use std::sync::Mutex;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{json, Value};

use super::AppState;

/// The boundaries of the flight information regions.
const FIR_BOUNDARIES: &str = include_str!("../resources/fir_boundaries.geojson");

/// The names of the flight information regions.
const FIR_NAMES: &str = include_str!("../resources/fir_names.csv");

/// The parents of the Australian regions.
///
/// The original names the parent of every Australian region in a table of
/// its own, because the boundaries of the Australian regions carry the
/// identifiers of the divisions and not the identifiers of the major
/// regions.
const AUSTRALIAN_PARENTS: &[(&str, &str)] = &[
    ("YARA", "YBBB"),
    ("YARL", "YBBB"),
    ("YASH", "YBBB"),
    ("YASP", "YMMM"),
    ("YASW", "YMMM"),
    ("YAUG", "YMMM"),
    ("YBAR", "YBBB"),
    ("YBIK", "YMMM"),
    ("YBKE", "YMMM"),
    ("YBLA", "YMMM"),
    ("YBUR", "YBBB"),
    ("YCNK", "YBBB"),
    ("YCOL", "YBBB"),
    ("YCVN", "YBBB"),
    ("YDAL", "YMMM"),
    ("YDEN", "YBBB"),
    ("YDOS", "YBBB"),
    ("YELW", "YMMM"),
    ("YESP", "YMMM"),
    ("YFLD", "YBBB"),
    ("YFOR", "YMMM"),
    ("YGAH", "YBBB"),
    ("YGEL", "YMMM"),
    ("YGOL", "YBBB"),
    ("YGTH", "YMMM"),
    ("YGUN", "YMMM"),
    ("YGVE", "YMMM"),
    ("YHUO", "YMMM"),
    ("YHWE", "YBBB"),
    ("YHYD", "YMMM"),
    ("YIND", "YMMM"),
    ("YINE", "YMMM"),
    ("YINL", "YBBB"),
    ("YINS", "YMMM"),
    ("YISA", "YBBB"),
    ("YJAR", "YMMM"),
    ("YKAT", "YMMM"),
    ("YKEN", "YBBB"),
    ("YKIY", "YBBB"),
    ("YKPL", "YBBB"),
    ("YLEA", "YMMM"),
    ("YLEO", "YMMM"),
    ("YLIG", "YBBB"),
    ("YMEK", "YMMM"),
    ("YMLD", "YBBB"),
    ("YMNN", "YBBB"),
    ("YMOR", "YBBB"),
    ("YMTK", "YMMM"),
    ("YMUN", "YMMM"),
    ("YMZI", "YMMM"),
    ("YNEW", "YMMM"),
    ("YNSA", "YBBB"),
    ("YOCN", "YBBB"),
    ("YOLW", "YMMM"),
    ("YOXL", "YMMM"),
    ("YPAR", "YMMM"),
    ("YPIY", "YMMM"),
    ("YPOT", "YMMM"),
    ("YRYS", "YBBB"),
    ("YSCR", "YMMM"),
    ("YSDY", "YBBB"),
    ("YSNO", "YMMM"),
    ("YSTR", "YBBB"),
    ("YSWY", "YBBB"),
    ("YTBD", "YMMM"),
    ("YTBP", "YMMM"),
    ("YTRS", "YBBB"),
    ("YTRT", "YMMM"),
    ("YTSN", "YBBB"),
    ("YWAR", "YMMM"),
    ("YWEG", "YBBB"),
    ("YWIL", "YBBB"),
    ("YWOL", "YMMM"),
    ("YWON", "YMMM"),
    ("YWRA", "YMMM"),
    ("YYWE", "YMMM"),
];

/// A point of a boundary.
type Point = (f64, f64);

/// A ring of a boundary.
type Ring = Vec<Point>;

/// A polygon of a boundary.
type Polygon = Vec<Ring>;

/// One major flight information region.
struct FirItem {
    /// The identifier of the region.
    icao: String,
    /// The name of the region.
    name: String,
    /// The polygons of the region.
    polygons: Vec<Polygon>,
}

/// The lookup of the flight information regions.
///
/// The original keeps the regions in a static list and loads them the first
/// time that a route asks for one.
#[derive(Default)]
pub(crate) struct FirLookup {
    /// The regions, once they were loaded.
    items: Mutex<Option<Vec<FirItem>>>,
    /// The reason why the regions could not be loaded.
    error: Mutex<Option<String>>,
}

impl FirLookup {
    /// The region that covers a position.
    ///
    /// The original names the region with the smallest area that covers the
    /// position, so that a small region wins over the region of the ocean
    /// around it.
    pub(crate) fn find(
        &self,
        latitude: f64,
        longitude: f64,
    ) -> Result<Option<(String, String)>, String> {
        let mut guard = self.items.lock().unwrap_or_else(|error| error.into_inner());
        if guard.is_none() {
            let (items, error) = load_regions();
            *guard = items;
            if let Ok(mut stored) = self.error.lock() {
                *stored = error;
            }
        }
        let Some(items) = guard.as_ref() else {
            let detail = self
                .error
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
                .unwrap_or_else(|| {
                    "The boundaries of the flight information regions are not available.".to_owned()
                });
            return Err(detail);
        };
        let mut best: Option<&FirItem> = None;
        let mut best_area = f64::MAX;
        for item in items {
            for polygon in &item.polygons {
                if !is_point_inside_polygon(longitude, latitude, polygon) {
                    continue;
                }
                let area = polygon_area(polygon, longitude);
                if area < best_area {
                    best = Some(item);
                    best_area = area;
                }
            }
        }
        Ok(best.map(|item| (item.icao.clone(), item.name.clone())))
    }

    /// The memory that the regions use.
    ///
    /// The original publishes the same numbers in the section of the regions
    /// of its diagnostics of the memory.
    pub(crate) fn diagnostics(&self) -> FirDiagnostics {
        let guard = self.items.lock().unwrap_or_else(|error| error.into_inner());
        let Some(items) = guard.as_ref() else {
            return FirDiagnostics::default();
        };
        let mut polygon_count = 0_usize;
        let mut coordinate_count = 0_u64;
        for item in items {
            polygon_count += item.polygons.len();
            for polygon in &item.polygons {
                for ring in polygon {
                    coordinate_count += ring.len() as u64;
                }
            }
        }
        FirDiagnostics {
            loaded: true,
            fir_count: items.len(),
            fir_polygon_count: polygon_count,
            coordinate_count,
        }
    }
}

/// The memory that the regions of the flight information use.
///
/// The original publishes the same numbers in the section of the regions of
/// its diagnostics of the memory.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FirDiagnostics {
    /// Whether the regions were loaded.
    pub loaded: bool,
    /// The number of the regions.
    pub fir_count: usize,
    /// The number of the polygons of the regions.
    pub fir_polygon_count: usize,
    /// The number of the points of the polygons.
    pub coordinate_count: u64,
}

/// Loads the regions of the boundaries and of the names.
///
/// The original refuses the names when they do not carry the parents of the
/// Australian regions, and it refuses the boundaries when they do not name a
/// single major region.
fn load_regions() -> (Option<Vec<FirItem>>, Option<String>) {
    let names = read_names();
    for parent in ["YBBB", "YMMM"] {
        if !names.contains_key(parent) {
            return (
                None,
                Some(format!(
                    "FIR_Names.csv is missing Australian parent FIR {parent}."
                )),
            );
        }
    }

    let boundaries: FeatureCollection = match serde_json::from_str(FIR_BOUNDARIES) {
        Ok(boundaries) => boundaries,
        Err(error) => return (None, Some(error.to_string())),
    };

    let mut grouped: Vec<FirItem> = Vec::new();
    for feature in boundaries.features {
        let source_icao = feature.properties.id.trim().to_ascii_uppercase();
        if source_icao.is_empty() {
            continue;
        }
        let Some(parent_icao) = resolve_major_icao(&source_icao, &names) else {
            continue;
        };
        let Some(parent_name) = names.get(&parent_icao) else {
            continue;
        };
        let polygons = feature.geometry.polygons();
        if polygons.is_empty() {
            continue;
        }
        match grouped.iter_mut().find(|item| item.icao == parent_icao) {
            Some(item) => item.polygons.extend(polygons),
            None => grouped.push(FirItem {
                icao: parent_icao,
                name: parent_name.clone(),
                polygons,
            }),
        }
    }

    if grouped.is_empty() {
        return (
            None,
            Some("No source polygons could be assigned to named major FIRs.".to_owned()),
        );
    }
    (Some(grouped), None)
}

/// Reads the names of the regions.
///
/// The original reads a file of comma separated values whose first line is
/// a heading and whose other lines carry the identifier and the name of a
/// region.
fn read_names() -> std::collections::HashMap<String, String> {
    let mut names = std::collections::HashMap::new();
    for line in FIR_NAMES.lines().skip(1) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((icao, name)) = line.split_once(',') else {
            continue;
        };
        let icao = icao.trim().trim_matches('"').to_ascii_uppercase();
        let name = name.trim().trim_matches('"').to_owned();
        if !icao.is_empty() && !name.is_empty() {
            names.insert(icao, name);
        }
    }
    names
}

/// The major region that holds a region of the boundaries.
///
/// The original names the parent of the Australian regions out of a table of
/// its own, keeps the region when the names know it, keeps the first part of
/// the identifier when the names know it, and keeps the only region of four
/// characters that begins with the first three characters of the identifier
/// when there is exactly one.
fn resolve_major_icao(
    source_icao: &str,
    names: &std::collections::HashMap<String, String>,
) -> Option<String> {
    if let Some((_, parent)) = AUSTRALIAN_PARENTS
        .iter()
        .find(|(child, _)| child.eq_ignore_ascii_case(source_icao))
    {
        return Some((*parent).to_owned());
    }
    if names.contains_key(source_icao) {
        return Some(source_icao.to_owned());
    }
    let base = source_icao.split('-').next().unwrap_or_default();
    if names.contains_key(base) {
        return Some(base.to_owned());
    }
    if base.len() < 3 {
        return None;
    }
    let prefix = &base[..3];
    let mut unique: Option<&String> = None;
    for named in names.keys() {
        if named.len() == 4 && named.starts_with(prefix) {
            if unique.is_some() {
                return None;
            }
            unique = Some(named);
        }
    }
    unique.cloned()
}

/// The boundaries of the regions.
#[derive(Deserialize)]
struct FeatureCollection {
    /// The regions of the collection.
    features: Vec<Feature>,
}

/// One region of the boundaries.
#[derive(Deserialize)]
struct Feature {
    /// The properties of the region.
    properties: Properties,
    /// The geometry of the region.
    geometry: Geometry,
}

/// The properties of a region.
#[derive(Deserialize)]
struct Properties {
    /// The identifier of the region.
    #[serde(default)]
    id: String,
}

/// The geometry of a region.
#[derive(Deserialize)]
struct Geometry {
    /// The kind of the geometry.
    #[serde(rename = "type", default)]
    kind: String,
    /// The points of the geometry.
    #[serde(default)]
    coordinates: Value,
}

impl Geometry {
    /// The polygons of the geometry.
    ///
    /// The original reads the rings of a polygon and the polygons of a
    /// collection of polygons, and it keeps only the rings of at least three
    /// points.
    fn polygons(&self) -> Vec<Polygon> {
        let mut polygons = Vec::new();
        if self.kind.eq_ignore_ascii_case("Polygon") {
            let polygon = read_polygon(&self.coordinates);
            if !polygon.is_empty() {
                polygons.push(polygon);
            }
        } else if self.kind.eq_ignore_ascii_case("MultiPolygon") {
            let Some(items) = self.coordinates.as_array() else {
                return polygons;
            };
            for item in items {
                let polygon = read_polygon(item);
                if !polygon.is_empty() {
                    polygons.push(polygon);
                }
            }
        }
        polygons
    }
}

/// Reads the rings of a polygon.
fn read_polygon(value: &Value) -> Polygon {
    let mut polygon = Polygon::new();
    let Some(rings) = value.as_array() else {
        return polygon;
    };
    for positions in rings {
        let Some(positions) = positions.as_array() else {
            continue;
        };
        let mut ring = Ring::new();
        for position in positions {
            let Some(position) = position.as_array() else {
                continue;
            };
            if position.len() < 2 {
                continue;
            }
            let (Some(longitude), Some(latitude)) = (position[0].as_f64(), position[1].as_f64())
            else {
                continue;
            };
            if !longitude.is_finite() || !latitude.is_finite() {
                continue;
            }
            ring.push((longitude, latitude));
        }
        if ring.len() >= 3 {
            polygon.push(ring);
        }
    }
    polygon
}

/// Brings a longitude near another one.
///
/// The original moves the longitude over the border of the date line towards
/// the longitude of the position, so that a region that crosses the border
/// still covers the position.
fn normalize_longitude_near(longitude: f64, reference: f64) -> f64 {
    let mut longitude = longitude;
    while longitude - reference > 180.0 {
        longitude -= 360.0;
    }
    while longitude - reference < -180.0 {
        longitude += 360.0;
    }
    longitude
}

/// Whether a position lies in a ring.
///
/// The original counts the crossings of a ray that leaves the position
/// towards the east.
fn is_point_inside_ring(longitude: f64, latitude: f64, ring: &Ring) -> bool {
    let mut inside = false;
    let mut index = 0usize;
    let mut previous = ring.len().saturating_sub(1);
    while index < ring.len() {
        let xi = normalize_longitude_near(ring[index].0, longitude);
        let yi = ring[index].1;
        let xj = normalize_longitude_near(ring[previous].0, longitude);
        let yj = ring[previous].1;
        if (yi > latitude) != (yj > latitude)
            && longitude < (xj - xi) * (latitude - yi) / (yj - yi) + xi
        {
            inside = !inside;
        }
        previous = index;
        index += 1;
    }
    inside
}

/// Whether a position lies in a polygon.
///
/// The original keeps the position when it lies in the outer ring of the
/// polygon and in none of its holes.
fn is_point_inside_polygon(longitude: f64, latitude: f64, polygon: &Polygon) -> bool {
    let Some(outer) = polygon.first() else {
        return false;
    };
    if !is_point_inside_ring(longitude, latitude, outer) {
        return false;
    }
    !polygon
        .iter()
        .skip(1)
        .any(|ring| is_point_inside_ring(longitude, latitude, ring))
}

/// The area of a polygon.
///
/// The original computes the area of the outer ring and takes the area of
/// every hole out of it.
fn polygon_area(polygon: &Polygon, reference_longitude: f64) -> f64 {
    let Some(outer) = polygon.first() else {
        return f64::MAX;
    };
    let mut area = ring_area(outer, reference_longitude);
    for ring in polygon.iter().skip(1) {
        area -= ring_area(ring, reference_longitude);
    }
    area.max(0.0)
}

/// The area of a ring.
fn ring_area(ring: &Ring, reference_longitude: f64) -> f64 {
    let mut area = 0.0;
    let mut index = 0usize;
    let mut previous = ring.len().saturating_sub(1);
    while index < ring.len() {
        let xi = normalize_longitude_near(ring[index].0, reference_longitude);
        let xj = normalize_longitude_near(ring[previous].0, reference_longitude);
        area += xj * ring[index].1 - xi * ring[previous].1;
        previous = index;
        index += 1;
    }
    (area / 2.0).abs()
}

/// Answers `GET /efbx/fir/lookup`.
///
/// The original names the major flight information region that covers the
/// position of the query.
pub(crate) async fn lookup(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/fir/lookup");
    }

    let query = request.uri().query().unwrap_or_default();
    let latitude = query_parameter(query, "lat");
    let longitude = query_parameter(query, "lon");
    let (Ok(latitude), Ok(longitude)) = (parse_coordinate(latitude), parse_coordinate(longitude))
    else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_coordinates",
            }),
        );
    };
    if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_coordinates",
            }),
        );
    }

    let match_found = match state.fir_lookup.find(latitude, longitude) {
        Ok(match_found) => match_found,
        Err(detail) => {
            return json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({
                    "success": false,
                    "error": "fir_data_not_ready",
                    "detail": detail,
                }),
            );
        }
    };
    let icao = match_found
        .as_ref()
        .map(|(icao, _)| icao.clone())
        .unwrap_or_default();
    let name = match_found
        .as_ref()
        .map(|(_, name)| name.clone())
        .unwrap_or_default();
    let display_name = if match_found.is_some() {
        format!("{icao} | {name}")
    } else {
        String::new()
    };

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "found": match_found.is_some(),
            "icao": icao,
            "name": name,
            "displayName": display_name,
        }),
    )
}

/// The value of a parameter of a query.
fn query_parameter(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key.eq_ignore_ascii_case(name) {
            return Some(super::percent_decode(value));
        }
    }
    None
}

/// Reads a coordinate of the query.
///
/// The original reads the coordinates with the culture of the invariant
/// language.
fn parse_coordinate(value: Option<String>) -> Result<f64, ()> {
    let value = value.ok_or(())?;
    let value = value.trim();
    let value = value
        .strip_prefix('+')
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_owned());
    let parsed: f64 = value.parse().map_err(|_| ())?;
    if parsed.is_finite() {
        Ok(parsed)
    } else {
        Err(())
    }
}

/// A JSON response of the route.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    response
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

#[cfg(test)]
mod tests {
    use super::{
        is_point_inside_polygon, load_regions, normalize_longitude_near, parse_coordinate,
        resolve_major_icao, ring_area,
    };

    #[test]
    fn loads_the_regions_of_the_boundaries() {
        let (items, error) = load_regions();
        assert!(error.is_none(), "the boundaries load: {error:?}");
        let items = items.expect("the regions");
        assert!(items.len() > 20, "the regions: {}", items.len());
        let item = items
            .iter()
            .find(|item| item.icao == "EDMM")
            .expect("the region of Munich");
        assert_eq!(item.name, "Munich FIR");
    }

    #[test]
    fn names_the_parent_of_the_australian_regions() {
        let names = super::read_names();
        assert_eq!(resolve_major_icao("YARA", &names), Some("YBBB".to_owned()));
        assert_eq!(resolve_major_icao("YASP", &names), Some("YMMM".to_owned()));
    }

    #[test]
    fn names_the_region_that_knows_the_identifier() {
        let names = super::read_names();
        assert_eq!(resolve_major_icao("EDMM", &names), Some("EDMM".to_owned()));
        assert_eq!(
            resolve_major_icao("EDMM-N", &names),
            Some("EDMM".to_owned())
        );
    }

    #[test]
    fn knows_that_a_position_lies_in_a_polygon() {
        let polygon = vec![vec![(0.0, 0.0), (0.0, 10.0), (10.0, 10.0), (10.0, 0.0)]];
        assert!(is_point_inside_polygon(5.0, 5.0, &polygon));
        assert!(!is_point_inside_polygon(15.0, 5.0, &polygon));
        assert!(ring_area(&polygon[0], 5.0) > 90.0);
    }

    #[test]
    fn brings_a_longitude_over_the_date_line() {
        // The original moves the longitude over the border of the date line
        // towards the longitude of the position.
        assert_eq!(normalize_longitude_near(179.0, -179.0), -181.0);
        assert_eq!(normalize_longitude_near(-179.0, 179.0), 181.0);
        assert!((normalize_longitude_near(-170.0, 170.0) - 190.0).abs() < 1e-9);
    }

    #[test]
    fn refuses_a_coordinate_that_is_not_a_number() {
        assert!(parse_coordinate(Some("48.1".to_owned())).is_ok());
        assert!(parse_coordinate(Some("north".to_owned())).is_err());
        assert!(parse_coordinate(None).is_err());
    }
}
