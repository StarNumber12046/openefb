//! The visited countries of the logbook.
//!
//! The original connector answers two routes with the countries that the
//! flights of the logbook visited. The first route answers a summary of the
//! countries, the second route answers the same summary with the boundaries
//! of the countries, the boundaries of the states of the United States and
//! the airports of the flights.
//!
//! The original resolves the country of a flight with the airport lookup of
//! OurAirports and falls back to the boundaries of the countries when the
//! lookup does not know the airport. The boundaries are the public dataset
//! of Natural Earth that the original embeds in its assembly, the port keeps
//! them in `resources/country_boundaries.json.gz`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
use std::sync::{Mutex, OnceLock};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::airports::AirportLookupItem;
use super::logbook::LogbookEntry;
use super::AppState;

/// The compressed boundaries of the countries.
///
/// The original embeds the same document in the resource
/// `efbX.CountryBoundaries` of its assembly.
const COUNTRY_BOUNDARIES: &[u8] = include_bytes!("../resources/country_boundaries.json.gz");

/// The boundaries of the states of the United States.
///
/// The original embeds the same document in the resource
/// `efbX.UsStateBoundaries` of its assembly.
const US_STATE_BOUNDARIES: &[u8] = include_bytes!("../resources/us_state_boundaries.json");

/// The English names of the countries.
///
/// The original reads them from the region information of the runtime. The
/// port keeps the names that the runtime of the original answers.
const COUNTRY_NAMES: &str = include_str!("../resources/country_names.tsv");

/// The source of the summary of the original.
const SOURCE: &str = "saved_logbook_departures_and_arrivals";

/// A ring of the boundary of a country.
#[derive(Debug)]
struct Ring {
    /// The longitudes of the points of the ring.
    x: Vec<f64>,
    /// The latitudes of the points of the ring.
    y: Vec<f64>,
    /// The smallest longitude of the ring.
    min_x: f64,
    /// The largest longitude of the ring.
    max_x: f64,
    /// The smallest latitude of the ring.
    min_y: f64,
    /// The largest latitude of the ring.
    max_y: f64,
}

impl Ring {
    /// Whether a point lies inside the ring, on its edge or outside of it.
    ///
    /// The original answers `0` for a point outside of the ring, `1` for a
    /// point inside of it and `2` for a point on its edge.
    fn locate(&self, latitude: f64, longitude: f64) -> i32 {
        let x = normalize_longitude_near(longitude, (self.min_x + self.max_x) / 2.0);
        if x < self.min_x - 1e-9
            || x > self.max_x + 1e-9
            || latitude < self.min_y - 1e-9
            || latitude > self.max_y + 1e-9
        {
            return 0;
        }

        let mut inside = false;
        let mut index = 0usize;
        let mut previous = self.x.len().saturating_sub(1);
        while index < self.x.len() {
            let dx = self.x[index] - self.x[previous];
            let dy = self.y[index] - self.y[previous];
            let edge = (x - self.x[previous]) * dy - (latitude - self.y[previous]) * dx;
            if edge.abs() <= 1e-9 * (1.0f64).max(dx.abs() + dy.abs())
                && x >= self.x[index].min(self.x[previous]) - 1e-9
                && x <= self.x[index].max(self.x[previous]) + 1e-9
                && latitude >= self.y[index].min(self.y[previous]) - 1e-9
                && latitude <= self.y[index].max(self.y[previous]) + 1e-9
            {
                return 2;
            }
            if (self.y[index] > latitude) != (self.y[previous] > latitude)
                && x < (self.x[previous] - self.x[index]) * (latitude - self.y[index])
                    / (self.y[previous] - self.y[index])
                    + self.x[index]
            {
                inside = !inside;
            }
            previous = index;
            index += 1;
        }

        if inside {
            1
        } else {
            0
        }
    }
}

/// The boundary of a country.
#[derive(Debug)]
struct Polygon {
    /// The country of the boundary, when the dataset names it.
    iso: Option<String>,
    /// The rings of the boundary. The first ring is the outline, the other
    /// rings are the holes of the outline.
    rings: Vec<Ring>,
}

impl Polygon {
    /// Whether a point lies inside the boundary.
    fn contains(&self, latitude: f64, longitude: f64) -> bool {
        if self.rings.is_empty() || self.rings[0].locate(latitude, longitude) == 0 {
            return false;
        }
        for ring in self.rings.iter().skip(1) {
            if ring.locate(latitude, longitude) == 1 {
                return false;
            }
        }
        true
    }
}

/// The boundaries of the countries.
struct Boundaries {
    /// The boundaries of the dataset.
    polygons: Vec<Polygon>,
    /// The state of the boundaries.
    ///
    /// The original answers `ready` when the boundaries could be read,
    /// `missing` when the assembly does not hold them and `invalid` when they
    /// could not be read.
    status: &'static str,
    /// The revision of the boundaries.
    revision: String,
}

