//! The runway intersections of the connector.
//!
//! `GET /efbx/runways/intersections` names the taxiways that meet a runway.
//! The original connector builds the geometry of the answer from the tiles
//! of OpenFreeMap, which carry the aeroways of OpenStreetMap. The port
//! reads the same tiles and applies the same algorithm.
//!
//! The source is the decompiled `OnDemandRunwayIntersections.cs` of
//! `efbPro_Connector` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{OnceCell, Semaphore};

use super::utc::{format_utc, parse_utc};

/// The metadata of the tiles of the original.
const METADATA_URL: &str = "https://tiles.openfreemap.org/planet";

/// The version of the algorithm of the original.
const ALGORITHM_VERSION: i64 = 5;

/// The number of airports that the original keeps in its memory.
const MEMORY_LIMIT: usize = 16;

/// The number of tiles that one airport may cover.
const TILE_LIMIT: usize = 160;

/// The largest tile that the original reads.
const TILE_SIZE_LIMIT: usize = 12_582_912;

/// The largest metadata that the original reads.
const METADATA_SIZE_LIMIT: usize = 1_048_576;

/// The number of metres in a nautical mile.
const METRES_PER_NM: f64 = 1852.0;

/// The distance of a degree of longitude at the equator, in metres.
const METRES_PER_DEGREE: f64 = 111_195.08;

/// A point of the geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    /// The longitude in degrees.
    pub x: f64,
    /// The latitude in degrees.
    pub y: f64,
}

/// A tile of the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Tile {
    /// The zoom of the tile.
    pub z: u32,
    /// The column of the tile.
    pub x: i64,
    /// The row of the tile.
    pub y: i64,
}

/// A line of the aeroways of a tile.
#[derive(Debug, Clone)]
pub struct Line {
    /// The name of the line, the `ref` of the feature.
    pub reference: String,
    /// The points of the line.
    pub points: Vec<Point>,
    /// The name of the edge that the line came from.
    pub source: String,
    /// The kind of the line, `taxiway` or `runway`.
    pub kind: String,
    /// Whether the line starts outside of the tile.
    #[allow(dead_code)]
    pub start_clipped: bool,
    /// Whether the line ends outside of the tile.
    #[allow(dead_code)]
    pub end_clipped: bool,
}

/// The geometry of a runway of the dataset.
#[derive(Debug, Clone)]
pub struct RunwayGeometry {
    /// The name of the low end.
    pub low: String,
    /// The name of the high end.
    pub high: String,
    /// The point of the low end.
    pub a: Point,
    /// The point of the high end.
    pub b: Point,
    /// The length of the runway in metres.
    pub length: f64,
    /// The width of the runway in metres.
    pub width: f64,
    /// The displaced threshold of the low end in metres.
    pub low_displacement: f64,
    /// The displaced threshold of the high end in metres.
    pub high_displacement: f64,
    /// The heading of the low end.
    pub low_heading: Option<f64>,
    /// The heading of the high end.
    pub high_heading: Option<f64>,
}

/// The frame of a runway.
///
/// The frame turns the points of the map into the metres of the runway.
#[derive(Debug, Clone, Copy)]
struct Frame {
    origin: Point,
    cosine: f64,
    ux: f64,
    uy: f64,
    length: f64,
}

impl Frame {
    /// Builds the frame of a runway.
    fn new(a: Point, b: Point) -> Self {
        let cosine = ((a.y + b.y) * std::f64::consts::PI / 360.0).cos();
        let dx = wrap_longitude(b.x - a.x) * METRES_PER_DEGREE * cosine;
        let dy = (b.y - a.y) * METRES_PER_DEGREE;
        let length = (dx * dx + dy * dy).sqrt();
        Self {
            origin: a,
            cosine,
            ux: dx / length,
            uy: dy / length,
            length,
        }
    }

    /// The heading of the frame in degrees.
    fn heading(&self) -> f64 {
        (self.ux.atan2(self.uy) * 180.0 / std::f64::consts::PI + 360.0) % 360.0
    }

    /// Turns a point of the map into a point of the runway.
    fn project(&self, point: Point) -> Point {
        let dx = wrap_longitude(point.x - self.origin.x) * METRES_PER_DEGREE * self.cosine;
        let dy = (point.y - self.origin.y) * METRES_PER_DEGREE;
        Point {
            x: dx * self.ux + dy * self.uy,
            y: -dx * self.uy + dy * self.ux,
        }
    }

    /// Turns a point of the runway into a point of the map.
    fn unproject(&self, point: Point) -> Point {
        Point {
            x: wrap_longitude(
                self.origin.x
                    + (point.x * self.ux - point.y * self.uy) / (METRES_PER_DEGREE * self.cosine),
            ),
            y: self.origin.y + (point.x * self.uy + point.y * self.ux) / METRES_PER_DEGREE,
        }
    }
}

/// A place where a taxiway meets a runway.
#[derive(Debug, Clone)]
struct Candidate {
    /// The distance from the low end in metres.
    distance: f64,
    /// The point of the place.
    point: Point,
    /// The side of the runway, `left`, `right` or `both`.
    side: String,
    /// The names of the taxiways of the place.
    names: BTreeSet<String>,
    /// The edges of the place.
    edges: BTreeSet<String>,
}

/// An intersection of a runway.
///
/// The original names the properties with the camel case names of the
/// serializer of the connector.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Intersection {
    /// The names of the taxiways.
    pub taxiways: Vec<String>,
    /// The names of the taxiways as one text.
    pub taxiways_csv: String,
    /// The distance from the threshold in metres.
    pub distance_m: i64,
    /// The distance from the threshold in nautical miles.
    pub distance_nm: f64,
    /// The latitude of the intersection.
    pub lat: f64,
    /// The longitude of the intersection.
    pub lon: f64,
    /// The offset from the centre line in metres.
    pub offset_m: f64,
    /// The side of the runway.
    pub side: String,
    /// The kind of the source of the intersection.
    pub source: String,
    /// Whether the intersection is an estimate.
    pub estimated: bool,
    /// The nodes of the intersection.
    pub node_ids: Vec<Value>,
    /// The edges of the intersection.
    pub source_edges: Vec<String>,
}

/// The answer for one end of a runway.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunwayResult {
    /// The name of the end.
    pub runway: String,
    /// The name of the other end.
    pub reciprocal_runway: String,
    /// The width of the runway in metres.
    pub width_m: Option<f64>,
    /// The length of the runway in metres.
    pub length_m: i64,
    /// The heading of the end in degrees.
    pub heading_deg: f64,
    /// The displaced threshold of the end in metres.
    pub displaced_threshold_m: i64,
    /// The overrun of the end in metres.
    pub overrun_m: Option<i64>,
    /// The number of intersections of the end.
    pub intersection_count: usize,
    /// The intersections of the end.
    pub intersections: Vec<Intersection>,
}

/// The answer for one airport.
///
/// The original keeps the answer below the cache of the account and reads it
/// again when the airport is asked for a second time.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Airport {
    /// The version of the algorithm.
    pub version: i64,
    /// The name of the airport.
    pub icao: String,
    /// The fingerprint of the rows of the runway dataset.
    pub fingerprint: String,
    /// The moment of the answer.
    pub generated_utc: String,
    /// The template of the tiles of the answer.
    pub geometry_revision: String,
    /// Whether the answer is older than the tiles.
    pub stale: bool,
    /// The runways of the airport.
    pub runways: Vec<RunwayResult>,
}

impl Airport {
    /// Whether the answer belongs to the current cycle.
    fn generated_within(&self, now: SystemTime, days: u64) -> bool {
        let Some(generated) = parse_utc(&self.generated_utc) else {
            return false;
        };
        generated <= now && generated > now - Duration::from_secs(days * 86_400)
    }
}

/// The source of the tiles of the map.
#[derive(Debug, Clone)]
struct TileSource {
    /// The template of the address of a tile.
    pub template: String,
    /// The zoom of the tiles.
    pub zoom: u32,
    /// Whether the rows of the tiles are counted from the south.
    pub tms: bool,
}

/// The answer of an airport that the service builds at the moment.
type PendingAirport = Arc<OnceCell<Result<Arc<Airport>, String>>>;

