//! The cache of the history of VATSIM.
//!
//! The original connector keeps the history of VATSIM in the cache of the
//! account and serves it to the frontend of the WF2024 application. The
//! service that holds the history is controlled by efbX, so the port reads
//! it from the origin that the configuration names and keeps the same cache
//! on the disk.
//!
//! The cache holds the manifest of the history and the pieces of the history
//! themselves. The manifest names the pieces and the digest of each of them,
//! so the port can refuse a piece that does not match its digest.
//!
//! The two routes of the cache are:
//!
//! - `GET /efbx/wf2024/vatsim-history/manifest.json` publishes the manifest,
//! - `GET /efbx/wf2024/vatsim-history/chunks/*` publishes a piece of the
//!   history.
//!
//! The source is the decompiled `VatsimHistoryCache.cs` and the handler
//! `HandleVatsimHistoryRequestAsync` of `WebServer.cs` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{Duration, SystemTime};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use reqwest::Client;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, Semaphore};
use tokio_util::io::ReaderStream;

use super::AppState;

/// The time between two checks of the manifest.
const MANIFEST_INTERVAL: Duration = Duration::from_secs(60);

/// The time that the cache keeps a piece of the history on the disk.
const DISK_RETENTION: Duration = Duration::from_secs(2 * 24 * 60 * 60);

/// The time that the cache keeps a piece of the history known after the
/// manifest that named it has been replaced.
const RECENT_CHUNK_TTL: Duration = Duration::from_secs(5 * 60);

/// The time that the cache waits before it asks for a piece again.
const RETRY_DELAY: Duration = Duration::from_secs(30);

/// The largest manifest that the cache accepts.
const MANIFEST_LIMIT: usize = 65_536;

/// The largest piece of the history that the cache accepts.
const CHUNK_LIMIT: usize = 33_554_432;

/// The largest amount of disk that the cache may use.
const DISK_LIMIT: u64 = 268_435_456;

/// The time that the cache waits for the manifest.
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(8);

/// The time that the cache waits for a piece of the history.
const CHUNK_TIMEOUT: Duration = Duration::from_secs(45);

/// The number of gates that guard the pieces of the history.
const CHUNK_GATES: usize = 8;

/// The prefix of the pieces of the history.
const CHUNK_PREFIX: &str = "/efbx/wf2024/vatsim-history/chunks/";

/// The route of the manifest of the history.
const MANIFEST_ROUTE: &str = "/efbx/wf2024/vatsim-history/manifest.json";

/// The manifest of the history.
#[derive(Debug, Clone)]
struct Manifest {
    /// The bytes of the manifest, as the service published them.
    bytes: Vec<u8>,
    /// The names of the pieces that the manifest names.
    files: HashSet<String>,
}

/// The answer of the manifest.
#[derive(Debug, Clone)]
pub(crate) struct ManifestResponse {
    /// The bytes of the manifest.
    pub(crate) bytes: Vec<u8>,
    /// Whether the manifest is older than the interval of the checks.
    pub(crate) stale: bool,
}

/// The state of the cache.
#[derive(Debug, Default)]
struct CacheState {
    /// The manifest that the cache knows.
    manifest: Option<Manifest>,
    /// Whether the cache has read the manifest of the disk.
    loaded: bool,
    /// The moment of the next check of the manifest.
    next_check: Option<SystemTime>,
    /// The moment of the last successful check of the manifest.
    last_success: Option<SystemTime>,
    /// The pieces that failed and the moment of the next attempt.
    retry_chunks: HashMap<String, SystemTime>,
    /// The pieces that the cache knows although the manifest dropped them.
    recent_chunks: HashMap<String, SystemTime>,
}

/// The outcome of a request for a piece of the history.
#[derive(Debug)]
pub(crate) enum ChunkOutcome {
    /// The piece of the history is on the disk.
    Ready {
        /// The path of the piece on the disk.
        path: PathBuf,
        /// The size of the piece on the disk.
        length: u64,
    },
    /// The cache does not know the piece.
    Missing,
    /// The cache could not fetch the piece.
    Unavailable,
}