/// A location of the logbook.
#[derive(Debug, Clone, PartialEq)]
struct Location {
    /// The airport of the location.
    code: String,
    /// The latitude of the location.
    latitude: Option<f64>,
    /// The longitude of the location.
    longitude: Option<f64>,
}

/// A group of the locations of the logbook.
#[derive(Clone, Debug)]
struct LocationGroup {
    /// The airport of the group.
    code: String,
    /// The locations of the group.
    locations: Vec<Location>,
}

/// The summary of the visited countries.
struct Summary {
    /// The revision of the summary.
    revision: String,
    /// The document of the summary.
    document: Map<String, Value>,
    /// The countries of the summary.
    countries: Vec<Country>,
    /// The groups of the locations of the logbook.
    groups: Vec<LocationGroup>,
}

/// A country of the summary.
struct Country {
    /// The country of the airports.
    iso: String,
    /// The name of the country.
    name: String,
    /// The airports of the country.
    airports: Vec<String>,
}

/// The state of the visited countries.
///
/// The original keeps the boundaries, the summary and the map in the static
/// fields of its web server. The port keeps them in the state of the server.
#[derive(Default)]
pub(crate) struct VisitedCountriesStore {
    /// The boundaries of the countries.
    boundaries: OnceLock<Boundaries>,
    /// The summary of the visited countries.
    summary: Mutex<Option<Summary>>,
    /// The map of the visited countries.
    map: Mutex<Option<MapCache>>,
}

/// The cached map of the visited countries.
struct MapCache {
    /// The revision of the map.
    revision: String,
    /// The document of the map.
    document: Vec<u8>,
    /// The compressed document of the map.
    compressed: Vec<u8>,
}

impl VisitedCountriesStore {
    /// The boundaries of the countries.
    fn boundaries(&self) -> &Boundaries {
        self.boundaries.get_or_init(load_boundaries)
    }
}

/// The response of `GET /efbx/flights/logbook/countries`.
///
/// The original answers the countries of the logbook with the revision of
/// the answer in the header `ETag` and answers `304` when the frontend
/// already holds that revision.
pub(crate) async fn countries(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    query: Option<&str>,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/flights/logbook/countries");
    }

    match build_summary(&state) {
        Ok(summary) => {
            let revision = summary.revision.clone();
            let document = serde_json::to_string_pretty(&Value::Object(summary.document))
                .unwrap_or_else(|_| "{}".to_owned());
            answered(
                &revision,
                document.into_bytes(),
                Vec::new(),
                &headers,
                query,
                false,
                false,
            )
        }
        Err(error) => {
            tracing::warn!(%error, "the visited countries are unavailable");
            unavailable()
        }
    }
}

/// The response of `GET /efbx/flights/logbook/countries/map`.
///
/// The route answers the summary of the countries with the boundaries of the
/// countries, the boundaries of the states of the United States and the
/// airports of the flights.
pub(crate) async fn countries_map(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    query: Option<&str>,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/flights/logbook/countries/map");
    }

    match build_map(&state) {
        Ok((revision, document, compressed)) => answered(
            &revision,
            document,
            compressed,
            &headers,
            query,
            accepts_gzip(&headers),
            true,
        ),
        Err(error) => {
            tracing::warn!(%error, "the map of the visited countries is unavailable");
            unavailable()
        }
    }
}

/// The answer of the routes.
fn answered(
    revision: &str,
    document: Vec<u8>,
    compressed: Vec<u8>,
    headers: &HeaderMap,
    query: Option<&str>,
    gzip: bool,
    vary: bool,
) -> Response {
    let etag = format!("\"{revision}\"");
    let body = if gzip && !compressed.is_empty() {
        compressed
    } else {
        document
    };
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    if let Ok(value) = HeaderValue::from_str(&etag) {
        response.headers_mut().insert(header::ETAG, value);
    }
    if gzip {
        response
            .headers_mut()
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    if vary {
        response
            .headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );

    if matches_etag(headers, &etag) || query_parameter(query, "revision") == revision {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-cache"),
        );
        if let Ok(value) = HeaderValue::from_str(&etag) {
            response.headers_mut().insert(header::ETAG, value);
        }
        if gzip {
            response
                .headers_mut()
                .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        }
        if vary {
            response
                .headers_mut()
                .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        }
        return response;
    }

    response
}

/// The answer of the routes when the countries are unavailable.
fn unavailable() -> Response {
    let mut response = Response::new(Body::from(
        "{\"error\":\"Visited countries temporarily unavailable\"}",
    ));
    *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}

/// Whether the frontend holds the answer already.
fn matches_etag(headers: &HeaderMap, etag: &str) -> bool {
    let Some(value) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    value.split(',').any(|candidate| {
        let candidate = candidate.trim();
        let candidate = candidate.strip_prefix("W/").unwrap_or(candidate);
        candidate == "*" || candidate == etag
    })
}