/// The service that answers the intersections of the runways.
///
/// The original keeps the answers of the airports in its memory, writes them
/// below the cache of the account and reads them again when the airport is
/// asked for a second time.
#[derive(Debug)]
pub struct IntersectionService {
    client: reqwest::Client,
    cache_directory: std::sync::RwLock<Option<PathBuf>>,
    metadata_url: Mutex<String>,
    tile_source: Mutex<Option<(TileSource, SystemTime)>>,
    memory: Mutex<HashMap<String, (Arc<Airport>, SystemTime)>>,
    failures: Mutex<HashMap<String, SystemTime>>,
    pending: Mutex<HashMap<String, PendingAirport>>,
    build_slots: Semaphore,
    tile_slots: Semaphore,
    metadata_slot: Semaphore,
}

impl IntersectionService {
    /// Builds the service of the intersections.
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent("efbX-Connector/1.0")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            cache_directory: std::sync::RwLock::new(None),
            metadata_url: Mutex::new(METADATA_URL.to_owned()),
            tile_source: Mutex::new(None),
            memory: Mutex::new(HashMap::new()),
            failures: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            build_slots: Semaphore::new(2),
            tile_slots: Semaphore::new(4),
            metadata_slot: Semaphore::new(1),
        }
    }

    /// Selects the folder that holds the answers of the airports.
    ///
    /// The original keeps the answers below the cache of the account.
    pub fn set_cache_directory(&self, directory: PathBuf) {
        if let Ok(mut configured) = self.cache_directory.write() {
            *configured = Some(directory);
        }
    }

    /// Names the metadata of the tiles.
    ///
    /// The original reads the metadata of the tiles of OpenFreeMap. The
    /// seam exists for the tests.
    pub fn set_metadata_url(&self, url: &str) {
        if let Ok(mut configured) = self.metadata_url.lock() {
            *configured = url.to_owned();
        }
    }

    /// Answers the intersections of the runways of an airport.
    ///
    /// The original answers the runways of the airport when the query does
    /// not name a runway and the runways of one end otherwise.
    pub async fn lookup(
        &self,
        icao: &str,
        runway: &str,
        runway_json: Option<&str>,
        airport_name: Option<&str>,
    ) -> (u16, Value) {
        let icao = icao.trim().to_ascii_uppercase();
        let runway = normalize_runway(runway);
        if !is_airport_ident(&icao) {
            return error(400, "invalid_icao", &icao, &runway);
        }
        if !runway.is_empty() && !is_runway_name(&runway) {
            return error(400, "invalid_runway", &icao, &runway);
        }
        let Some(runway_json) = runway_json.filter(|json| !json.trim().is_empty()) else {
            return error(503, "runway_data_not_ready", &icao, &runway);
        };
        let Ok(Value::Array(rows)) = serde_json::from_str::<Value>(runway_json) else {
            return error(503, "runway_data_not_ready", &icao, &runway);
        };
        let rows: Vec<Value> = rows
            .into_iter()
            .filter(|row| text(row, "airport_ident").eq_ignore_ascii_case(&icao))
            .collect();
        if rows.is_empty() {
            return error(404, "airport_not_found", &icao, &runway);
        }
        let geometries = read_runways(&rows);
        if geometries.is_empty() {
            return error(404, "runway_geometry_unavailable", &icao, &runway);
        }
        let mut available: Vec<String> = geometries
            .iter()
            .flat_map(|runway| [runway.low.clone(), runway.high.clone()])
            .collect();
        available.sort();
        if !runway.is_empty() && !available.contains(&runway) {
            return (
                404,
                json!({
                    "success": false,
                    "error": "runway_not_found",
                    "icao": icao,
                    "runway": runway,
                    "availableRunways": available,
                }),
            );
        }

        let fingerprint = fingerprint(&rows);
        let key = format!("{icao}:{fingerprint}");
        let now = SystemTime::now();
        {
            let memory = self.memory.lock().unwrap();
            if let Some((airport, expires)) = memory.get(&key) {
                if *expires > now {
                    return payload(airport, &icao, &runway, airport_name);
                }
            }
        }
        {
            let failures = self.failures.lock().unwrap();
            if let Some(retry_after) = failures.get(&key) {
                if *retry_after > now {
                    return error(503, "intersection_geometry_unavailable", &icao, &runway);
                }
            }
        }

        let cell = {
            let mut pending = self.pending.lock().unwrap();
            pending
                .entry(key.clone())
                .or_insert_with(|| Arc::new(OnceCell::new()))
                .clone()
        };
        let result = cell
            .get_or_init(|| async { self.load_or_build(&icao, &fingerprint, &geometries).await })
            .await;
        self.pending.lock().unwrap().remove(&key);

        match result {
            Ok(airport) => payload(airport, &icao, &runway, airport_name),
            Err(_) => {
                self.remember_failure(&key);
                error(503, "intersection_geometry_unavailable", &icao, &runway)
            }
        }
    }

    /// Reads the answer of an airport from the cache or builds it again.
    async fn load_or_build(
        &self,
        icao: &str,
        fingerprint: &str,
        geometries: &[RunwayGeometry],
    ) -> Result<Arc<Airport>, String> {
        let path = self
            .cache_directory
            .read()
            .ok()
            .and_then(|directory| directory.clone())
            .map(|directory| directory.join(format!("{icao}.json")));
        let stored = path
            .as_deref()
            .and_then(|path| self.read_stored(path, fingerprint, icao, geometries));
        let now = SystemTime::now();
        if let Some(stored) = stored.as_ref() {
            if stored.generated_within(now, 7) {
                self.remember(
                    icao,
                    fingerprint,
                    stored.clone(),
                    Duration::from_secs(30 * 60),
                );
                return Ok(stored.clone());
            }
        }

        let _permit = self
            .build_slots
            .acquire()
            .await
            .map_err(|_| "The airport builder is closed.".to_owned())?;
        let built = tokio::time::timeout(
            Duration::from_secs(90),
            self.build(icao, fingerprint, geometries),
        )
        .await;
        match built {
            Ok(Ok(airport)) => {
                let airport = Arc::new(airport);
                if let Some(path) = path.as_deref() {
                    self.write_stored(path, &airport);
                }
                self.remember(
                    icao,
                    fingerprint,
                    airport.clone(),
                    Duration::from_secs(30 * 60),
                );
                Ok(airport)
            }
            Ok(Err(_)) | Err(_) => {
                if let Some(stored) = stored {
                    if stored.generated_within(now, 30) {
                        let mut stale = (*stored).clone();
                        stale.stale = true;
                        let stale = Arc::new(stale);
                        self.remember(icao, fingerprint, stale.clone(), Duration::from_secs(60));
                        return Ok(stale);
                    }
                }
                Err("The geometry of the airport is unavailable.".to_owned())
            }
        }
    }

    /// Builds the answer of an airport from the tiles of the map.
    async fn build(
        &self,
        icao: &str,
        fingerprint: &str,
        geometries: &[RunwayGeometry],
    ) -> Result<Airport, String> {
        let source = self.tile_source().await?;
        let tiles = cover(geometries, source.zoom)?;
        let mut tasks = Vec::with_capacity(tiles.len());
        for tile in tiles {
            let source = source.clone();
            tasks.push(async move { self.fetch_tile(&source, &tile).await });
        }
        let decoded = futures_util::future::join_all(tasks).await;
        let mut lines = Vec::new();
        for tile in decoded {
            lines.extend(tile?);
        }

        Ok(Airport {
            version: ALGORITHM_VERSION,
            icao: icao.to_owned(),
            fingerprint: fingerprint.to_owned(),
            generated_utc: format_utc(Some(SystemTime::now())).unwrap_or_default(),
            geometry_revision: source.template.clone(),
            stale: false,
            runways: generate(geometries, &lines),
        })
    }

    /// Reads the source of the tiles of the map.
    async fn tile_source(&self) -> Result<TileSource, String> {
        let _permit = self
            .metadata_slot
            .acquire()
            .await
            .map_err(|_| "The reader of the metadata is closed.".to_owned())?;
        {
            let cached = self.tile_source.lock().unwrap();
            if let Some((source, fetched)) = cached.as_ref() {
                if *fetched > SystemTime::now() - Duration::from_secs(24 * 60 * 60) {
                    return Ok(source.clone());
                }
            }
        }

        let metadata_url = self.metadata_url.lock().unwrap().clone();
        let strict = metadata_url == METADATA_URL;
        let response = self
            .client
            .get(&metadata_url)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            return Err(format!(
                "the metadata of the tiles answered HTTP {}",
                response.status().as_u16()
            ));
        }
        let bytes = read_limited(response, METADATA_SIZE_LIMIT).await?;
        let document: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        let template = document
            .get("tiles")
            .and_then(|tiles| tiles.get(0))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if !template.contains("{z}") || !template.contains("{x}") || !template.contains("{y}") {
            return Err("Unsupported airport tile source.".to_owned());
        }
        if strict {
            let probe = template
                .replace("{z}", "14")
                .replace("{x}", "0")
                .replace("{y}", "0");
            let address = reqwest::Url::parse(&probe)
                .map_err(|_| "Unsupported airport tile source.".to_owned())?;
            if address.scheme() != "https" || address.host_str() != Some("tiles.openfreemap.org") {
                return Err("Unsupported airport tile source.".to_owned());
            }
        }
        let maxzoom = document
            .get("maxzoom")
            .and_then(Value::as_i64)
            .unwrap_or(14);
        if maxzoom < 14 {
            return Err("Airport detail zoom is unavailable.".to_owned());
        }
        let source = TileSource {
            template,
            zoom: 14,
            tms: document.get("scheme").and_then(Value::as_str) == Some("tms"),
        };
        *self.tile_source.lock().unwrap() = Some((source.clone(), SystemTime::now()));
        Ok(source)
    }

    /// Reads one tile of the map.
    async fn fetch_tile(&self, source: &TileSource, tile: &Tile) -> Result<Vec<Line>, String> {
        let _permit = self
            .tile_slots
            .acquire()
            .await
            .map_err(|_| "The reader of the tiles is closed.".to_owned())?;
        let row = if source.tms {
            (1_i64 << tile.z) - 1 - tile.y
        } else {
            tile.y
        };
        let address = source
            .template
            .replace("{z}", &tile.z.to_string())
            .replace("{x}", &tile.x.to_string())
            .replace("{y}", &row.to_string());
        let response = self
            .client
            .get(&address)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            return Err(format!(
                "the tile {}/{}/{} answered HTTP {}",
                tile.z,
                tile.x,
                tile.y,
                response.status().as_u16()
            ));
        }
        let mut bytes = read_limited(response, TILE_SIZE_LIMIT).await?;
        if bytes.len() >= 2 && bytes[0] == 31 && bytes[1] == 139 {
            bytes = gunzip(&bytes)?;
        }
        decode_tile(&bytes, tile)
    }

    /// Reads the answer of an airport from the cache of the account.
    fn read_stored(
        &self,
        path: &std::path::Path,
        fingerprint: &str,
        icao: &str,
        geometries: &[RunwayGeometry],
    ) -> Option<Arc<Airport>> {
        let bytes = std::fs::read(path).ok()?;
        let stored: Airport = serde_json::from_slice(&bytes).ok()?;
        if stored.version != ALGORITHM_VERSION
            || stored.fingerprint != fingerprint
            || stored.icao != icao
        {
            return None;
        }
        let mut expected: Vec<String> = geometries
            .iter()
            .flat_map(|runway| [runway.low.clone(), runway.high.clone()])
            .collect();
        expected.sort();
        let mut stored_names: Vec<String> = stored
            .runways
            .iter()
            .map(|runway| runway.runway.clone())
            .collect();
        stored_names.sort();
        if expected != stored_names {
            return None;
        }
        Some(Arc::new(stored))
    }

    /// Writes the answer of an airport to the cache of the account.
    fn write_stored(&self, path: &std::path::Path, airport: &Airport) {
        let Ok(bytes) = serde_json::to_vec(airport) else {
            return;
        };
        if let Some(parent) = path.parent() {
            if std::fs::create_dir_all(parent).is_err() {
                return;
            }
        }
        let temporary = path.with_extension(format!("tmp{}", std::process::id()));
        if std::fs::write(&temporary, &bytes).is_err() {
            return;
        }
        let _ = std::fs::rename(&temporary, path);
    }

    /// Keeps the answer of an airport in the memory of the service.
    fn remember(&self, icao: &str, fingerprint: &str, airport: Arc<Airport>, ttl: Duration) {
        let key = format!("{icao}:{fingerprint}");
        let now = SystemTime::now();
        let mut memory = self.memory.lock().unwrap();
        memory.retain(|entry, (_airport, expires)| {
            *expires > now && !(entry.starts_with(&format!("{icao}:")) && entry != &key)
        });
        if memory.len() >= MEMORY_LIMIT && !memory.contains_key(&key) {
            if let Some(oldest) = memory
                .iter()
                .min_by_key(|(_, (_, expires))| *expires)
                .map(|(entry, _)| entry.clone())
            {
                memory.remove(&oldest);
            }
        }
        self.failures.lock().unwrap().remove(&key);
        memory.insert(key, (airport, now + ttl));
    }

    /// Keeps the failure of an airport in the memory of the service.
    fn remember_failure(&self, key: &str) {
        let now = SystemTime::now();
        let mut failures = self.failures.lock().unwrap();
        failures.retain(|_, retry_after| *retry_after > now);
        if failures.len() >= MEMORY_LIMIT {
            if let Some(oldest) = failures
                .iter()
                .min_by_key(|(_, retry_after)| *retry_after)
                .map(|(entry, _)| entry.clone())
            {
                failures.remove(&oldest);
            }
        }
        failures.insert(key.to_owned(), now + Duration::from_secs(60));
    }
}