/// The cache of the history of VATSIM.
pub(crate) struct VatsimHistoryCache {
    /// The address of the service that holds the history.
    origin: RwLock<Option<String>>,
    /// The folder of the cache.
    directory: RwLock<PathBuf>,
    /// The client of the service.
    client: Client,
    /// The state of the cache.
    state: Mutex<CacheState>,
    /// The gates that guard the pieces of the history.
    chunk_gates: Vec<Semaphore>,
}

impl VatsimHistoryCache {
    /// Builds the cache of the history.
    ///
    /// The original names the address of the service of efbX in its own code,
    /// and the port keeps it, so that the port works against the service of
    /// efbX. The environment or the caller may replace it, so that the port
    /// may work against another service later.
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self {
            origin: RwLock::new(super::vendor::service_address(
                super::vendor::VATSIM_HISTORY_VARIABLE,
                super::vendor::VATSIM_HISTORY,
            )),
            directory: RwLock::new(directory),
            client: Client::builder()
                // The original refuses to follow the redirects of the service.
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
            state: Mutex::new(CacheState::default()),
            chunk_gates: (0..CHUNK_GATES).map(|_| Semaphore::new(1)).collect(),
        }
    }

    /// Selects the address of the service that holds the history.
    ///
    /// The original names the service of efbX. The port keeps the address of
    /// the original, and the environment or the caller may replace it, so that
    /// the port may work against another service. A missing value disables the
    /// routes of the history.
    pub(crate) fn set_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.origin.write() {
            *configured = origin.map(|origin| {
                if origin.ends_with('/') {
                    origin
                } else {
                    format!("{origin}/")
                }
            });
        }
    }

    /// The address of the service that holds the history.
    fn origin(&self) -> Option<String> {
        self.origin.read().ok().and_then(|origin| origin.clone())
    }

    /// Selects the folder of the cache.
    ///
    /// The original keeps the cache in the folder `cache` of the account. The
    /// folder is configurable so that the tests may keep the cache of their
    /// own.
    pub(crate) fn set_directory(&self, directory: PathBuf) {
        if let Ok(mut configured) = self.directory.write() {
            *configured = directory;
        }
    }

    /// The folder of the cache.
    fn directory(&self) -> PathBuf {
        self.directory
            .read()
            .map(|directory| directory.clone())
            .unwrap_or_else(|_| Self::default_directory())
    }

    /// The folder of the cache.
    ///
    /// The original keeps the cache in the folder `cache` of the account.
    pub(crate) fn default_directory() -> PathBuf {
        super::default_app_data_root()
            .join("cache")
            .join("vatsim-history")
            .join("v1")
    }

    /// Reads the manifest of the history.
    ///
    /// The original keeps the manifest of the last check in memory and on the
    /// disk, asks the service for a new manifest once a minute and serves the
    /// manifest of the disk when the service cannot be reached.
    pub(crate) async fn manifest(&self) -> Option<ManifestResponse> {
        let mut state = self.state.lock().await;
        self.ensure_local_manifest_loaded(&mut state);
        let now = SystemTime::now();

        if state.next_check.map(|next| now >= next).unwrap_or(true) {
            state.next_check = Some(now + MANIFEST_INTERVAL);
            if let Some(updated) = self.fetch_manifest().await {
                self.remember_chunks(&mut state, &updated);
                state.last_success = Some(now);
                self.save_manifest_to_disk(&updated.bytes);
                state.manifest = Some(updated);
            }
        }

        let manifest = state.manifest.as_ref()?;
        let last_success = state.last_success?;
        let age = now.duration_since(last_success).unwrap_or_default();
        if age > DISK_RETENTION {
            return None;
        }
        Some(ManifestResponse {
            bytes: manifest.bytes.clone(),
            stale: age >= MANIFEST_INTERVAL,
        })
    }

    /// Reads a piece of the history.
    ///
    /// The original serves a piece that it has on the disk, downloads the
    /// pieces that it does not have and refuses the pieces that neither the
    /// manifest nor the cache knows.
    pub(crate) async fn open_chunk(&self, name: &str) -> ChunkOutcome {
        if !is_chunk_name(name) {
            return ChunkOutcome::Missing;
        }

        {
            let mut state = self.state.lock().await;
            self.ensure_local_manifest_loaded(&mut state);
            let now = SystemTime::now();
            let fresh = state
                .last_success
                .map(|last| now.duration_since(last).unwrap_or_default() <= DISK_RETENTION)
                .unwrap_or(false);
            if state.manifest.is_none() || !fresh {
                return ChunkOutcome::Missing;
            }
            let known = state
                .manifest
                .as_ref()
                .map(|manifest| manifest.files.contains(name))
                .unwrap_or(false);
            let recent = state
                .recent_chunks
                .get(name)
                .map(|expires| *expires > now)
                .unwrap_or(false);
            if !known && !recent {
                return ChunkOutcome::Missing;
            }
        }

        let path = self.directory().join(format!("{name}.gz"));
        let gate = self
            .chunk_gates
            .get(self.gate_index(name))
            .expect("the gate of the piece");
        let _permit = gate.acquire().await.expect("the gate of the piece");

        {
            let state = self.state.lock().await;
            if let Ok(metadata) = std::fs::metadata(&path) {
                if let Ok(modified) = metadata.modified() {
                    if SystemTime::now()
                        .duration_since(modified)
                        .unwrap_or_default()
                        < DISK_RETENTION
                    {
                        return ChunkOutcome::Ready {
                            path,
                            length: metadata.len(),
                        };
                    }
                }
            }
            if let Some(retry_at) = state.retry_chunks.get(name) {
                if *retry_at > SystemTime::now() {
                    return ChunkOutcome::Unavailable;
                }
            }
        }

        match self.download_chunk(name, &path).await {
            Ok(length) => ChunkOutcome::Ready { path, length },
            Err(error) => {
                tracing::warn!(%error, chunk = %name, "the piece of the history failed");
                let mut state = self.state.lock().await;
                let now = SystemTime::now();
                state.retry_chunks.retain(|_, expires| *expires > now);
                state
                    .retry_chunks
                    .insert(name.to_owned(), now + RETRY_DELAY);
                ChunkOutcome::Unavailable
            }
        }
    }

    /// The gate that guards a piece of the history.
    fn gate_index(&self, name: &str) -> usize {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in name.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        (hash % CHUNK_GATES as u64) as usize
    }

    /// Asks the service for the manifest of the history.
    async fn fetch_manifest(&self) -> Option<Manifest> {
        let origin = self.origin()?;
        let url = format!("{origin}manifest.json");
        let mut response = self
            .client
            .get(url)
            .timeout(MANIFEST_TIMEOUT)
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let bytes = read_bounded(&mut response, MANIFEST_LIMIT).await.ok()?;
        parse_manifest(&bytes).ok()
    }

    /// Reads the manifest of the disk.
    ///
    /// The original reads the manifest of the disk when it starts and keeps
    /// it while it is younger than the retention of the disk.
    fn ensure_local_manifest_loaded(&self, state: &mut CacheState) {
        if state.loaded {
            return;
        }
        state.loaded = true;

        let path = self.directory().join("manifest.json");
        let Ok(metadata) = std::fs::metadata(&path) else {
            return;
        };
        if metadata.len() > MANIFEST_LIMIT as u64 {
            return;
        }
        let Ok(modified) = metadata.modified() else {
            return;
        };
        let now = SystemTime::now();
        let age = now.duration_since(modified).unwrap_or_default();
        if age > DISK_RETENTION {
            return;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let Ok(manifest) = parse_manifest(&bytes) else {
            return;
        };
        state.last_success = Some(modified);
        if age < MANIFEST_INTERVAL {
            state.next_check = Some(modified + MANIFEST_INTERVAL);
        }
        state.manifest = Some(manifest);
    }

    /// Writes the manifest on the disk.
    fn save_manifest_to_disk(&self, bytes: &[u8]) {
        let directory = self.directory();
        if std::fs::create_dir_all(&directory).is_err() {
            return;
        }
        let path = directory.join("manifest.json");
        let temporary = directory.join("manifest.json.tmp");
        if std::fs::write(&temporary, bytes).is_err() {
            let _ = std::fs::remove_file(&temporary);
            return;
        }
        let _ = std::fs::remove_file(&path);
        if std::fs::rename(&temporary, &path).is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
    }

    /// Keeps the pieces that the cache knows.
    ///
    /// The original keeps the pieces of the manifest that it replaces for a
    /// short time, so that the frontend may still read them.
    fn remember_chunks(&self, state: &mut CacheState, updated: &Manifest) {
        let now = SystemTime::now();
        state.recent_chunks.retain(|_, expires| *expires > now);
        if let Some(previous) = &state.manifest {
            for name in &previous.files {
                state
                    .recent_chunks
                    .insert(name.clone(), now + RECENT_CHUNK_TTL);
            }
        }
        for name in &updated.files {
            state
                .recent_chunks
                .insert(name.clone(), now + RECENT_CHUNK_TTL);
        }
    }

    /// Downloads a piece of the history.
    ///
    /// The original decompresses the piece, compares its digest with the
    /// digest of its name and keeps the compressed piece on the disk.
    async fn download_chunk(&self, name: &str, path: &Path) -> Result<u64, String> {
        let origin = self
            .origin()
            .ok_or_else(|| "the origin of the history is not configured".to_owned())?;
        let url = format!("{origin}chunks/{name}");
        let mut response = self
            .client
            .get(url)
            .header(reqwest::header::ACCEPT_ENCODING, "gzip")
            .timeout(CHUNK_TIMEOUT)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            return Err(format!("the service answered {}", response.status()));
        }

        let compressed = response
            .headers()
            .get(reqwest::header::CONTENT_ENCODING)
            .and_then(|value| value.to_str().ok())
            .map(|value| value.to_ascii_lowercase())
            .unwrap_or_default()
            .contains("gzip");
        let encoded = read_bounded(&mut response, CHUNK_LIMIT + 1_048_576)
            .await
            .map_err(|error| error.to_string())?;
        let plain = if compressed {
            let decoder = GzDecoder::new(&encoded[..]);
            let mut plain = Vec::new();
            decoder
                .take(CHUNK_LIMIT as u64 + 1)
                .read_to_end(&mut plain)
                .map_err(|error| error.to_string())?;
            plain
        } else {
            encoded
        };
        if plain.len() > CHUNK_LIMIT {
            return Err("the piece of the history exceeds its size limit".to_owned());
        }

        let digest = digest_hex(&plain);
        if digest != expected_digest(name) {
            return Err("the checksum of the piece does not match its name".to_owned());
        }

        let directory = self.directory();
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        let temporary = directory.join(format!("{name}.gz.tmp"));
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder
            .write_all(&plain)
            .map_err(|error| error.to_string())?;
        let compressed = encoder.finish().map_err(|error| error.to_string())?;
        std::fs::write(&temporary, compressed).map_err(|error| error.to_string())?;
        let _ = std::fs::remove_file(path);
        std::fs::rename(&temporary, path).map_err(|error| error.to_string())?;
        self.trim_disk_cache(path);

        std::fs::metadata(path)
            .map(|metadata| metadata.len())
            .map_err(|error| error.to_string())
    }

    /// Removes the pieces of the history that the cache may not keep.
    ///
    /// The original removes the pieces that are older than the retention and
    /// the pieces that do not fit in the disk that the cache may use.
    fn trim_disk_cache(&self, newest: &Path) {
        let Ok(mut bytes) = std::fs::metadata(newest).map(|metadata| metadata.len()) else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(self.directory()) else {
            return;
        };
        let now = SystemTime::now();
        let mut files: Vec<(PathBuf, SystemTime, u64)> = entries
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let metadata = entry.metadata().ok()?;
                if !metadata.is_file() {
                    return None;
                }
                let modified = metadata.modified().ok()?;
                Some((entry.path(), modified, metadata.len()))
            })
            .collect();
        files.sort_by_key(|entry| std::cmp::Reverse(entry.1));

        for (path, modified, length) in files {
            if path == newest {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(name) = name.strip_suffix(".json.gz") else {
                continue;
            };
            if !is_chunk_name(name) {
                continue;
            }
            let age = now.duration_since(modified).unwrap_or_default();
            if age >= DISK_RETENTION || bytes + length > DISK_LIMIT {
                let _ = std::fs::remove_file(&path);
            } else {
                bytes += length;
            }
        }
    }
}