/// Whether the frontend accepts the compressed answer.
fn accepts_gzip(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(',')
                .any(|candidate| candidate.trim().eq_ignore_ascii_case("gzip"))
        })
        .unwrap_or(false)
}

/// The value of a query parameter.
fn query_parameter(query: Option<&str>, name: &str) -> String {
    let Some(query) = query else {
        return String::new();
    };
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key.eq_ignore_ascii_case(name) {
            return super::percent_decode(value);
        }
    }
    String::new()
}

/// Builds the summary of the visited countries.
fn build_summary(state: &AppState) -> Result<Summary, String> {
    let Some(path) = state.logbook_path() else {
        return Err("the logbook of the account is unknown".to_owned());
    };
    let entries = state
        .logbook
        .entries(&path)
        .map_err(|error| error.to_string())?;
    let logbook_revision = state
        .logbook
        .revision(&path)
        .map_err(|error| error.to_string())?;
    let airports = state.airports.snapshot().unwrap_or_default();

    let boundaries = state.visited_countries.boundaries();
    let airport_revision = airport_revision(&airports);
    let revision = format!(
        "{logbook_revision}:{airport_revision}:{}",
        boundaries.revision
    );

    if let Ok(guard) = state.visited_countries.summary.lock() {
        if let Some(summary) = guard.as_ref() {
            if summary.revision == revision {
                return Ok(clone_summary(summary));
            }
        }
    }

    let summary = summarize(
        &entries,
        &airports,
        boundaries,
        &logbook_revision,
        &revision,
    );
    if let Ok(mut guard) = state.visited_countries.summary.lock() {
        *guard = Some(clone_summary(&summary));
    }
    Ok(summary)
}

/// Copies a summary so that it can be held by the cache.
fn clone_summary(summary: &Summary) -> Summary {
    Summary {
        revision: summary.revision.clone(),
        document: summary.document.clone(),
        countries: summary
            .countries
            .iter()
            .map(|country| Country {
                iso: country.iso.clone(),
                name: country.name.clone(),
                airports: country.airports.clone(),
            })
            .collect(),
        groups: summary.groups.clone(),
    }
}

/// The country of every airport of the lookup.
///
/// The original keeps the first airport of every identifier of the lookup and
/// holds only the airports that name a country.
fn airport_country_lookup(airports: &[AirportLookupItem]) -> HashMap<String, String> {
    let mut lookup: HashMap<String, String> = HashMap::new();
    for airport in airports {
        let Some(iso) = airport.iso_country.as_ref() else {
            continue;
        };
        if iso.trim().is_empty() {
            continue;
        }
        lookup
            .entry(airport.ident.to_uppercase())
            .or_insert_with(|| iso.clone());
    }
    lookup
}

/// The airport of every identifier of the lookup.
///
/// The original keeps the first airport of every identifier of the lookup.
fn airport_lookup(airports: &[AirportLookupItem]) -> HashMap<String, AirportLookupItem> {
    let mut lookup: HashMap<String, AirportLookupItem> = HashMap::new();
    for airport in airports {
        lookup
            .entry(airport.ident.to_uppercase())
            .or_insert_with(|| airport.clone());
    }
    lookup
}