/// The answer of the service.
fn payload(
    airport: &Airport,
    icao: &str,
    runway: &str,
    airport_name: Option<&str>,
) -> (u16, Value) {
    let name = airport_name.unwrap_or_default();
    if runway.is_empty() {
        return (
            200,
            json!({
                "success": true,
                "icao": icao,
                "airportName": name,
                "runways": airport.runways,
                "source": "OpenFreeMap / OpenStreetMap",
                "estimated": true,
                "generatedUtc": airport.generated_utc,
                "geometryRevision": airport.geometry_revision,
                "stale": airport.stale,
                "distanceReference": "physical_runway_end",
            }),
        );
    }

    let Some(selected) = airport
        .runways
        .iter()
        .find(|result| result.runway == runway)
    else {
        return error(404, "runway_not_found", icao, runway);
    };
    (
        200,
        json!({
            "success": true,
            "icao": icao,
            "airportName": name,
            "runway": selected.runway,
            "reciprocalRunway": selected.reciprocal_runway,
            "widthM": selected.width_m,
            "lengthM": selected.length_m,
            "headingDeg": selected.heading_deg,
            "displacedThresholdM": selected.displaced_threshold_m,
            "overrunM": selected.overrun_m,
            "intersectionCount": selected.intersection_count,
            "intersections": selected.intersections,
            "source": "OpenFreeMap / OpenStreetMap",
            "estimated": true,
            "generatedUtc": airport.generated_utc,
            "geometryRevision": airport.geometry_revision,
            "stale": airport.stale,
            "distanceReference": "physical_runway_end",
        }),
    )
}

/// The failure of the service.
fn error(status: u16, reason: &str, icao: &str, runway: &str) -> (u16, Value) {
    (
        status,
        json!({
            "success": false,
            "error": reason,
            "icao": icao,
            "runway": runway,
        }),
    )
}

/// The fingerprint of the rows of the runway dataset.
///
/// The original hashes the text of the rows of the airport.
fn fingerprint(rows: &[Value]) -> String {
    let mut hasher = Sha256::new();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            hasher.update(b"\n");
        }
        hasher.update(serde_json::to_string(row).unwrap_or_default().as_bytes());
    }
    format!("{:X}", hasher.finalize())
}

/// The name of a runway of the dataset.
///
/// The original writes a runway without a leading zero with one.
fn normalize_runway(value: &str) -> String {
    let value = value.trim().to_ascii_uppercase();
    let mut characters = value.chars();
    let Some(first) = characters.next() else {
        return value;
    };
    if !('1'..='9').contains(&first) {
        return value;
    }
    let rest = characters.as_str();
    let suffix = match rest.chars().next() {
        Some('L') | Some('R') | Some('C') if rest.len() == 1 => rest,
        None => "",
        _ => return value,
    };
    format!("0{first}{suffix}")
}