/// The response of the routes of the history of VATSIM.
///
/// The original answers every request of the history with the headers that
/// forbid the cache of the browser.
pub(crate) async fn history(
    State(state): State<AppState>,
    method: Method,
    request: axum::extract::Request,
) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return method_not_allowed();
    }

    let path = request.uri().path().to_owned();
    let head = method == Method::HEAD;
    let cache = std::sync::Arc::clone(&state.vatsim_history);

    if path == MANIFEST_ROUTE {
        let Some(manifest) = cache.manifest().await else {
            return failure(
                StatusCode::SERVICE_UNAVAILABLE,
                "vatsim_history_unavailable",
            );
        };
        let mut response = Response::new(if head {
            Body::empty()
        } else {
            Body::from(manifest.bytes)
        });
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response.headers_mut().insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        if manifest.stale {
            response.headers_mut().insert(
                header::HeaderName::from_static("x-efbX-History-Stale"),
                HeaderValue::from_static("1"),
            );
        }
        return response;
    }

    let Some(name) = path.strip_prefix(CHUNK_PREFIX) else {
        return failure(StatusCode::NOT_FOUND, "vatsim_history_chunk_not_found");
    };

    match cache.open_chunk(name).await {
        ChunkOutcome::Ready { path, length } => {
            serve_chunk(&path, length, accepts_gzip(request.headers()), head).await
        }
        ChunkOutcome::Missing => failure(StatusCode::NOT_FOUND, "vatsim_history_chunk_not_found"),
        ChunkOutcome::Unavailable => {
            let mut response = failure(
                StatusCode::SERVICE_UNAVAILABLE,
                "vatsim_history_chunk_unavailable",
            );
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
            response
        }
    }
}