/// Builds the summary of the visited countries.
fn summarize(
    entries: &[LogbookEntry],
    airports: &[AirportLookupItem],
    boundaries: &Boundaries,
    logbook_revision: &str,
    revision: &str,
) -> Summary {
    let locations = logbook_locations(entries);
    let airport_countries = airport_country_lookup(airports);

    let mut grouped: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut location_counts: HashMap<String, usize> = HashMap::new();
    let mut unresolved: BTreeSet<String> = BTreeSet::new();
    let mut unresolved_locations: Vec<Value> = Vec::new();
    let mut airport_lookup_matches = 0usize;
    let mut coordinate_matches = 0usize;

    let groups = group_locations(locations);
    for group in &groups {
        let mut iso: Option<String> = None;
        let mut reason = "missing_coordinates".to_owned();

        if !group.code.is_empty() {
            if let Some(known) = airport_countries.get(&group.code) {
                if known.len() == 2
                    && known
                        .chars()
                        .all(|character| character.is_ascii_uppercase())
                {
                    iso = Some(known.clone());
                    airport_lookup_matches += 1;
                }
            }
        }

        if iso.is_none() {
            let mut matches: HashSet<String> = HashSet::new();
            let mut ambiguous = false;
            for location in &group.locations {
                let (Some(latitude), Some(longitude)) = (location.latitude, location.longitude)
                else {
                    continue;
                };
                let (matched, failure) =
                    resolve_country_at_coordinate(boundaries, latitude, longitude);
                if let Some(matched) = matched {
                    matches.insert(matched);
                    continue;
                }
                if !ambiguous {
                    reason = failure.clone();
                }
                if failure == "ambiguous_boundary" || failure == "unmapped_territory" {
                    ambiguous = true;
                    reason = failure;
                }
            }
            if !ambiguous && matches.len() == 1 {
                iso = matches.into_iter().next();
                coordinate_matches += 1;
            } else if matches.len() > 1 {
                reason = "conflicting_coordinates".to_owned();
            }
        }

        let Some(iso) = iso else {
            if !group.code.is_empty() {
                unresolved.insert(group.code.clone());
            }
            unresolved_locations.push(json!({
                "airportCode": group.code,
                "reason": reason,
            }));
            continue;
        };

        let codes = grouped.entry(iso.clone()).or_default();
        if !group.code.is_empty() {
            codes.insert(group.code.clone());
        }
        *location_counts.entry(iso.clone()).or_default() += 1;
    }

    let mut countries: Vec<Country> = grouped
        .into_iter()
        .map(|(iso, codes)| Country {
            name: country_name(&iso),
            iso,
            airports: codes.into_iter().collect(),
        })
        .collect();
    countries.sort_by(|left, right| compare_ignore_case(&left.name, &right.name));

    let airport_count: usize = countries.iter().map(|country| country.airports.len()).sum();
    let mut document = Map::new();
    document.insert("revision".to_owned(), json!(revision));
    document.insert("logbookRevision".to_owned(), json!(logbook_revision));
    document.insert("source".to_owned(), json!(SOURCE));
    document.insert("countryCount".to_owned(), json!(countries.len()));
    document.insert("airportCount".to_owned(), json!(airport_count));
    document.insert(
        "countries".to_owned(),
        Value::Array(
            countries
                .iter()
                .map(|country| {
                    let flag_code = if country.iso == "JE" { "GB" } else { country.iso.as_str() };
                    json!({
                        "isoCountry": country.iso,
                        "name": country.name,
                        "flagCode": flag_code,
                        "flagPath": format!("/img/flags/{flag_code}.svg"),
                        "airportCount": country.airports.len(),
                        "locationCount": location_counts.get(&country.iso).copied().unwrap_or_default(),
                        "airports": country.airports,
                    })
                })
                .collect(),
        ),
    );
    document.insert(
        "unresolvedAirports".to_owned(),
        Value::Array(unresolved.into_iter().map(Value::from).collect()),
    );
    document.insert(
        "unresolvedLocations".to_owned(),
        Value::Array(unresolved_locations.clone()),
    );
    document.insert(
        "complete".to_owned(),
        json!(unresolved_locations.is_empty()),
    );
    document.insert(
        "airportLookupMatches".to_owned(),
        json!(airport_lookup_matches),
    );
    document.insert("coordinateMatches".to_owned(), json!(coordinate_matches));
    document.insert("boundaryStatus".to_owned(), json!(boundaries.status));

    Summary {
        revision: revision.to_owned(),
        document,
        countries,
        groups,
    }
}