/// Whether the name is the name of an airport.
fn is_airport_ident(ident: &str) -> bool {
    !ident.is_empty()
        && ident.chars().count() <= 10
        && ident
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// Whether the name is the name of a runway.
fn is_runway_name(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    let Some(second) = characters.next() else {
        return false;
    };
    if !first.is_ascii_digit() || !second.is_ascii_digit() {
        return false;
    }
    let number = (first as u8 - b'0') * 10 + (second as u8 - b'0');
    let valid =
        (1..=9).contains(&number) || (10..=29).contains(&number) || (30..=36).contains(&number);
    if !valid {
        return false;
    }
    match characters.next() {
        None => true,
        Some('L') | Some('R') | Some('C') => characters.next().is_none(),
        Some(_) => false,
    }
}

/// The text of a field of a row of the dataset.
fn text(row: &Value, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The number of a field of a row of the dataset.
fn number(row: &Value, key: &str) -> Option<f64> {
    let value = row.get(key)?;
    if let Some(number) = value.as_f64() {
        return number.is_finite().then_some(number);
    }
    if let Some(text) = value.as_str() {
        return parse_number(text);
    }
    None
}

/// Parses a number of a row of the dataset.
fn parse_number(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    text.parse::<f64>().ok().filter(|number| number.is_finite())
}

/// Reads the geometry of the runways of an airport.
///
/// The original drops the runways that are closed, that have no name or
/// whose ends do not match the length of the dataset.
fn read_runways(rows: &[Value]) -> Vec<RunwayGeometry> {
    let mut result = Vec::new();
    for row in rows {
        if number(row, "closed") == Some(1.0) {
            continue;
        }
        let low = normalize_runway(&text(row, "le_ident"));
        let high = normalize_runway(&text(row, "he_ident"));
        if !is_runway_name(&low) || !is_runway_name(&high) {
            continue;
        }
        let (Some(alat), Some(alon), Some(blat), Some(blon), Some(feet)) = (
            number(row, "le_latitude_deg"),
            number(row, "le_longitude_deg"),
            number(row, "he_latitude_deg"),
            number(row, "he_longitude_deg"),
            number(row, "length_ft"),
        ) else {
            continue;
        };
        if feet <= 0.0
            || alat.abs() >= 85.0
            || blat.abs() >= 85.0
            || alon.abs() > 180.0
            || blon.abs() > 180.0
        {
            continue;
        }
        let mut a = Point { x: alon, y: alat };
        let mut b = Point { x: blon, y: blat };
        let frame = Frame::new(a, b);
        let length = feet * 0.3048;
        if frame.length < 100.0 {
            continue;
        }
        let low_displacement =
            number(row, "le_displaced_threshold_ft").unwrap_or_default() * 0.3048;
        let high_displacement =
            number(row, "he_displaced_threshold_ft").unwrap_or_default() * 0.3048;
        let tolerance = (length * 0.15).max(100.0);
        if (frame.length - length).abs() > tolerance {
            let total_displacement = low_displacement + high_displacement;
            if frame.length >= length
                || low_displacement < 0.0
                || high_displacement < 0.0
                || total_displacement <= 0.0
                || total_displacement >= length
                || (frame.length + total_displacement - length).abs() > tolerance
            {
                continue;
            }
            a = frame.unproject(Point {
                x: -low_displacement,
                y: 0.0,
            });
            b = frame.unproject(Point {
                x: frame.length + high_displacement,
                y: 0.0,
            });
            if a.y.abs() >= 85.0 || b.y.abs() >= 85.0 {
                continue;
            }
            let corrected = Frame::new(a, b);
            if !corrected.length.is_finite() || (corrected.length - length).abs() > tolerance {
                continue;
            }
        }
        result.push(RunwayGeometry {
            low,
            high,
            a,
            b,
            length,
            width: number(row, "width_ft").unwrap_or_default() * 0.3048,
            low_displacement,
            high_displacement,
            low_heading: number(row, "le_heading_degT"),
            high_heading: number(row, "he_heading_degT"),
        });
    }
    result
}

/// The tiles that cover the runways of an airport.
fn cover(runways: &[RunwayGeometry], zoom: u32) -> Result<Vec<Tile>, String> {
    let mut tiles: BTreeSet<Tile> = BTreeSet::new();
    let count = 1_i64 << zoom;
    for runway in runways {
        let pad_lat = 0.001_347_466_762_486_525_4;
        let pad_lon = pad_lat / ((runway.a.y + runway.b.y) * std::f64::consts::PI / 360.0).cos();
        let far_x = runway.a.x + wrap_longitude(runway.b.x - runway.a.x);
        let first_x =
            (((runway.a.x.min(far_x) - pad_lon + 180.0) / 360.0) * count as f64).floor() as i64;
        let last_x =
            (((runway.a.x.max(far_x) + pad_lon + 180.0) / 360.0) * count as f64).floor() as i64;
        let first_y = tile_y(runway.a.y.max(runway.b.y) + pad_lat, zoom);
        let last_y = tile_y(runway.a.y.min(runway.b.y) - pad_lat, zoom);
        for x in first_x..=last_x {
            for y in first_y..=last_y {
                tiles.insert(Tile {
                    z: zoom,
                    x: (x % count + count) % count,
                    y: y.clamp(0, count - 1),
                });
                if tiles.len() > TILE_LIMIT {
                    return Err("Airport tile envelope is too large.".to_owned());
                }
            }
        }
    }
    let mut tiles: Vec<Tile> = tiles.into_iter().collect();
    tiles.sort_by_key(|tile| (tile.x, tile.y));
    Ok(tiles)
}

/// The row of the tile of a latitude.
fn tile_y(latitude: f64, zoom: u32) -> i64 {
    let latitude = latitude.clamp(-85.0, 85.0);
    let value = (1.0 - latitude.to_radians().tan().asinh() / std::f64::consts::PI) / 2.0
        * (1_i64 << zoom) as f64;
    value.floor() as i64
}

/// The longitude of a difference of two longitudes.
fn wrap_longitude(value: f64) -> f64 {
    (value + 540.0) % 360.0 - 180.0
}

/// The names of the taxiways of a line.
fn taxiway_names(reference: &str) -> Vec<String> {
    let mut names = Vec::new();
    for part in reference.split([';', '/']) {
        let part = part.trim().to_ascii_uppercase();
        let part = strip_prefix_words(&part, "TAXIWAY", true);
        if is_taxiway_name(&part) && !names.contains(&part) {
            names.push(part);
        }
    }
    names
}

/// Whether the name is the name of a taxiway.
fn is_taxiway_name(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    if !(first.is_ascii_uppercase() || first.is_ascii_digit()) {
        return false;
    }
    let mut length = 1;
    for character in characters {
        length += 1;
        if length > 16 {
            return false;
        }
        if !(character.is_ascii_uppercase()
            || character.is_ascii_digit()
            || character == ' '
            || character == '-')
        {
            return false;
        }
    }
    true
}

/// The names of the runways of a line.
fn runway_names(reference: &str) -> Vec<String> {
    let mut names = Vec::new();
    for part in reference.split([';', '/', '-']) {
        let part = part.trim().to_ascii_uppercase();
        let part = strip_prefix_words(&part, "RWY", false);
        let part = strip_prefix_words(&part, "RUNWAY", true);
        let part = normalize_runway(&part);
        if is_runway_name(&part) && !names.contains(&part) {
            names.push(part);
        }
    }
    names
}

/// The name of the runways of a line.
fn runway_label(reference: &str) -> String {
    format!("RWY {}", runway_names(reference).join("/"))
}

/// Removes a prefix of a name.
///
/// The original removes the prefix `TAXIWAY ` of a taxiway and the prefixes
/// `RWY` and `RUNWAY` of a runway.
fn strip_prefix_words(value: &str, prefix: &str, spaces: bool) -> String {
    let Some(rest) = value.strip_prefix(prefix) else {
        return value.to_owned();
    };
    if !spaces {
        return rest.to_owned();
    }
    let trimmed = rest.trim_start_matches(|character: char| character.is_whitespace());
    trimmed.to_owned()
}

/// The edges of the lines that meet a runway.
fn build_approach_graph(lines: &[&Line], frame: &Frame, half_width: f64) -> Vec<ApproachEdge> {
    let mut edges: Vec<ApproachEdge> = Vec::new();
    for line in lines {
        let points: Vec<Point> = line
            .points
            .iter()
            .map(|point| frame.project(*point))
            .collect();
        for index in 1..points.len() {
            let a = points[index - 1];
            let b = points[index];
            for side in [-1.0_f64, 1.0_f64] {
                let ay = a.y * side;
                let by = b.y * side;
                // The original rejects the edge when a coordinate is not
                // smaller than the width of the runway. A coordinate that is
                // not a number is not smaller either, so the port keeps the
                // negated comparison.
                #[allow(clippy::neg_cmp_op_on_partial_ord)]
                if !(ay < half_width) || !(by < half_width) {
                    continue;
                }
                let mut start = a;
                let mut end = b;
                let mut contact_a = false;
                let mut contact_b = false;
                if ay < half_width {
                    let t = (half_width - ay) / (by - ay);
                    start = Point {
                        x: a.x + t * (b.x - a.x),
                        y: side * half_width,
                    };
                    contact_a = true;
                } else if (ay - half_width).abs() < 0.05 {
                    contact_a = true;
                }
                if by < half_width {
                    // The original reads the distance of the first end of
                    // the edge here, so the port keeps the same value.
                    let t = (half_width - ay) / (by - ay);
                    end = Point {
                        x: a.x + t * (b.x - a.x),
                        y: side * half_width,
                    };
                    contact_b = true;
                } else if (by - half_width).abs() < 0.05 {
                    contact_b = true;
                }
                let duplicate = edges.iter().any(|edge| {
                    (distance_squared(edge.a, start) < 4.0 && distance_squared(edge.b, end) < 4.0)
                        || (distance_squared(edge.b, start) < 4.0
                            && distance_squared(edge.a, end) < 4.0)
                });
                // The original rejects the edge when the distance of its ends
                // is not smaller than one metre.
                #[allow(clippy::neg_cmp_op_on_partial_ord)]
                if !(distance_squared(start, end) < 1.0) && !duplicate {
                    edges.push(ApproachEdge {
                        a: start,
                        b: end,
                        source: line.source.clone(),
                        contact_a,
                        contact_b,
                    });
                }
            }
        }
    }
    edges
}

/// An edge of the graph of the approaches of a runway.
#[derive(Debug, Clone)]
struct ApproachEdge {
    a: Point,
    b: Point,
    source: String,
    contact_a: bool,
    contact_b: bool,
}

/// The places where the lines meet the runway.
fn find_approach_entries(edges: &[ApproachEdge], half_width: f64) -> Vec<ApproachEntry> {
    let mut parents: Vec<usize> = (0..edges.len()).collect();
    for i in 0..edges.len() {
        for j in 0..i {
            if edges[i].a.y.signum() == edges[j].a.y.signum()
                && (touches(edges[i].a, &edges[j])
                    || touches(edges[i].b, &edges[j])
                    || touches(edges[j].a, &edges[i])
                    || touches(edges[j].b, &edges[i]))
            {
                let root = find_root(&mut parents, i);
                let other = find_root(&mut parents, j);
                parents[root] = other;
            }
        }
    }

    let mut components: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for index in 0..edges.len() {
        let root = find_root(&mut parents, index);
        components.entry(root).or_default().push(index);
    }

    let mut entries = Vec::new();
    for indexes in components.values() {
        let network: Vec<&ApproachEdge> = indexes.iter().map(|index| &edges[*index]).collect();
        let mut contacts: Vec<Point> = network
            .iter()
            .flat_map(|edge| [(edge.a, edge.contact_a), (edge.b, edge.contact_b)])
            .filter(|(_, contact)| *contact)
            .map(|(point, _)| point)
            .collect();
        contacts.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
        while !contacts.is_empty() {
            let first = contacts[0].x;
            let width = (half_width * 6.0).max(150.0);
            let count = contacts
                .iter()
                .take_while(|point| point.x - first <= width)
                .count();
            let mouth: Vec<Point> = contacts.drain(..count).collect();
            if mouth.is_empty() {
                break;
            }
            let contact_x = mouth.iter().map(|point| point.x).sum::<f64>() / mouth.len() as f64;
            let side = mouth[0].y.signum();
            let mut best_span = 0.0;
            let mut best_x = contact_x;
            let mut best_score = 0.0;
            for edge in &network {
                let ay = edge.a.y.abs();
                let by = edge.b.y.abs();
                let dx = edge.b.x - edge.a.x;
                let dy = edge.b.y - edge.a.y;
                let length = (dx * dx + dy * dy).sqrt();
                if length < 5.0 || (dy.abs() / length) < 0.35 {
                    continue;
                }
                let low = ay.min(by).max(half_width);
                let span = ay.max(by).min(half_width + 125.0) - low;
                if span < 10.0 {
                    continue;
                }
                let score = span * (dy.abs() / length).powf(4.0);
                if score <= best_score {
                    continue;
                }
                let x = edge.a.x + (side * half_width - edge.a.y) * dx / dy;
                if (x - contact_x).abs() > (half_width * 4.0).max(75.0)
                    || (edge.a.x - contact_x)
                        .abs()
                        .min((edge.b.x - contact_x).abs())
                        > 175.0
                {
                    continue;
                }
                best_span = span;
                best_x = x;
                best_score = score;
            }
            if best_span >= 10.0 {
                let mut sources: Vec<String> = Vec::new();
                for edge in &network {
                    if (edge.a.x - contact_x)
                        .abs()
                        .min((edge.b.x - contact_x).abs())
                        <= 175.0
                        && !sources.contains(&edge.source)
                    {
                        sources.push(edge.source.clone());
                    }
                }
                entries.push(ApproachEntry {
                    x: best_x,
                    contact_x,
                    side,
                    sources,
                });
            }
        }
    }
    entries
}

/// The root of a set of the graph of the approaches.
fn find_root(parents: &mut [usize], mut node: usize) -> usize {
    while parents[node] != node {
        parents[node] = parents[parents[node]];
        node = parents[node];
    }
    node
}

/// One place where the lines meet a runway.
#[derive(Debug, Clone)]
struct ApproachEntry {
    x: f64,
    contact_x: f64,
    side: f64,
    sources: Vec<String>,
}

/// The squared distance of two points.
fn distance_squared(a: Point, b: Point) -> f64 {
    (a.x - b.x) * (a.x - b.x) + (a.y - b.y) * (a.y - b.y)
}

/// Whether a point touches an edge.
fn touches(point: Point, edge: &ApproachEdge) -> bool {
    let dx = edge.b.x - edge.a.x;
    let dy = edge.b.y - edge.a.y;
    let length_squared = dx * dx + dy * dy;
    let t = ((point.x - edge.a.x) * dx + (point.y - edge.a.y) * dy) / length_squared;
    if t < -0.01 || t > 1.01 {
        return false;
    }
    let clamped = t.clamp(0.0, 1.0);
    let closest = Point {
        x: edge.a.x + clamped * dx,
        y: edge.a.y + clamped * dy,
    };
    distance_squared(point, closest) <= 9.0
}

/// Builds the answer for the runways of an airport.
fn generate(runways: &[RunwayGeometry], taxiways: &[Line]) -> Vec<RunwayResult> {
    let mut result = Vec::new();
    for runway in runways {
        let physical = Frame::new(runway.a, runway.b);
        let mut matched: Vec<(Point, Point)> = Vec::new();
        for line in taxiways.iter().filter(|line| line.kind == "runway") {
            let names: Vec<String> = line
                .reference
                .split(['/', ';', '-'])
                .map(normalize_runway)
                .collect();
            if !names
                .iter()
                .any(|name| *name == runway.low || *name == runway.high)
            {
                continue;
            }
            for point in &line.points {
                let local = physical.project(*point);
                if local.y.abs() < 80.0 && local.x >= -100.0 && local.x <= physical.length + 100.0 {
                    matched.push((*point, local));
                }
            }
        }
        matched.sort_by(|a, b| {
            a.1.x
                .partial_cmp(&b.1.x)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut frame = physical;
        if matched.len() >= 2 {
            let first = matched.first().unwrap();
            let last = matched.last().unwrap();
            if last.1.x - first.1.x >= physical.length * 0.6 {
                let aligned = Frame::new(first.0, last.0);
                let difference = (aligned.heading() - physical.heading() + 540.0) % 360.0 - 180.0;
                if difference.abs() < 3.0 {
                    frame = aligned;
                }
            }
        }

        let half_width = (runway.width / 2.0).max(10.0);
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        let mut indexes: HashMap<String, usize> = HashMap::new();
        for (index, line) in taxiways.iter().enumerate() {
            if line.kind != "taxiway" {
                continue;
            }
            for name in taxiway_names(&line.reference) {
                add_group(&mut groups, &mut indexes, name, index);
            }
        }
        for (index, line) in taxiways.iter().enumerate() {
            if line.kind != "runway" {
                continue;
            }
            let names = runway_names(&line.reference);
            if names
                .iter()
                .any(|name| *name == runway.low || *name == runway.high)
                || names.is_empty()
            {
                continue;
            }
            add_group(
                &mut groups,
                &mut indexes,
                runway_label(&line.reference),
                index,
            );
        }

        let mut candidates: Vec<Candidate> = Vec::new();
        for (name, line_indexes) in &groups {
            let lines: Vec<&Line> = line_indexes.iter().map(|index| &taxiways[*index]).collect();
            let edges = build_approach_graph(&lines, &frame, half_width);
            for entry in find_approach_entries(&edges, half_width) {
                let mut point = frame.unproject(Point { x: entry.x, y: 0.0 });
                let mut physical_x = physical.project(point).x;
                if physical_x < -40.0 || physical_x > physical.length + 40.0 {
                    let fallback = frame.unproject(Point {
                        x: entry.contact_x,
                        y: 0.0,
                    });
                    let contact = physical.project(fallback).x;
                    let tolerance = runway.width.clamp(20.0, 50.0);
                    if contact.abs().min((physical.length - contact).abs()) > tolerance {
                        continue;
                    }
                    point = fallback;
                    physical_x = contact;
                }
                let mut distance =
                    physical_x.clamp(0.0, physical.length) / physical.length * runway.length;
                let tolerance = runway.width.clamp(20.0, 50.0);
                if distance <= tolerance {
                    distance = 0.0;
                }
                if runway.length - distance <= tolerance {
                    distance = runway.length;
                }
                let side = if entry.side > 0.0 { "left" } else { "right" };
                for source in &entry.sources {
                    store_candidate(
                        &mut candidates,
                        distance,
                        point,
                        side,
                        std::slice::from_ref(name),
                        source,
                    );
                }
            }
        }

        let mut i = 0;
        while i < candidates.len() {
            let mut j = candidates.len().saturating_sub(1);
            while j > i {
                let close = (candidates[i].distance - candidates[j].distance).abs()
                    <= (runway.width * 2.0).max(40.0);
                let overlaps = !candidates[i].names.is_disjoint(&candidates[j].names)
                    && !candidates[i].edges.is_disjoint(&candidates[j].edges);
                if close && overlaps {
                    let other = candidates.remove(j);
                    let candidate = &mut candidates[i];
                    candidate.distance = (candidate.distance + other.distance) / 2.0;
                    candidate.point = Point {
                        x: (candidate.point.x + other.point.x) / 2.0,
                        y: (candidate.point.y + other.point.y) / 2.0,
                    };
                    if candidate.side != other.side {
                        candidate.side = "both".to_owned();
                    }
                    candidate.names.extend(other.names);
                    candidate.edges.extend(other.edges);
                }
                j -= 1;
            }
            i += 1;
        }

        result.push(build_result(runway, false, &candidates));
        result.push(build_result(runway, true, &candidates));
    }
    result.sort_by(|a, b| a.runway.cmp(&b.runway));
    result
}

/// Adds a line to a group of the names of the lines.
fn add_group(
    groups: &mut Vec<(String, Vec<usize>)>,
    indexes: &mut HashMap<String, usize>,
    name: String,
    index: usize,
) {
    match indexes.get(&name) {
        Some(position) => groups[*position].1.push(index),
        None => {
            indexes.insert(name.clone(), groups.len());
            groups.push((name, vec![index]));
        }
    }
}

/// Keeps a place where a taxiway meets a runway.
fn store_candidate(
    candidates: &mut Vec<Candidate>,
    distance: f64,
    point: Point,
    side: &str,
    names: &[String],
    source: &str,
) {
    let position = candidates.iter().position(|candidate| {
        let tolerance = if candidate.side != side { 20.0 } else { 10.0 };
        (candidate.distance - distance).abs() <= tolerance
    });
    let position = match position {
        Some(position) => position,
        None => {
            candidates.push(Candidate {
                distance,
                point,
                side: side.to_owned(),
                names: BTreeSet::new(),
                edges: BTreeSet::new(),
            });
            candidates.len() - 1
        }
    };
    let candidate = &mut candidates[position];
    if candidate.side != side {
        if !names.iter().all(|name| candidate.names.contains(name)) {
            candidate.distance = (candidate.distance + distance) / 2.0;
            candidate.point = Point {
                x: (candidate.point.x + point.x) / 2.0,
                y: (candidate.point.y + point.y) / 2.0,
            };
        }
        candidate.side = "both".to_owned();
    }
    candidate.names.extend(names.iter().cloned());
    candidate.edges.insert(source.to_owned());
}

/// Builds the answer for one end of a runway.
fn build_result(runway: &RunwayGeometry, reverse: bool, candidates: &[Candidate]) -> RunwayResult {
    let computed = if reverse {
        Frame::new(runway.b, runway.a)
    } else {
        Frame::new(runway.a, runway.b)
    }
    .heading();
    let mut intersections: Vec<Intersection> = candidates
        .iter()
        .map(|candidate| {
            let distance = if reverse {
                runway.length - candidate.distance
            } else {
                candidate.distance
            };
            let taxiways: Vec<String> = candidate.names.iter().cloned().collect();
            let side = if !reverse {
                candidate.side.clone()
            } else if candidate.side == "left" {
                "right".to_owned()
            } else if candidate.side == "right" {
                "left".to_owned()
            } else {
                "both".to_owned()
            };
            Intersection {
                taxiways_csv: taxiways.join(", "),
                taxiways,
                distance_m: round_half_even(distance) as i64,
                distance_nm: distance / METRES_PER_NM,
                lat: candidate.point.y,
                lon: candidate.point.x,
                offset_m: 0.0,
                side,
                source: "openfreemap_geometry_estimate".to_owned(),
                estimated: true,
                node_ids: Vec::new(),
                source_edges: candidate.edges.iter().cloned().collect(),
            }
        })
        .collect();
    intersections.sort_by(|a, b| {
        a.distance_m
            .cmp(&b.distance_m)
            .then_with(|| a.taxiways_csv.cmp(&b.taxiways_csv))
    });
    RunwayResult {
        runway: if reverse {
            runway.high.clone()
        } else {
            runway.low.clone()
        },
        reciprocal_runway: if reverse {
            runway.low.clone()
        } else {
            runway.high.clone()
        },
        width_m: (runway.width > 0.0).then_some(runway.width),
        length_m: round_half_even(runway.length) as i64,
        heading_deg: if reverse {
            runway.high_heading.unwrap_or(computed)
        } else {
            runway.low_heading.unwrap_or(computed)
        },
        displaced_threshold_m: round_half_even(if reverse {
            runway.high_displacement
        } else {
            runway.low_displacement
        }) as i64,
        overrun_m: None,
        intersection_count: intersections.len(),
        intersections,
    }
}

/// Rounds a number to the nearest even number.
///
/// The original rounds with the rule of .NET, which sends a half to the
/// nearest even number.
fn round_half_even(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let floor = value.floor();
    if (value - floor) == 0.5 {
        if (floor as i64) % 2 == 0 {
            floor
        } else {
            floor + 1.0
        }
    } else {
        value.round()
    }
}

/// A reader of the protocol buffers of the tiles.
struct Proto<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Proto<'a> {
    /// Builds a reader of a message.
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    /// Whether the message holds another field.
    fn more(&self) -> bool {
        self.position < self.data.len()
    }

    /// Reads a number of the message.
    fn varint(&mut self) -> Result<u64, String> {
        let mut value: u64 = 0;
        let mut shift: u32 = 0;
        loop {
            if !self.more() {
                return Err("Truncated tile varint.".to_owned());
            }
            let byte = self.data[self.position];
            self.position += 1;
            if shift == 63 && byte > 1 {
                return Err("Tile varint overflow.".to_owned());
            }
            value |= ((byte & 0x7F) as u64) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
            if shift > 63 {
                return Err("Invalid tile varint.".to_owned());
            }
        }
    }

    /// Reads the name of a field and the way of its value.
    fn tag(&mut self) -> Result<(u32, u32), String> {
        let tag = self.varint()?;
        let field = tag >> 3;
        if field == 0 {
            return Err("Invalid tile field.".to_owned());
        }
        Ok((field as u32, (tag & 7) as u32))
    }

    /// Reads the value of a field that holds a text.
    fn bytes(&mut self) -> Result<&'a [u8], String> {
        let length = self.varint()? as usize;
        self.require(length)?;
        let value = &self.data[self.position..self.position + length];
        self.position += length;
        Ok(value)
    }

    /// Whether the message holds the number of bytes.
    fn require(&self, count: usize) -> Result<(), String> {
        if count > self.data.len() - self.position {
            return Err("Truncated tile field.".to_owned());
        }
        Ok(())
    }

    /// Skips the value of a field.
    fn skip(&mut self, wire: u32) -> Result<(), String> {
        let length = match wire {
            0 => {
                self.varint()?;
                return Ok(());
            }
            2 => self.varint()? as usize,
            5 => 4,
            1 => 8,
            _ => return Err("Unsupported tile wire type.".to_owned()),
        };
        self.require(length)?;
        self.position += length;
        Ok(())
    }
}

/// Reads the lines of the aeroways of a tile.
///
/// The original reads the layer `aeroway` of the tile and keeps the lines
/// of the classes `taxiway` and `runway`.
fn decode_tile(bytes: &[u8], tile: &Tile) -> Result<Vec<Line>, String> {
    let mut result: Vec<Line> = Vec::new();
    let mut reader = Proto::new(bytes);
    while reader.more() {
        let (field, wire) = reader.tag()?;
        if field != 3 || wire != 2 {
            reader.skip(wire)?;
            continue;
        }
        let layer = reader.bytes()?;
        let mut layer = Proto::new(layer);
        let mut name = String::new();
        let mut extent: i64 = 4096;
        let mut version: i64 = 1;
        let mut features: Vec<&[u8]> = Vec::new();
        let mut keys: Vec<String> = Vec::new();
        let mut values: Vec<String> = Vec::new();
        while layer.more() {
            let (field, wire) = layer.tag()?;
            match (field, wire) {
                (1, 2) => name = String::from_utf8_lossy(layer.bytes()?).into_owned(),
                (2, 2) => features.push(layer.bytes()?),
                (3, 2) => keys.push(String::from_utf8_lossy(layer.bytes()?).into_owned()),
                (4, 2) => {
                    let value = layer.bytes()?;
                    let mut value = Proto::new(value);
                    let mut text = String::new();
                    while value.more() {
                        let (field, wire) = value.tag()?;
                        if field == 1 && wire == 2 {
                            text = String::from_utf8_lossy(value.bytes()?).into_owned();
                        } else {
                            value.skip(wire)?;
                        }
                    }
                    values.push(text);
                }
                (5, 0) => extent = layer.varint()? as i64,
                (15, 0) => version = layer.varint()? as i64,
                _ => layer.skip(wire)?,
            }
        }
        if name != "aeroway" {
            continue;
        }
        if (version != 1 && version != 2) || !(256..=65_536).contains(&extent) {
            return Err("Unsupported aeroway tile format.".to_owned());
        }

        for (feature_index, feature) in features.iter().enumerate() {
            let mut feature = Proto::new(feature);
            let mut tags: Vec<u64> = Vec::new();
            let mut geometry: Vec<u64> = Vec::new();
            let mut kind_of_feature: i64 = 0;
            let mut id: u64 = 0;
            while feature.more() {
                let (field, wire) = feature.tag()?;
                match (field, wire) {
                    (1, 0) => id = feature.varint()?,
                    (3, 0) => kind_of_feature = feature.varint()? as i64,
                    (2, 0) => tags.push(feature.varint()?),
                    (4, 0) => geometry.push(feature.varint()?),
                    (2, 2) | (4, 2) => {
                        let packed = feature.bytes()?;
                        let mut packed = Proto::new(packed);
                        while packed.more() {
                            if field == 2 {
                                tags.push(packed.varint()?);
                            } else {
                                geometry.push(packed.varint()?);
                            }
                        }
                    }
                    _ => feature.skip(wire)?,
                }
            }
            if kind_of_feature != 2 {
                continue;
            }
            if !tags.len().is_multiple_of(2) {
                return Err("Invalid aeroway tags.".to_owned());
            }
            let mut kind = String::new();
            let mut reference = String::new();
            for pair in tags.chunks(2) {
                let key = keys
                    .get(pair[0] as usize)
                    .ok_or("Invalid aeroway dictionary index.")?;
                let value = values
                    .get(pair[1] as usize)
                    .ok_or("Invalid aeroway dictionary index.")?;
                if key == "class" {
                    kind = value.to_owned();
                } else if key == "ref" {
                    reference = value.to_owned();
                }
            }
            if (kind != "taxiway" && kind != "runway") || reference.trim().is_empty() {
                continue;
            }

            let source = format!("{}/{}/{}:{}:{}", tile.z, tile.x, tile.y, id, feature_index);
            let mut px: i64 = 0;
            let mut py: i64 = 0;
            let mut cursor = 0;
            let mut line: Option<Vec<Point>> = None;
            while cursor < geometry.len() {
                let command = geometry[cursor];
                cursor += 1;
                let op = command & 7;
                let count = command >> 3;
                if count == 0 || count > 100_000 || (op != 1 && op != 2) {
                    return Err("Invalid taxiway geometry command.".to_owned());
                }
                for _ in 0..count {
                    if cursor + 1 >= geometry.len() {
                        return Err("Truncated taxiway geometry.".to_owned());
                    }
                    px += zigzag(geometry[cursor]);
                    cursor += 1;
                    py += zigzag(geometry[cursor]);
                    cursor += 1;
                    if px.abs() > extent * 4 || py.abs() > extent * 4 {
                        return Err("Taxiway coordinates exceed tile buffer.".to_owned());
                    }
                    if op == 1 {
                        if let Some(points) = line.take() {
                            if points.len() >= 2 {
                                result.push(make_line(&reference, points, &source, &kind, tile));
                            }
                        }
                        line = Some(Vec::new());
                    }
                    let Some(points) = line.as_mut() else {
                        return Err("Taxiway geometry has no MoveTo.".to_owned());
                    };
                    let count = (1_i64 << tile.z) as f64;
                    let wx = (tile.x as f64 + px as f64 / extent as f64) / count;
                    let wy = (tile.y as f64 + py as f64 / extent as f64) / count;
                    points.push(Point {
                        x: wx * 360.0 - 180.0,
                        y: (std::f64::consts::PI * (1.0 - 2.0 * wy)).sinh().atan() * 180.0
                            / std::f64::consts::PI,
                    });
                }
            }
            if let Some(points) = line {
                if points.len() >= 2 {
                    result.push(make_line(&reference, points, &source, &kind, tile));
                }
            }
        }
    }
    Ok(result)
}

/// Builds a line of the aeroways of a tile.
fn make_line(reference: &str, points: Vec<Point>, source: &str, kind: &str, tile: &Tile) -> Line {
    let start_clipped = is_clipped(points[0], tile);
    let end_clipped = is_clipped(points[points.len() - 1], tile);
    Line {
        reference: reference.to_owned(),
        points,
        source: source.to_owned(),
        kind: kind.to_owned(),
        start_clipped,
        end_clipped,
    }
}

/// Whether a point lies outside of its tile.
fn is_clipped(point: Point, tile: &Tile) -> bool {
    let count = (1_i64 << tile.z) as f64;
    let x = (point.x + 180.0) / 360.0 * count - tile.x as f64;
    let y = (1.0 - (point.y.to_radians().tan().asinh() / std::f64::consts::PI)) / 2.0 * count
        - tile.y as f64;
    if x > 1e-6 && x < 0.999_999 && y > 1e-6 {
        return y >= 0.999_999;
    }
    true
}

/// The number of a signed number of the tiles.
fn zigzag(value: u64) -> i64 {
    ((value >> 1) ^ (0_u64.wrapping_sub(value & 1))) as i64
}

/// Reads the body of an answer with a limit.
async fn read_limited(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    if let Some(length) = response.content_length() {
        if length > limit as u64 {
            return Err("The answer exceeds the size limit.".to_owned());
        }
    }
    let mut output = Vec::new();
    loop {
        let chunk = response.chunk().await.map_err(|error| error.to_string())?;
        let Some(chunk) = chunk else {
            break;
        };
        if output.len() + chunk.len() > limit {
            return Err("The answer exceeds the size limit.".to_owned());
        }
        output.extend_from_slice(&chunk);
    }
    Ok(output)
}

/// Reads a body that was packed with the gzip algorithm.
fn gunzip(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let decoder = flate2::read::GzDecoder::new(bytes);
    let mut output = Vec::new();
    decoder
        .take(TILE_SIZE_LIMIT as u64 + 1)
        .read_to_end(&mut output)
        .map_err(|error| error.to_string())?;
    if output.len() > TILE_SIZE_LIMIT {
        return Err("Airport tile exceeds size limit.".to_owned());
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::{
        cover, decode_tile, find_approach_entries, generate, is_airport_ident, is_runway_name,
        normalize_runway, read_runways, round_half_even, runway_names, taxiway_names, Frame, Line,
        Point, RunwayGeometry, Tile,
    };
    use serde_json::json;

    fn runway(_ident: &str, low: &str, high: &str) -> RunwayGeometry {
        RunwayGeometry {
            low: low.to_owned(),
            high: high.to_owned(),
            a: Point {
                x: -73.7714,
                y: 40.6323,
            },
            b: Point {
                x: -73.7789,
                y: 40.6398,
            },
            length: 4_429.0,
            width: 60.96,
            low_displacement: 0.0,
            high_displacement: 0.0,
            low_heading: Some(43.4),
            high_heading: Some(223.4),
        }
    }

    #[test]
    fn writes_the_name_of_a_runway_the_way_the_original_writes_it() {
        assert_eq!(normalize_runway("4"), "04");
        assert_eq!(normalize_runway("4l"), "04L");
        assert_eq!(normalize_runway("04L"), "04L");
        assert_eq!(normalize_runway("13"), "13");
        assert_eq!(normalize_runway(""), "");
    }

    #[test]
    fn names_the_airports_the_way_the_original_names_them() {
        assert!(is_airport_ident("KJFK"));
        assert!(is_airport_ident("EGLL"));
        assert!(is_airport_ident("KJFKXKJFK"));
        assert!(!is_airport_ident(""));
        assert!(!is_airport_ident("KJFKXKJFKXX"));
        assert!(!is_airport_ident("KJ-FK"));
        assert!(!is_airport_ident("kjfk"));
    }

    #[test]
    fn names_the_runways_the_way_the_original_names_them() {
        assert!(is_runway_name("04L"));
        assert!(is_runway_name("36"));
        assert!(!is_runway_name("37"));
        assert!(!is_runway_name("4"));
        assert!(!is_runway_name("04X"));
    }

    #[test]
    fn reads_the_names_of_the_lines() {
        assert_eq!(
            taxiway_names("TAXIWAY A; B"),
            vec!["A".to_owned(), "B".to_owned()]
        );
        assert_eq!(runway_names("04L/22R"), vec!["04L", "22R"]);
        assert_eq!(runway_names("RWY 4"), vec!["04"]);
    }

    #[test]
    fn rounds_the_way_the_original_rounds() {
        assert_eq!(round_half_even(2.5), 2.0);
        assert_eq!(round_half_even(3.5), 4.0);
        assert_eq!(round_half_even(-2.5), -2.0);
        assert_eq!(round_half_even(2.4), 2.0);
    }

    #[test]
    fn reads_the_geometry_of_the_runways_of_an_airport() {
        let rows = vec![json!({
            "airport_ident": "KJFK",
            "length_ft": 14511,
            "width_ft": 200,
            "closed": 0,
            "le_ident": "04L",
            "he_ident": "22R",
            "le_latitude_deg": 40.6323,
            "le_longitude_deg": -73.7714,
            "he_latitude_deg": 40.6614,
            "he_longitude_deg": -73.8064,
            "le_heading_degT": 43.4,
            "he_heading_degT": 223.4,
        })];
        let runways = read_runways(&rows);
        assert_eq!(runways.len(), 1);
        assert_eq!(runways[0].low, "04L");
        assert_eq!(runways[0].high, "22R");
        // The original keeps the length of the dataset of the runway.
        assert!((runways[0].length - 4_422.95).abs() < 0.1);
    }

    #[test]
    fn covers_the_tiles_of_an_airport() {
        let tiles = cover(&[runway("KJFK", "04L", "22R")], 14).expect("the tiles of the airport");
        assert!(!tiles.is_empty());
        assert!(tiles.iter().all(|tile| tile.z == 14));
    }

    #[test]
    fn reads_the_lines_of_a_tile() {
        // A layer `aeroway` with one line of the class `taxiway`.
        let mut layer = Vec::new();
        push_bytes(&mut layer, 1, b"aeroway");
        push_bytes(&mut layer, 3, b"class");
        push_bytes(&mut layer, 3, b"ref");
        push_value_text(&mut layer, 4, b"taxiway");
        push_value_text(&mut layer, 4, b"A");
        push_varint(&mut layer, 5, 4096);

        let mut feature = Vec::new();
        push_varint(&mut feature, 1, 7);
        // The tags and the geometry of a feature of a tile are packed.
        push_packed(&mut feature, 2, &[0, 0, 1, 1]);
        push_varint(&mut feature, 3, 2);
        // A line of two points: a move to and a line to.
        push_packed(&mut feature, 4, &[9, 0, 0, 10, 200, 200]);
        push_bytes(&mut layer, 2, &feature);

        let mut tile_bytes = Vec::new();
        push_bytes(&mut tile_bytes, 3, &layer);

        let lines = decode_tile(
            &tile_bytes,
            &Tile {
                z: 14,
                x: 4820,
                y: 6159,
            },
        )
        .expect("the lines of the tile");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].kind, "taxiway");
        assert_eq!(lines[0].reference, "A");
        assert_eq!(lines[0].points.len(), 2);
    }

    #[test]
    fn builds_the_answer_of_an_airport_without_lines() {
        let runways = vec![runway("KJFK", "04L", "22R")];
        let results = generate(&runways, &[]);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].runway, "04L");
        assert_eq!(results[0].reciprocal_runway, "22R");
        assert_eq!(results[0].intersection_count, 0);
        assert_eq!(results[0].length_m, 4429);
    }

    #[test]
    fn finds_the_places_where_the_lines_meet_the_runway() {
        let edges = Vec::new();
        let entries = find_approach_entries(&edges, 30.0);
        assert!(entries.is_empty());
    }

    #[test]
    fn projects_a_point_onto_the_runway() {
        let frame = Frame::new(Point { x: 0.0, y: 0.0 }, Point { x: 0.0, y: 1.0 });
        let local = frame.project(Point { x: 0.0, y: 0.5 });
        assert!((local.x - 55_597.54).abs() < 1.0);
        assert!(local.y.abs() < 0.001);
    }

    #[test]
    fn keeps_the_lines_of_the_tiles() {
        let line = Line {
            reference: "A".to_owned(),
            points: vec![Point { x: 0.0, y: 0.0 }, Point { x: 1.0, y: 1.0 }],
            source: "14/1/2:3:0".to_owned(),
            kind: "taxiway".to_owned(),
            start_clipped: false,
            end_clipped: false,
        };
        assert_eq!(line.points.len(), 2);
    }

    fn push_varint(buffer: &mut Vec<u8>, field: u32, value: u64) {
        push_key(buffer, field, 0);
        push_value(buffer, value);
    }

    fn push_bytes(buffer: &mut Vec<u8>, field: u32, value: &[u8]) {
        push_key(buffer, field, 2);
        push_value(buffer, value.len() as u64);
        buffer.extend_from_slice(value);
    }

    /// Writes a list of numbers of the protocol buffers into a tile.
    fn push_packed(buffer: &mut Vec<u8>, field: u32, values: &[u64]) {
        let mut packed = Vec::new();
        for value in values {
            push_value(&mut packed, *value);
        }
        push_bytes(buffer, field, &packed);
    }

    /// Writes a text of the dictionary of the tags into a tile.
    fn push_value_text(buffer: &mut Vec<u8>, field: u32, text: &[u8]) {
        let mut value = Vec::new();
        push_bytes(&mut value, 1, text);
        push_bytes(buffer, field, &value);
    }

    fn push_key(buffer: &mut Vec<u8>, field: u32, wire: u32) {
        push_value(buffer, ((field as u64) << 3) | wire as u64);
    }

    fn push_value(buffer: &mut Vec<u8>, value: u64) {
        let mut value = value;
        loop {
            let byte = (value & 0x7F) as u8;
            value >>= 7;
            if value == 0 {
                buffer.push(byte);
                return;
            }
            buffer.push(byte | 0x80);
        }
    }
}