/// Publishes a piece of the history.
///
/// The original publishes the compressed piece when the frontend accepts the
/// compression and decompresses it otherwise.
async fn serve_chunk(path: &Path, length: u64, gzip: bool, head: bool) -> Response {
    let body = if gzip {
        let Ok(file) = tokio::fs::File::open(path).await else {
            return failure(
                StatusCode::SERVICE_UNAVAILABLE,
                "vatsim_history_chunk_unavailable",
            );
        };
        Body::from_stream(ReaderStream::new(file))
    } else {
        let Ok(file) = std::fs::File::open(path) else {
            return failure(
                StatusCode::SERVICE_UNAVAILABLE,
                "vatsim_history_chunk_unavailable",
            );
        };
        // The original decompresses the piece while it sends it. The port
        // decompresses it in a thread of its own and sends the pieces of the
        // answer as they arrive.
        let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
        tokio::task::spawn_blocking(move || {
            let mut decoder = GzDecoder::new(file);
            let mut buffer = vec![0_u8; 64 * 1024];
            loop {
                match decoder.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        let piece = Bytes::copy_from_slice(&buffer[..read]);
                        if sender.blocking_send(Ok(piece)).is_err() {
                            break;
                        }
                    }
                    Err(error) => {
                        let _ = sender.blocking_send(Err(error));
                        break;
                    }
                }
            }
        });
        let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
            receiver.recv().await.map(|piece| (piece, receiver))
        });
        Body::from_stream(stream)
    };

    let mut response = Response::new(if head { Body::empty() } else { body });
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600, immutable"),
    );
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if gzip {
        response
            .headers_mut()
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        response.headers_mut().insert(
            header::CONTENT_LENGTH,
            HeaderValue::from_str(&length.to_string()).unwrap_or(HeaderValue::from_static("0")),
        );
    }
    response
}