/// Builds the map of the visited countries.
fn build_map(state: &AppState) -> Result<(String, Vec<u8>, Vec<u8>), String> {
    let summary = build_summary(state)?;

    if let Ok(guard) = state.visited_countries.map.lock() {
        if let Some(cache) = guard.as_ref() {
            if cache.revision == summary.revision {
                return Ok((
                    cache.revision.clone(),
                    cache.document.clone(),
                    cache.compressed.clone(),
                ));
            }
        }
    }

    let boundaries = state.visited_countries.boundaries();
    let mut document = summary.document.clone();

    let country_codes: HashSet<String> = summary
        .countries
        .iter()
        .map(|country| country.iso.clone())
        .collect();
    let polygons: Vec<Value> = boundaries
        .polygons
        .iter()
        .filter(|polygon| {
            polygon
                .iso
                .as_ref()
                .is_some_and(|iso| country_codes.contains(iso))
        })
        .map(|polygon| {
            let rings: Vec<Value> = polygon
                .rings
                .iter()
                .map(|ring| {
                    Value::Array(
                        ring.x
                            .iter()
                            .zip(ring.y.iter())
                            .map(|(longitude, latitude)| json!([longitude, latitude]))
                            .collect(),
                    )
                })
                .collect();
            json!({
                "type": "Feature",
                "properties": { "isoCountry": polygon.iso },
                "geometry": {
                    "type": "Polygon",
                    "coordinates": rings,
                },
            })
        })
        .collect();
    document.insert(
        "countryGeoJson".to_owned(),
        json!({
            "type": "FeatureCollection",
            "features": polygons,
        }),
    );

    let state_boundaries: Value = serde_json::from_slice(US_STATE_BOUNDARIES)
        .unwrap_or_else(|_| json!({ "type": "FeatureCollection", "features": [] }));
    document.insert("stateGeoJson".to_owned(), state_boundaries);

    let mut markers: Vec<Value> = Vec::new();
    let mut airports_without_coordinates: Vec<String> = Vec::new();
    let lookup = airport_lookup(&state.airports.snapshot().unwrap_or_default());
    let visited_airports: HashMap<String, String> = summary
        .countries
        .iter()
        .flat_map(|country| {
            country
                .airports
                .iter()
                .map(|airport| (airport.to_uppercase(), country.iso.clone()))
        })
        .collect();

    for group in &summary.groups {
        let known = lookup.get(&group.code.to_uppercase());
        let saved = group
            .locations
            .iter()
            .find(|location| location.latitude.is_some() && location.longitude.is_some());
        let latitude = known
            .map(|airport| airport.latitude_deg)
            .or_else(|| saved.and_then(|location| location.latitude));
        let longitude = known
            .map(|airport| airport.longitude_deg)
            .or_else(|| saved.and_then(|location| location.longitude));
        let (Some(latitude), Some(longitude)) = (latitude, longitude) else {
            airports_without_coordinates.push(group.code.clone());
            continue;
        };
        if !latitude.is_finite()
            || !longitude.is_finite()
            || latitude.abs() > 90.0
            || longitude.abs() > 180.0
            || (latitude == 0.0 && longitude == 0.0)
        {
            airports_without_coordinates.push(group.code.clone());
            continue;
        }
        let iso = visited_airports
            .get(&group.code.to_uppercase())
            .cloned()
            .or_else(|| resolve_country_at_coordinate(boundaries, latitude, longitude).0)
            .unwrap_or_default();
        let rank = match known.map(|airport| airport.airport_type.as_deref()) {
            Some(Some("large_airport")) => 1,
            Some(Some("medium_airport")) => 2,
            _ => 3,
        };
        let name = known
            .and_then(|airport| airport.name.clone())
            .unwrap_or_else(|| {
                if group.code.is_empty() {
                    "Recorded location".to_owned()
                } else {
                    group.code.clone()
                }
            });
        let municipality = known
            .and_then(|airport| airport.municipality.clone())
            .unwrap_or_default();
        let region = known
            .and_then(|airport| airport.iso_region.clone())
            .unwrap_or_default();
        markers.push(json!({
            "type": "Feature",
            "properties": {
                "code": group.code,
                "ident": group.code,
                "name": name,
                "municipality": municipality,
                "isoCountry": iso,
                "isoRegion": region,
                "rank": rank,
            },
            "geometry": {
                "type": "Point",
                "coordinates": [longitude, latitude],
            },
        }));
    }
    document.insert(
        "airportGeoJson".to_owned(),
        json!({
            "type": "FeatureCollection",
            "features": markers,
        }),
    );
    document.insert(
        "airportsWithoutCoordinates".to_owned(),
        Value::Array(
            airports_without_coordinates
                .into_iter()
                .map(Value::from)
                .collect(),
        ),
    );
    let countries_without_polygons: Vec<String> = summary
        .countries
        .iter()
        .filter(|country| {
            !boundaries
                .polygons
                .iter()
                .any(|polygon| polygon.iso.as_ref() == Some(&country.iso))
        })
        .map(|country| country.iso.clone())
        .collect();
    document.insert(
        "countriesWithoutPolygons".to_owned(),
        Value::Array(
            countries_without_polygons
                .into_iter()
                .map(Value::from)
                .collect(),
        ),
    );

    let document = serde_json::to_vec(&Value::Object(document)).unwrap_or_default();
    let compressed = gzip(&document);
    if let Ok(mut guard) = state.visited_countries.map.lock() {
        *guard = Some(MapCache {
            revision: summary.revision.clone(),
            document: document.clone(),
            compressed: compressed.clone(),
        });
    }
    Ok((summary.revision, document, compressed))
}

/// The locations of the logbook.
///
/// The original reads the departure and the arrival of every flight of the
/// logbook with the position that the flight recorded.
fn logbook_locations(entries: &[LogbookEntry]) -> Vec<Location> {
    let mut locations: Vec<Location> = Vec::new();
    for entry in entries {
        for location in [
            make_logbook_location(&entry.departure, entry.out_lat_lon.as_deref()),
            make_logbook_location(&entry.arrival, entry.in_lat_lon.as_deref()),
        ] {
            if !locations.contains(&location) {
                locations.push(location);
            }
        }
    }
    locations
}

/// Builds a location of the logbook.
///
/// The original forgets the position of a location when it is missing, when
/// it lies outside of the world or when it is the point in the ocean that
/// the simulator reports when it does not know its position.
fn make_logbook_location(code: &str, coordinates: Option<&[f64]>) -> Location {
    let code = code.trim().to_uppercase();
    let Some(coordinates) = coordinates else {
        return Location {
            code,
            latitude: None,
            longitude: None,
        };
    };
    if coordinates.len() < 2 {
        return Location {
            code,
            latitude: None,
            longitude: None,
        };
    }
    let (latitude, longitude) = (coordinates[0], coordinates[1]);
    if !latitude.is_finite()
        || !longitude.is_finite()
        || latitude.abs() > 90.0
        || longitude.abs() > 180.0
        || (latitude == 0.0 && longitude == 0.0)
    {
        return Location {
            code,
            latitude: None,
            longitude: None,
        };
    }
    Location {
        code,
        latitude: Some(latitude),
        longitude: Some(longitude),
    }
}

/// Groups the locations of the logbook.
///
/// The original groups the locations by their airport and keeps the
/// locations without an airport apart by their position.
fn group_locations(locations: Vec<Location>) -> Vec<LocationGroup> {
    let mut groups: Vec<LocationGroup> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for location in locations {
        let key = if location.code.is_empty() {
            format!(
                "point:{},{}",
                format_coordinate(location.latitude),
                format_coordinate(location.longitude)
            )
        } else {
            format!("airport:{}", location.code)
        };
        match index.get(&key) {
            Some(position) => groups[*position].locations.push(location),
            None => {
                index.insert(key.clone(), groups.len());
                groups.push(LocationGroup {
                    code: location.code.clone(),
                    locations: vec![location],
                });
            }
        }
    }
    groups
}

/// The text of a coordinate of the original.
fn format_coordinate(value: Option<f64>) -> String {
    match value {
        Some(value) => format!("{value}"),
        None => String::new(),
    }
}

/// The country that holds a position.
///
/// The original answers the country of the position and the reason why it
/// could not name one.
fn resolve_country_at_coordinate(
    boundaries: &Boundaries,
    latitude: f64,
    longitude: f64,
) -> (Option<String>, String) {
    let mut failure = if boundaries.status == "ready" {
        "outside_boundaries".to_owned()
    } else {
        format!("boundaries_{}", boundaries.status)
    };
    let mut matches: HashSet<String> = HashSet::new();
    let mut unmapped = false;
    for polygon in &boundaries.polygons {
        if !polygon.contains(latitude, longitude) {
            continue;
        }
        match polygon.iso.as_ref() {
            Some(iso) => {
                matches.insert(iso.clone());
            }
            None => unmapped = true,
        }
    }
    if unmapped {
        return (None, "unmapped_territory".to_owned());
    }
    if matches.len() > 1 {
        return (None, "ambiguous_boundary".to_owned());
    }
    if matches.len() != 1 {
        return (None, failure);
    }
    failure = String::new();
    (matches.into_iter().next(), failure)
}

/// Compares two texts without regard to their case.
///
/// The original sorts the countries with the comparison of the runtime that
/// ignores the case of the characters.
fn compare_ignore_case(left: &str, right: &str) -> std::cmp::Ordering {
    let mut left = left.chars().flat_map(char::to_uppercase);
    let mut right = right.chars().flat_map(char::to_uppercase);
    loop {
        match (left.next(), right.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(left), Some(right)) => {
                let left = left as u32;
                let right = right as u32;
                if left != right {
                    return left.cmp(&right);
                }
            }
        }
    }
}

/// The revision of the airport lookup.
///
/// The original names the revision of the airport lookup with a new
/// identifier whenever it builds the table. The port derives it from the
/// table so that the answer of the routes stays the same as long as the
/// table stays the same.
fn airport_revision(airports: &[AirportLookupItem]) -> String {
    let mut digest = Sha256::new();
    for airport in airports {
        digest.update(airport.ident.as_bytes());
        digest.update(b"\n");
        digest.update(
            airport
                .iso_country
                .as_deref()
                .unwrap_or_default()
                .as_bytes(),
        );
        digest.update(b"\n");
    }
    hex(&digest.finalize())[..32].to_owned()
}

/// The revision of the boundaries.
///
/// The original names the revision of the boundaries with a new identifier
/// when it reads them. The port derives it from the document so that the
/// answer of the routes stays the same as long as the document stays the
/// same.
fn boundary_revision() -> String {
    let mut digest = Sha256::new();
    digest.update(COUNTRY_BOUNDARIES);
    hex(&digest.finalize())[..32].to_owned()
}

/// The hexadecimal text of a digest.
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

/// The English name of a country.
///
/// The original reads the name from the region information of the runtime
/// and falls back to the code of the country when the runtime does not know
/// it.
fn country_name(iso: &str) -> String {
    country_names()
        .get(iso)
        .cloned()
        .unwrap_or_else(|| iso.to_owned())
}

/// The English names of the countries.
fn country_names() -> &'static HashMap<String, String> {
    static NAMES: OnceLock<HashMap<String, String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names = HashMap::new();
        for line in COUNTRY_NAMES.lines() {
            let Some((code, name)) = line.split_once('\t') else {
                continue;
            };
            names.insert(code.trim().to_owned(), name.trim().to_owned());
        }
        names
    })
}