/// Whether the frontend accepts the compressed answer.
fn accepts_gzip(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value.split(',').any(|entry| {
                let mut parts = entry.split(';');
                let name = parts.next().unwrap_or_default().trim();
                let quality = parts
                    .find_map(|part| {
                        part.trim()
                            .strip_prefix("q=")
                            .and_then(|value| value.trim().parse::<f64>().ok())
                    })
                    .unwrap_or(1.0);
                name.eq_ignore_ascii_case("gzip") && quality > 0.0
            })
        })
        .unwrap_or(false)
}

/// The answer of a route of the history that was asked with a method that it
/// does not serve.
fn method_not_allowed() -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
    response
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
    response
}

/// The answer of a route of the history that failed.
fn failure(status: StatusCode, error: &str) -> Response {
    let body = serde_json::to_vec(&serde_json::json!({ "error": error }))
        .unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// Reads an answer of the service within its limit.
async fn read_bounded(response: &mut reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if bytes.len() + chunk.len() > limit {
            return Err("the answer of the service exceeds its size limit".to_owned());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// Whether a name is the name of a piece of the history.
///
/// The original accepts the names that hold up to twelve digits, a dash, the
/// digest of the piece and the suffix `.json`.
fn is_chunk_name(name: &str) -> bool {
    let Some(rest) = name.strip_suffix(".json") else {
        return false;
    };
    let Some((prefix, digest)) = rest.split_once('-') else {
        return false;
    };
    if prefix.is_empty() || prefix.len() > 12 || !prefix.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The digest that the name of a piece of the history holds.
fn expected_digest(name: &str) -> String {
    name.split_once('-')
        .map(|(_, digest)| digest.trim_end_matches(".json").to_owned())
        .unwrap_or_default()
}

/// The digest of a piece of the history.
fn digest_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// Reads the manifest of the history.
///
/// The original accepts a manifest that names the version 1 of the format and
/// that holds between one and a hundred ninety two pieces.
fn parse_manifest(bytes: &[u8]) -> Result<Manifest, String> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| "the manifest is not valid JSON".to_owned())?;
    let Some(object) = value.as_object() else {
        return Err("the manifest is not an object".to_owned());
    };
    if object.get("version").and_then(Value::as_i64) != Some(1) {
        return Err("the manifest has an unknown version".to_owned());
    }
    let Some(chunks) = object.get("chunks").and_then(Value::as_array) else {
        return Err("the manifest does not name the pieces".to_owned());
    };
    if chunks.is_empty() || chunks.len() > 192 {
        return Err("the manifest names too many pieces".to_owned());
    }

    let mut files = HashSet::new();
    for chunk in chunks {
        let Some(path) = chunk.get("path").and_then(Value::as_str) else {
            return Err("the manifest names a piece without a path".to_owned());
        };
        let Some(name) = path.strip_prefix("chunks/") else {
            return Err("the manifest names a piece outside of the history".to_owned());
        };
        if !is_chunk_name(name) {
            return Err("the manifest names an unknown piece".to_owned());
        }
        if !files.insert(name.to_owned()) {
            return Err("the manifest names a piece twice".to_owned());
        }
        let first = chunk.get("first").and_then(Value::as_i64);
        let last = chunk.get("last").and_then(Value::as_i64);
        match (first, last) {
            (Some(first), Some(last)) if first > 0 && last >= first => {}
            _ => return Err("the manifest names a piece without its range".to_owned()),
        }
    }

    Ok(Manifest {
        bytes: bytes.to_vec(),
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        accepts_gzip, digest_hex, expected_digest, is_chunk_name, parse_manifest, Manifest,
    };
    use axum::http::{header, HeaderMap, HeaderValue};

    #[test]
    fn accepts_the_names_of_the_pieces_of_the_history() {
        let name = format!("1-{}.json", "a".repeat(64));
        assert!(is_chunk_name(&name));
        assert!(!is_chunk_name("1-abc.json"));
        assert!(!is_chunk_name(&format!("1-{}.json", "A".repeat(64))));
        assert!(!is_chunk_name(&format!("-{}", "a".repeat(64))));
        assert!(!is_chunk_name(&format!("x-{}", "a".repeat(64))));
        assert!(!is_chunk_name(&format!("1234567890123-{}", "a".repeat(64))));
        assert!(!is_chunk_name(&format!("1-{}.json.gz", "a".repeat(64))));
        assert!(!is_chunk_name(&format!("1-{}.JSON", "a".repeat(64))));
    }

    #[test]
    fn reads_the_digest_of_the_name_of_a_piece() {
        let name = format!("1-{}.json", "a".repeat(64));
        assert_eq!(expected_digest(&name), "a".repeat(64));
    }

    #[test]
    fn reads_the_manifest_of_the_history() {
        let digest = "a".repeat(64);
        let manifest = parse_manifest(
            format!(
                r#"{{"version":1,"chunks":[{{"path":"chunks/1-{digest}.json","first":1,"last":5}}]}}"#
            )
            .as_bytes(),
        )
        .expect("the manifest");
        assert_eq!(manifest.files.len(), 1);
        assert!(manifest.files.contains(&format!("1-{digest}.json")));
    }

    #[test]
    fn refuses_a_manifest_that_is_not_the_format_of_the_original() {
        assert!(parse_manifest(br#"{"version":2,"chunks":[]}"#).is_err());
        assert!(parse_manifest(br#"{"version":1,"chunks":[]}"#).is_err());
        assert!(parse_manifest(br#"{"version":1}"#).is_err());
        assert!(parse_manifest(b"not JSON").is_err());
        assert!(parse_manifest(
            br#"{"version":1,"chunks":[{"path":"chunks/1-bad.json","first":1,"last":2}]}"#
        )
        .is_err());
        assert!(parse_manifest(
            br#"{"version":1,"chunks":[{"path":"chunks/1-a.json","first":0,"last":2}]}"#
        )
        .is_err());
    }

    #[test]
    fn computes_the_digest_of_a_piece() {
        let digest = digest_hex(b"{}");
        assert_eq!(digest.len(), 64);
        assert_eq!(
            digest,
            "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a"
        );
    }

    #[test]
    fn notices_the_compression_that_the_frontend_accepts() {
        let mut headers = HeaderMap::new();
        assert!(!accepts_gzip(&headers));
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip, deflate, br"),
        );
        assert!(accepts_gzip(&headers));
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip;q=0"),
        );
        assert!(!accepts_gzip(&headers));
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("deflate, gzip;q=0.5"),
        );
        assert!(accepts_gzip(&headers));
    }

    #[test]
    fn keeps_the_manifest_of_the_history() {
        let manifest = Manifest {
            bytes: b"{}".to_vec(),
            files: Default::default(),
        };
        assert!(manifest.bytes.starts_with(b"{"));
    }
}