/// Reads the boundaries of the countries.
fn load_boundaries() -> Boundaries {
    let revision = boundary_revision();
    match decode_boundaries() {
        Ok(polygons) => Boundaries {
            polygons,
            status: "ready",
            revision,
        },
        Err(error) => {
            tracing::warn!(%error, "the country boundaries could not be read");
            Boundaries {
                polygons: Vec::new(),
                status: "invalid",
                revision,
            }
        }
    }
}

/// The document of the boundaries of the countries.
#[derive(Deserialize)]
struct FeatureCollection {
    /// The features of the document.
    features: Vec<Feature>,
}

/// A feature of the boundaries.
#[derive(Deserialize)]
struct Feature {
    /// The properties of the feature.
    properties: Option<Properties>,
    /// The geometry of the feature.
    geometry: Option<Geometry>,
}

/// The properties of a feature of the boundaries.
#[derive(Deserialize)]
struct Properties {
    /// The country of the feature.
    #[serde(rename = "ISO3166-1-Alpha-2")]
    iso: Option<String>,
    /// The name of the feature.
    name: Option<String>,
}

/// The geometry of a feature of the boundaries.
#[derive(Deserialize)]
struct Geometry {
    /// The kind of the geometry.
    #[serde(rename = "type")]
    kind: String,
    /// The points of the geometry.
    coordinates: Value,
}

/// Reads the boundaries of the countries.
fn decode_boundaries() -> Result<Vec<Polygon>, String> {
    let mut document = String::new();
    GzDecoder::new(COUNTRY_BOUNDARIES)
        .read_to_string(&mut document)
        .map_err(|error| error.to_string())?;
    let collection: FeatureCollection =
        serde_json::from_str(&document).map_err(|error| error.to_string())?;

    let mut polygons = Vec::new();
    for feature in collection.features {
        let Some(geometry) = feature.geometry.as_ref() else {
            return Err("Missing country geometry.".to_owned());
        };
        let iso = feature
            .properties
            .as_ref()
            .and_then(|properties| properties.iso.clone())
            .unwrap_or_default();
        let name = feature
            .properties
            .as_ref()
            .and_then(|properties| properties.name.clone())
            .unwrap_or_default();
        let iso = match (iso.as_str(), name.as_str()) {
            ("-99", "France") => Some("FR".to_owned()),
            ("-99", "Norway") => Some("NO".to_owned()),
            ("-99", _) => None,
            (iso, _)
                if iso.len() == 2
                    && iso.chars().all(|character| character.is_ascii_uppercase()) =>
            {
                Some(iso.to_owned())
            }
            _ => None,
        };
        polygons.extend(polygons_of(geometry, iso)?);
    }
    if polygons.is_empty() {
        return Err("Empty country boundaries.".to_owned());
    }
    Ok(polygons)
}

/// Reads the boundaries of one feature of the countries.
fn polygons_of(geometry: &Geometry, iso: Option<String>) -> Result<Vec<Polygon>, String> {
    let Some(coordinates) = geometry.coordinates.as_array() else {
        return Err("Missing country geometry.".to_owned());
    };
    match geometry.kind.as_str() {
        "Polygon" => {
            let mut rings = Vec::with_capacity(coordinates.len());
            for ring in coordinates {
                rings.push(read_ring(ring)?);
            }
            Ok(vec![Polygon { iso, rings }])
        }
        "MultiPolygon" => {
            let mut polygons = Vec::with_capacity(coordinates.len());
            for part in coordinates {
                let Some(part) = part.as_array() else {
                    return Err("Missing country geometry.".to_owned());
                };
                let mut rings = Vec::with_capacity(part.len());
                for ring in part {
                    rings.push(read_ring(ring)?);
                }
                polygons.push(Polygon {
                    iso: iso.clone(),
                    rings,
                });
            }
            Ok(polygons)
        }
        _ => Err("Unsupported country geometry.".to_owned()),
    }
}

/// Reads one ring of the boundaries of the countries.
fn read_ring(points: &Value) -> Result<Ring, String> {
    let Some(points) = points.as_array() else {
        return Err("Invalid country ring.".to_owned());
    };
    if points.len() < 4 {
        return Err("Invalid country ring.".to_owned());
    }

    let mut x = Vec::with_capacity(points.len());
    let mut y = Vec::with_capacity(points.len());
    for (index, point) in points.iter().enumerate() {
        let Some(point) = point.as_array() else {
            return Err("Invalid country coordinate.".to_owned());
        };
        if point.len() < 2 {
            return Err("Invalid country coordinate.".to_owned());
        }
        let (Some(longitude), Some(latitude)) = (point[0].as_f64(), point[1].as_f64()) else {
            return Err("Invalid country coordinate.".to_owned());
        };
        if !longitude.is_finite()
            || !latitude.is_finite()
            || longitude.abs() > 180.0
            || latitude.abs() > 90.0
        {
            return Err("Out-of-range country coordinate.".to_owned());
        }
        let longitude = if index == 0 {
            longitude
        } else {
            normalize_longitude_near(longitude, x[index - 1])
        };
        x.push(longitude);
        y.push(latitude);
    }

    let min_x = x.iter().copied().fold(f64::INFINITY, f64::min);
    let max_x = x.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let min_y = y.iter().copied().fold(f64::INFINITY, f64::min);
    let max_y = y.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    Ok(Ring {
        x,
        y,
        min_x,
        max_x,
        min_y,
        max_y,
    })
}

/// Moves a longitude next to another one.
///
/// The original moves the longitude over the meridian of the reference so
/// that the rings of the boundaries stay continuous.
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

/// Compresses a document.
fn gzip(document: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    if encoder.write_all(document).is_err() {
        return Vec::new();
    }
    encoder.finish().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::LogbookEntry;
    use super::{
        compare_ignore_case, country_name, decode_boundaries, group_locations, load_boundaries,
        logbook_locations, make_logbook_location, normalize_longitude_near,
        resolve_country_at_coordinate, COUNTRY_BOUNDARIES, US_STATE_BOUNDARIES,
    };

    fn entry(departure: &str, arrival: &str) -> LogbookEntry {
        LogbookEntry {
            departure: departure.to_owned(),
            arrival: arrival.to_owned(),
            ..LogbookEntry::default()
        }
    }

    #[test]
    fn reads_the_boundaries_of_the_countries() {
        let polygons = decode_boundaries().expect("the boundaries");
        assert!(polygons.len() > 200);
        assert!(polygons
            .iter()
            .any(|polygon| polygon.iso.as_deref() == Some("FR")));
    }

    #[test]
    fn names_the_position_inside_a_country() {
        let boundaries = load_boundaries();
        let (country, failure) = resolve_country_at_coordinate(&boundaries, 48.8566, 2.3522);
        assert_eq!(country.as_deref(), Some("FR"));
        assert_eq!(failure, "");
    }

    #[test]
    fn names_the_position_outside_of_every_country() {
        let boundaries = load_boundaries();
        let (country, failure) = resolve_country_at_coordinate(&boundaries, -60.0, -140.0);
        assert_eq!(country, None);
        assert_eq!(failure, "outside_boundaries");
    }

    #[test]
    fn reads_the_boundaries_of_the_states() {
        let document: serde_json::Value =
            serde_json::from_slice(US_STATE_BOUNDARIES).expect("the states");
        assert_eq!(document["type"], "FeatureCollection");
        assert!(document["features"]
            .as_array()
            .is_some_and(|f| !f.is_empty()));
    }

    #[test]
    fn names_the_countries_like_the_runtime_of_the_original() {
        assert_eq!(country_name("US"), "United States");
        assert_eq!(country_name("GB"), "United Kingdom");
        assert_eq!(country_name("FR"), "France");
        assert_eq!(country_name("ZZ"), "ZZ");
    }

    #[test]
    fn forgets_the_position_of_the_ocean() {
        let location = make_logbook_location("egll", Some(&[0.0, 0.0]));
        assert_eq!(location.code, "EGLL");
        assert_eq!(location.latitude, None);
        assert_eq!(location.longitude, None);
    }

    #[test]
    fn keeps_the_position_of_a_flight() {
        let location = make_logbook_location(" egll ", Some(&[51.4706, -0.4619]));
        assert_eq!(location.code, "EGLL");
        assert_eq!(location.latitude, Some(51.4706));
        assert_eq!(location.longitude, Some(-0.4619));
    }

    #[test]
    fn groups_the_locations_of_the_logbook() {
        let entries = vec![entry("EGLL", "LFPG"), entry("EGLL", "LFPG")];
        let locations = logbook_locations(&entries);
        assert_eq!(locations.len(), 2);
        let groups = group_locations(locations);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].code, "EGLL");
    }

    #[test]
    fn moves_a_longitude_over_the_meridian() {
        // The original moves the longitude over the meridian of the
        // reference so that it lies within half of the world of it.
        assert_eq!(normalize_longitude_near(179.0, -179.0), -181.0);
        assert_eq!(normalize_longitude_near(-179.0, 179.0), 181.0);
        assert_eq!(normalize_longitude_near(10.0, 20.0), 10.0);
    }

    #[test]
    fn holds_the_document_of_the_boundaries() {
        assert!(COUNTRY_BOUNDARIES.starts_with(&[0x1f, 0x8b]));
    }

    #[test]
    fn sorts_the_countries_without_regard_to_their_case() {
        assert_eq!(
            compare_ignore_case("France", "france"),
            std::cmp::Ordering::Equal
        );
        assert_eq!(
            compare_ignore_case("Åland Islands", "aland islands"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            compare_ignore_case("France", "Germany"),
            std::cmp::Ordering::Less
        );
    }
}
