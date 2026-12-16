//! The screenshots of the account.
//!
//! The original connector keeps the screenshots of the pilot in the folder
//! `Screenshots` of the account. It publishes a catalogue of them, serves the
//! pictures and their thumbnails, saves the pictures that the pilot edited
//! and removes the pictures that the pilot deleted.
//!
//! The source is the decompiled `WebServer.cs` and `Program.cs` of
//! `efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use image::{DynamicImage, RgbImage};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::AppState;

/// The largest picture that the route of the edited screenshots accepts.
const MAX_IMAGE_BYTES: usize = 26_214_400;

/// The largest body that the routes of the screenshots accept.
///
/// The body holds the picture in a data URL, so it is a third larger than the
/// picture itself.
const MAX_BODY_BYTES: usize = 40 * 1024 * 1024;

/// The quality of the JPEG of a screenshot.
const SCREENSHOT_QUALITY: u8 = 95;

/// The quality of the JPEG of the thumbnail of a screenshot.
const THUMBNAIL_QUALITY: u8 = 85;

/// The name of the file that holds the metadata of the screenshots.
const METADATA_FILE: &str = "metadata.json";

/// The name of the folder that holds the thumbnails of the screenshots.
const THUMBNAIL_FOLDER: &str = ".thumb-cache";

/// The largest picture that the share with the friends of the pilot accepts.
const MAX_FRIEND_IMAGE_BYTES: usize = 1_572_864;

/// The largest thumbnail that the share with the friends of the pilot
/// accepts.
const MAX_FRIEND_THUMBNAIL_BYTES: usize = 262_144;

/// The caption that the original draws on the picture of a free account.
const FREE_CAPTION: &str = "TAKEN IN EFBX FREE";

/// The shadow of the caption of a free account.
const SHADOW_COLOUR: Colour = Colour {
    alpha: 165,
    red: 0,
    green: 0,
    blue: 0,
};

/// The text of the caption of a free account.
const TEXT_COLOUR: Colour = Colour {
    alpha: 230,
    red: 255,
    green: 255,
    blue: 255,
};

/// A colour of the caption of a free account.
#[derive(Clone, Copy)]
struct Colour {
    /// The opacity of the colour.
    alpha: u8,
    /// The red channel of the colour.
    red: u8,
    /// The green channel of the colour.
    green: u8,
    /// The blue channel of the colour.
    blue: u8,
}

/// The response of `GET /efbx/screenshots/get`.
///
/// The original publishes the catalogue of the screenshots of the account. The
/// compact form answers the version of the catalogue and the entries of the
/// catalogue without the pictures.
pub(crate) async fn catalogue(
    State(state): State<AppState>,
    method: Method,
    query: Option<&str>,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/screenshots/get");
    }

    let Some(root) = screenshots_root(&state) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if let Err(error) = std::fs::create_dir_all(&root) {
        tracing::warn!(%error, "failed to create the folder of the screenshots");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    let query = query.unwrap_or_default();
    if query_value(query, "compact").as_deref() == Some("1") {
        return compact_catalogue(&root);
    }
    full_catalogue(&root)
}

/// The response of `GET /efbx/screenshots/render`.
///
/// The original answers the picture of a screenshot as a base64 document, as a
/// picture or as the thumbnail of the picture.
pub(crate) async fn render(
    State(state): State<AppState>,
    method: Method,
    query: Option<&str>,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/screenshots/render");
    }

    let Some(root) = screenshots_root(&state) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if let Err(error) = std::fs::create_dir_all(&root) {
        tracing::warn!(%error, "failed to create the folder of the screenshots");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    let query = query.unwrap_or_default();
    let thumbnail = query_value(query, "thumb").as_deref() == Some("1");
    let raw = query_value(query, "raw").as_deref() == Some("1");
    if thumbnail || raw {
        return binary_picture(&root, query, thumbnail);
    }
    base64_picture(&root, query)
}

/// The response of `GET /efbx/screenshots/take`.
///
/// The original captures the window of the simulator and writes the picture in
/// the folder of the screenshots of the account.
pub(crate) async fn take(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/screenshots/take");
    }

    let Some(root) = screenshots_root(&state) else {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "triggered": false,
                "error": "The folder of the screenshots is unavailable.",
            }),
        );
    };

    match capture(&root, &state) {
        Ok(Some((id, file_name))) => json_response(
            StatusCode::OK,
            json!({
                "success": true,
                "triggered": true,
                "id": id,
                "fileName": file_name,
            }),
        ),
        // The original reports that the capture was triggered even when the
        // simulator did not answer with a window.
        Ok(None) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "triggered": true,
                "error": "Screenshot could not be captured. Check MSFS is open and visible.",
            }),
        ),
        Err(error) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "triggered": false,
                "error": error,
            }),
        ),
    }
}

/// The response of `POST /efbx/screenshots/save`.
///
/// The original saves the picture that the pilot edited and keeps the
/// metadata of the picture in the file `metadata.json`.
pub(crate) async fn save(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/screenshots/save");
    }

    let Some(root) = screenshots_root(&state) else {
        return save_error("The folder of the screenshots is unavailable.");
    };

    let body = match read_body(request).await {
        Ok(body) => body,
        Err(_) => return save_error("The body of the request is too large."),
    };
    let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
        return save_error("Invalid JSON");
    };

    let id = text_of(&payload, "id");
    let data_url = text_of(&payload, "dataUrl");
    if id.trim().is_empty() || data_url.trim().is_empty() {
        return save_error("Missing 'id' or 'dataUrl'.");
    }
    if !safe_screenshot_id(&id) {
        return save_error("Invalid screenshot id.");
    }

    let prefix = if data_url
        .to_ascii_lowercase()
        .starts_with("data:image/jpeg;base64,")
    {
        "data:image/jpeg;base64,"
    } else {
        "data:image/png;base64,"
    };
    if !data_url.to_ascii_lowercase().starts_with(prefix) {
        return save_error("dataUrl must be a PNG or JPEG data URL.");
    }

    let encoded = &data_url[prefix.len()..];
    let Ok(bytes) = BASE64.decode(encoded.as_bytes()) else {
        return save_error("The data URL does not hold a picture.");
    };
    if bytes.len() > MAX_IMAGE_BYTES {
        return save_error("Image too large.");
    }

    let Ok(picture) = image::load_from_memory(&bytes) else {
        return save_error("The data URL does not hold a picture.");
    };

    let overwrite = payload
        .get("overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let stamp = super::local_time::format_file_stamp(SystemTime::now());
    let file_name = if overwrite {
        format!("{id}_{stamp}.jpg")
    } else {
        format!("{id}_edit_{stamp}.jpg")
    };
    let path = root.join(&file_name);

    let flattened = flatten(picture);
    let mut marked = flattened.clone();
    if !state.account_status().is_premium {
        draw_free_caption(&mut marked);
    }
    if let Err(error) = write_jpeg(&marked, &path, SCREENSHOT_QUALITY) {
        tracing::warn!(%error, "failed to write the screenshot");
        return save_error("The picture could not be saved.");
    }

    let thumbnail = thumbnail_of(&flattened);
    let mut metadata = read_metadata(&root);
    let entry = match metadata.get(&id).and_then(Value::as_object) {
        Some(original) => {
            let mut entry = original.clone();
            entry.insert("Image".to_owned(), Value::String(thumbnail));
            entry
        }
        None => {
            let mut entry = default_metadata();
            entry.insert("Image".to_owned(), Value::String(thumbnail));
            entry
        }
    };
    let key = file_name_without_extension(&file_name);
    metadata.insert(key.clone(), Value::Object(entry));
    write_metadata(&root, &metadata);

    json_response(
        StatusCode::OK,
        json!({
            "saved": true,
            "file": file_name,
            "id": key,
            "path": path.to_string_lossy(),
        }),
    )
}

/// The response of `POST /efbx/screenshots/delete`.
///
/// The original removes the picture of a screenshot, its thumbnail and its
/// metadata.
pub(crate) async fn delete(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/screenshots/delete");
    }

    let Some(root) = screenshots_root(&state) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "The folder of the screenshots is unavailable.",
            }),
        );
    };

    let body = match read_body(request).await {
        Ok(body) => body,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "Invalid JSON.",
                }),
            )
        }
    };
    let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "Invalid JSON.",
            }),
        );
    };

    let id = text_of(&payload, "id");
    if id.trim().is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "Missing screenshot id.",
            }),
        );
    }
    let safe_id = file_name_without_extension(&id);
    if safe_id != id {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "Invalid screenshot id.",
            }),
        );
    }

    let mut file_deleted = false;
    while let Some(path) = find_image(&root, &safe_id) {
        let _ = std::fs::remove_file(&path);
        file_deleted = true;
    }
    let thumbnail = root.join(THUMBNAIL_FOLDER).join(format!("{safe_id}.jpg"));
    if thumbnail.exists() {
        let _ = std::fs::remove_file(&thumbnail);
    }

    let mut metadata = read_metadata(&root);
    let metadata_removed = metadata.remove(&safe_id).is_some();
    if metadata_removed {
        write_metadata(&root, &metadata);
    }

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "id": safe_id,
            "fileDeleted": file_deleted,
            "metadataRemoved": metadata_removed,
        }),
    )
}

/// The response of `POST /efbx/screenshots/share`.
///
/// The original shares a screenshot with the friends of the pilot. It asks
/// the backend of efbX for the addresses of the files, sends the picture and
/// its thumbnail to the storage and tells the backend that the share is
/// complete. The account needs the Premium Apps entitlement and the address
/// of the backend of efbX is configurable, because that backend is to be
/// replaced.
pub(crate) async fn share(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/screenshots/share");
    }

    let body = match read_body(request).await {
        Ok(body) => body,
        Err(_) => {
            return share_error("", "The body of the request is too large.");
        }
    };
    let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
        return share_error("", "Invalid JSON.");
    };
    let id = text_of(&payload, "id");

    if !state.account_status().is_premium {
        return share_error(&id, "Premium Apps is required for screenshot sharing.");
    }
    let safe_id = file_name_without_extension(&id);
    if safe_id.trim().is_empty() || safe_id != id {
        return share_error(&id, "Invalid screenshot id.");
    }
    let Some(root) = screenshots_root(&state) else {
        return share_error(&id, "Screenshot sharing settings are unavailable.");
    };
    let Some(path) = find_image(&root, &safe_id) else {
        return share_error(&id, "Screenshot not found.");
    };
    let Some(location_mode) = sharing_location(&state) else {
        return share_error(&id, "Screenshot sharing settings are unavailable.");
    };

    match share_with_friends(&state, &root, &path, &safe_id, &location_mode).await {
        Ok(()) => json_response(
            StatusCode::OK,
            json!({
                "success": true,
                "id": id,
                "error": Value::Null,
            }),
        ),
        Err(error) => share_error(&id, &error),
    }
}

/// Shares a screenshot with the friends of the pilot.
///
/// The original asks the backend of efbX to prepare the share, sends the
/// picture and its thumbnail to the storage that the backend names and then
/// tells the backend that the share is complete.
async fn share_with_friends(
    state: &AppState,
    root: &Path,
    path: &Path,
    client_id: &str,
    location_mode: &str,
) -> Result<(), String> {
    let Some(token) = state.social_access_token() else {
        return Err("Not signed in".to_owned());
    };
    let Some(origin) = state.origin_proxy().social() else {
        return Err("Screenshot sharing failed".to_owned());
    };

    let prepared = post_social(
        state,
        &token,
        &format!("{origin}social/prepareScreenshotShare.php"),
        &json!({ "clientScreenshotId": client_id }),
    )
    .await?;

    // The original does not send the picture again when the backend says that
    // the picture is already shared.
    if prepared.get("alreadyShared").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }

    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let picture = image::load_from_memory(&bytes).map_err(|error| error.to_string())?;
    let image = friend_jpeg(&picture, 1920, 1080, 82);
    let thumbnail = friend_jpeg(&picture, 360, 240, 76);
    if image.len() > MAX_FRIEND_IMAGE_BYTES || thumbnail.len() > MAX_FRIEND_THUMBNAIL_BYTES {
        return Err("Compressed screenshot exceeds cloud sharing limits".to_owned());
    }

    upload_friend_object(state, &text_of(&prepared, "imageUploadUrl"), &image).await?;
    upload_friend_object(state, &text_of(&prepared, "thumbnailUploadUrl"), &thumbnail).await?;

    let metadata = read_metadata(root);
    let entry = metadata.get(client_id).cloned().unwrap_or(Value::Null);
    let taken_at = entry
        .get("Timestamp")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| modified_time_utc(path))
        .unwrap_or_default();

    post_social(
        state,
        &token,
        &format!("{origin}social/completeScreenshotShare.php"),
        &json!({
            "shareToken": text_of(&prepared, "shareToken"),
            "flightId": entry
                .get("FlightId")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            "aircraft": entry
                .get("Aircraft")
                .and_then(Value::as_str)
                .unwrap_or("Unknown"),
            "latitude": entry.get("Latitude").cloned().unwrap_or(Value::Null),
            "longitude": entry.get("Longitude").cloned().unwrap_or(Value::Null),
            "locationMode": location_mode,
            "takenAt": taken_at,
        }),
    )
    .await?;

    Ok(())
}

/// Asks the social service of efbX for the share of a screenshot.
///
/// The original reads the answer as a document of JSON and refuses it when
/// the service does not say that it succeeded.
async fn post_social(
    state: &AppState,
    token: &str,
    url: &str,
    payload: &Value,
) -> Result<Value, String> {
    let response = state
        .origin_proxy()
        .client()
        .post(url)
        .bearer_auth(token)
        .header(header::CONTENT_TYPE, "application/json")
        .body(serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_owned()))
        .send()
        .await
        .map_err(|_| "Screenshot sharing failed".to_owned())?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|_| "Screenshot sharing failed".to_owned())?;
    let document: Value = if text.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(&text).map_err(|_| "Screenshot sharing failed".to_owned())?
    };
    if !status.is_success() || document.get("success").and_then(Value::as_bool) != Some(true) {
        let message = document
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| document.get("error").and_then(Value::as_str))
            .unwrap_or("Screenshot sharing failed");
        return Err(message.to_owned());
    }
    Ok(document)
}

/// Sends a picture to the storage that the backend of efbX names.
///
/// The original accepts only the addresses of the storage of Cloudflare. The
/// port accepts the addresses of any secure storage, because the storage of
/// the replacement backend may be another one, and it accepts the addresses
/// of the local host, so that the tests may use a mock.
async fn upload_friend_object(state: &AppState, url: &str, bytes: &[u8]) -> Result<(), String> {
    if !is_upload_url(url) {
        return Err("Invalid screenshot upload URL".to_owned());
    }
    let response = state
        .origin_proxy()
        .client()
        .put(url)
        .header(header::CONTENT_TYPE, "image/jpeg")
        .body(bytes.to_vec())
        .send()
        .await
        .map_err(|_| "Screenshot storage upload failed".to_owned())?;
    if !response.status().is_success() {
        return Err(format!(
            "Screenshot storage upload failed: {}",
            response.status().as_u16()
        ));
    }
    Ok(())
}

/// Tells whether an address names a storage that may hold a screenshot.
///
/// The original accepts only the addresses of HTTPS. The port accepts the
/// addresses of the local host as well, so that the tests may use a mock.
fn is_upload_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    match parsed.scheme() {
        "https" => !parsed.host_str().unwrap_or_default().is_empty(),
        "http" => {
            let Some(host) = parsed.host_str() else {
                return false;
            };
            host == "localhost" || host == "127.0.0.1" || host == "::1" || host == "[::1]"
        }
        _ => false,
    }
}

/// Compresses a picture for the share with the friends of the pilot.
///
/// The original scales the picture down to the given size, keeps its shape
/// and writes it as a JPEG document of the given quality.
fn friend_jpeg(picture: &DynamicImage, max_width: u32, max_height: u32, quality: u8) -> Vec<u8> {
    let scale = (max_width as f64 / picture.width() as f64)
        .min(max_height as f64 / picture.height() as f64)
        .min(1.0);
    let width = ((picture.width() as f64 * scale).round() as u32).max(1);
    let height = ((picture.height() as f64 * scale).round() as u32).max(1);
    let small = picture
        .resize_exact(width, height, image::imageops::FilterType::Triangle)
        .to_rgb8();
    let mut bytes = Vec::new();
    let _ = write_jpeg_to(&small, &mut bytes, quality);
    bytes
}

/// The full catalogue of the screenshots of the account.
fn full_catalogue(root: &Path) -> Response {
    let metadata = read_metadata(root);
    let mut result = Map::new();
    for path in enumerate_images(root) {
        let id = path
            .file_name()
            .map(|name| file_name_without_extension(&name.to_string_lossy()))
            .unwrap_or_default();
        let entry = metadata
            .get(&id)
            .cloned()
            .unwrap_or_else(|| Value::Object(default_metadata()));
        result.insert(id, entry);
    }

    let body =
        serde_json::to_string_pretty(&Value::Object(result)).unwrap_or_else(|_| "{}".to_owned());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// The compact catalogue of the screenshots of the account.
///
/// The original answers the version of the catalogue, the entries of the
/// catalogue and the version of the picture of every entry. The answer
/// carries the entity tag of the catalogue.
fn compact_catalogue(root: &Path) -> Response {
    let cache = root.join(THUMBNAIL_FOLDER);
    if let Err(error) = std::fs::create_dir_all(&cache) {
        tracing::warn!(%error, "failed to create the folder of the thumbnails");
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }

    let files: Vec<(String, PathBuf)> = enumerate_images(root)
        .into_iter()
        .map(|path| {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            (file_name_without_extension(&name), path)
        })
        .collect();

    let mut items = Map::new();
    let metadata = read_metadata(root);
    for (id, entry) in &metadata {
        // The original only keeps the entries whose name names a picture of
        // the account and whose name is a safe name.
        if !safe_screenshot_id(id) {
            continue;
        }
        let Some((_, source)) = files.iter().find(|(key, _)| key == id) else {
            continue;
        };
        let Some(entry) = entry.as_object() else {
            continue;
        };

        let version = source_version(source);
        let mut entry = entry.clone();
        let embedded = entry
            .remove("Image")
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default();
        entry.insert("ThumbnailVersion".to_owned(), Value::String(version));
        items.insert(id.clone(), Value::Object(entry));

        // The original writes the thumbnail of the picture in the cache of
        // the account, so that the route of the picture does not draw it a
        // second time.
        let thumbnail = cache.join(format!("{id}.jpg"));
        if !embedded.is_empty() && !thumbnail_matches(&thumbnail, source) {
            if let Some(bytes) = decode_data_url(&embedded) {
                let _ = std::fs::write(&thumbnail, bytes);
                let _ = copy_modified_time(source, &thumbnail);
            }
        }
    }

    for (id, source) in &files {
        if items.contains_key(id) {
            continue;
        }
        let mut entry = Map::new();
        entry.insert(
            "Timestamp".to_owned(),
            Value::String(modified_time_utc(source).unwrap_or_default()),
        );
        entry.insert("Aircraft".to_owned(), Value::String("Unknown".to_owned()));
        entry.insert(
            "ThumbnailVersion".to_owned(),
            Value::String(source_version(source)),
        );
        items.insert(id.clone(), Value::Object(entry));
    }

    let payload = json!({
        "version": 1,
        "items": Value::Object(items),
    });
    let bytes = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());
    let etag = format!("\"{}\"", hex_uppercase(&Sha256::digest(&bytes)));

    let mut response = Response::new(Body::from(bytes));
    if let Ok(value) = HeaderValue::from_str(&etag) {
        response.headers_mut().insert(header::ETAG, value);
    }
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// The picture of a screenshot as a binary document.
fn binary_picture(root: &Path, query: &str, thumbnail: bool) -> Response {
    let id = query_value(query, "id").unwrap_or_default();
    if !safe_screenshot_id(&id) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(source) = find_image(root, &id) else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let Ok(metadata) = std::fs::metadata(&source) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let extension = extension_of(&source);
    let version = source_version_with(&metadata);
    let etag = format!(
        "\"{}{extension}-{version}\"",
        if thumbnail { "thumb-" } else { "image-" }
    );

    let path = if thumbnail {
        match thumbnail_path(root, &id, &source) {
            Some(path) => path,
            None => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    } else {
        source.clone()
    };

    let Ok(bytes) = std::fs::read(&path) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };

    let content_type = if thumbnail || !extension.eq_ignore_ascii_case(".png") {
        "image/jpeg"
    } else {
        "image/png"
    };
    let mut response = Response::new(Body::from(bytes));
    if let Ok(value) = HeaderValue::from_str(&etag) {
        response.headers_mut().insert(header::ETAG, value);
    }
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
}

/// The picture of a screenshot as a base64 document.
fn base64_picture(root: &Path, query: &str) -> Response {
    let id = query_value(query, "id").unwrap_or_default();
    if id.trim().is_empty() {
        return text_error(StatusCode::BAD_REQUEST, "Missing 'id' parameter.");
    }
    let Some(path) = find_image(root, &id) else {
        return text_error(StatusCode::NOT_FOUND, "Screenshot not found.");
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return text_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Error reading screenshot.",
        );
    };

    let image_bytes = if extension_of(&path).eq_ignore_ascii_case(".png") {
        bytes
    } else {
        match image::load_from_memory(&bytes).and_then(|picture| encode_png(&picture)) {
            Ok(bytes) => bytes,
            Err(_) => {
                return text_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Error reading screenshot.",
                )
            }
        }
    };

    json_response(
        StatusCode::OK,
        json!({
            "image": BASE64.encode(&image_bytes),
            "mimeType": "image/png",
        }),
    )
}

/// Captures the window of the simulator and saves the picture.
fn capture(root: &Path, state: &AppState) -> Result<Option<(String, String)>, String> {
    let Some(picture) = super::screenshot_capture::capture_simulator_window() else {
        return Ok(None);
    };
    if let Err(error) = std::fs::create_dir_all(root) {
        return Err(format!(
            "The folder of the screenshots is unavailable: {error}"
        ));
    }

    let stamp = super::local_time::format_file_stamp(SystemTime::now());
    let file_name = format!("MSFS_{stamp}.jpg");
    let path = root.join(&file_name);

    let mut marked = picture.clone();
    if !state.account_status().is_premium {
        draw_free_caption(&mut marked);
    }
    if let Err(error) = write_jpeg(&marked, &path, SCREENSHOT_QUALITY) {
        return Err(format!("The picture could not be saved: {error}"));
    }

    let thumbnail = thumbnail_of(&picture);
    let mut metadata = read_metadata(root);
    let simulation = state.sim_state.snapshot();
    let location = simulation.location.clone();
    // The original only reports the live data of the simulator when the
    // simulator reported it a moment ago.
    let fresh = simulation
        .updated_at
        .map(|time| {
            SystemTime::now()
                .duration_since(time)
                .is_ok_and(|age| age <= std::time::Duration::from_secs(5))
        })
        .unwrap_or(false);
    let live = fresh && simulation.connected;

    let mut entry = Map::new();
    entry.insert(
        "Timestamp".to_owned(),
        Value::String(super::utc::format_utc(Some(SystemTime::now())).unwrap_or_default()),
    );
    entry.insert(
        "FlightId".to_owned(),
        Value::String(current_flight_id(state)),
    );
    entry.insert(
        "Aircraft".to_owned(),
        Value::String(if live {
            simulation.title.clone().unwrap_or_default()
        } else {
            "Unknown".to_owned()
        }),
    );
    entry.insert(
        "Latitude".to_owned(),
        Value::from(if live { location.latitude } else { 0.0 }),
    );
    entry.insert(
        "Longitude".to_owned(),
        Value::from(if live { location.longitude } else { 0.0 }),
    );
    entry.insert(
        "Altitude".to_owned(),
        Value::from(if live { location.altitude_amsl } else { 0.0 }),
    );
    entry.insert("SimDay".to_owned(), Value::from(location.day));
    entry.insert("SimYear".to_owned(), Value::from(location.year));
    entry.insert("SimZuluTime".to_owned(), Value::from(location.time));
    entry.insert("Image".to_owned(), Value::String(thumbnail));

    let key = file_name_without_extension(&file_name);
    metadata.insert(key.clone(), Value::Object(entry));
    write_metadata(root, &metadata);

    Ok(Some((key, file_name)))
}

/// Reads the body of a request of the screenshots.
async fn read_body(request: Request) -> Result<Vec<u8>, StatusCode> {
    axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES)
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)
}

/// The folder that holds the screenshots of the account.
pub(crate) fn screenshots_root(state: &AppState) -> Option<PathBuf> {
    state.app_data.screenshots_folder()
}

/// The pictures of the screenshots of the account.
///
/// The original prefers the picture of the type JPEG over the picture of the
/// type PNG and sorts the pictures without regard to case.
fn enumerate_images(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };

    let mut pictures: Vec<(u8, String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return None;
            }
            let extension = extension_of(&path).to_ascii_lowercase();
            let order = match extension.as_str() {
                ".jpg" | ".jpeg" => 0,
                ".png" => 1,
                _ => return None,
            };
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            Some((order, name, path))
        })
        .collect();

    pictures.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.to_lowercase().cmp(&right.1.to_lowercase()))
    });

    let mut seen: Vec<String> = Vec::new();
    let mut result = Vec::new();
    for (_, name, path) in pictures {
        let key = file_name_without_extension(&name).to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        result.push(path);
    }
    result
}

/// The picture of a screenshot.
///
/// The original looks for the picture of the type JPEG first and for the
/// picture of the type PNG second.
pub(crate) fn find_image(root: &Path, id: &str) -> Option<PathBuf> {
    if !safe_screenshot_id(id) {
        return None;
    }
    for extension in [".jpg", ".jpeg", ".png"] {
        let path = root.join(format!("{id}{extension}"));
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// The name of a screenshot is safe when it names a file of the account.
///
/// The original refuses a name that is empty, that holds a character that
/// Windows does not allow in a name or that holds a separator.
pub(crate) fn safe_screenshot_id(id: &str) -> bool {
    if id.trim().is_empty() || id == "." || id == ".." {
        return false;
    }
    if id.contains('/') || id.contains('\\') {
        return false;
    }
    !id.chars().any(|character| {
        character == '\0'
            || (character as u32) < 32
            || matches!(character, '"' | '<' | '>' | '|' | ':' | '*' | '?')
    })
}

/// The name of a file without its extension.
fn file_name_without_extension(name: &str) -> String {
    match name.rfind('.') {
        Some(index) if index > 0 => name[..index].to_owned(),
        _ => name.to_owned(),
    }
}

/// The extension of a file, with its point.
fn extension_of(path: &Path) -> String {
    path.extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default()
}

/// The metadata of the screenshots of the account.
fn read_metadata(root: &Path) -> Map<String, Value> {
    let Ok(bytes) = std::fs::read(root.join(METADATA_FILE)) else {
        return Map::new();
    };
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(metadata)) => metadata,
        _ => Map::new(),
    }
}

/// Writes the metadata of the screenshots of the account.
fn write_metadata(root: &Path, metadata: &Map<String, Value>) {
    let body = serde_json::to_string_pretty(&Value::Object(metadata.clone()))
        .unwrap_or_else(|_| "{}".to_owned());
    if let Err(error) = std::fs::write(root.join(METADATA_FILE), body) {
        tracing::warn!(%error, "failed to write the metadata of the screenshots");
    }
}

/// The metadata of a screenshot that the account does not describe.
fn default_metadata() -> Map<String, Value> {
    let mut metadata = Map::new();
    metadata.insert("Timestamp".to_owned(), Value::Null);
    metadata.insert("Aircraft".to_owned(), Value::Null);
    metadata.insert("Latitude".to_owned(), Value::Null);
    metadata.insert("Longitude".to_owned(), Value::Null);
    metadata.insert("Altitude".to_owned(), Value::Null);
    metadata.insert("SimDay".to_owned(), Value::Null);
    metadata.insert("SimYear".to_owned(), Value::Null);
    metadata.insert("SimZuluTime".to_owned(), Value::Null);
    metadata
}

/// The version of a picture of a screenshot.
///
/// The original names the version with the moment of the last change and the
/// length of the file.
fn source_version(path: &Path) -> String {
    let Ok(metadata) = std::fs::metadata(path) else {
        return "0-0".to_owned();
    };
    source_version_with(&metadata)
}

/// The version of a picture of a screenshot.
fn source_version_with(metadata: &std::fs::Metadata) -> String {
    let modified = metadata
        .modified()
        .ok()
        .map(dotnet_ticks)
        .unwrap_or_default();
    format!("{modified:x}-{:x}", metadata.len())
}

/// The number of ticks of the calendar of .NET of a moment.
fn dotnet_ticks(time: SystemTime) -> u64 {
    const TICKS_PER_SECOND: u64 = 10_000_000;
    const TICKS_OF_THE_UNIX_EPOCH: u64 = 621_355_968_000_000_000;

    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => {
            TICKS_OF_THE_UNIX_EPOCH
                + duration.as_secs() * TICKS_PER_SECOND
                + u64::from(duration.subsec_nanos() / 100)
        }
        Err(error) => TICKS_OF_THE_UNIX_EPOCH.saturating_sub(
            error.duration().as_secs() * TICKS_PER_SECOND
                + u64::from(error.duration().subsec_nanos() / 100),
        ),
    }
}

/// The moment of the last change of a file in the format of .NET.
fn modified_time_utc(path: &Path) -> Option<String> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    super::utc::format_utc(Some(modified))
}

/// The thumbnail of a picture in the cache of the account.
fn thumbnail_path(root: &Path, id: &str, source: &Path) -> Option<PathBuf> {
    let cache = root.join(THUMBNAIL_FOLDER);
    std::fs::create_dir_all(&cache).ok()?;
    let path = cache.join(format!("{id}.jpg"));
    if thumbnail_matches(&path, source) {
        return Some(path);
    }

    let bytes = std::fs::read(source).ok()?;
    let picture = image::load_from_memory(&bytes).ok()?;
    let width = picture.width().min(300);
    // The original rounds the height of the thumbnail to the even
    // neighbour, the way .NET rounds it.
    let height = round_half_even(picture.height() as f64 * width as f64 / picture.width() as f64)
        .max(1.0) as u32;
    let small = picture
        .resize_exact(width, height, image::imageops::FilterType::Triangle)
        .to_rgb8();
    if write_jpeg(&small, &path, THUMBNAIL_QUALITY).is_err() {
        return None;
    }
    let _ = copy_modified_time(source, &path);
    Some(path)
}

/// Tells whether the thumbnail of a picture is the thumbnail of the picture.
fn thumbnail_matches(thumbnail: &Path, source: &Path) -> bool {
    let Ok(thumbnail) = std::fs::metadata(thumbnail) else {
        return false;
    };
    let Ok(source) = std::fs::metadata(source) else {
        return false;
    };
    match (thumbnail.modified(), source.modified()) {
        (Ok(thumbnail), Ok(source)) => thumbnail == source,
        _ => false,
    }
}

/// Copies the moment of the last change of a file to another file.
fn copy_modified_time(source: &Path, target: &Path) -> std::io::Result<()> {
    let modified = std::fs::metadata(source)?.modified()?;
    set_modified_time(target, modified)
}

/// Sets the moment of the last change of a file.
fn set_modified_time(path: &Path, modified: SystemTime) -> std::io::Result<()> {
    let file = std::fs::File::options().write(true).open(path)?;
    file.set_modified(modified)
}

/// The thumbnail of a picture as a base64 document.
fn thumbnail_of(picture: &RgbImage) -> String {
    let width = 300.min(picture.width());
    let height = ((picture.height() as f64 * width as f64) / picture.width() as f64) as u32;
    let small = image::imageops::resize(
        picture,
        width,
        height.max(1),
        image::imageops::FilterType::Triangle,
    );
    let mut bytes = Vec::new();
    if write_jpeg_to(&small, &mut bytes, THUMBNAIL_QUALITY).is_err() {
        return String::new();
    }
    BASE64.encode(bytes)
}

/// Flattens a picture on a black background.
fn flatten(picture: DynamicImage) -> RgbImage {
    picture.to_rgb8()
}

/// Writes a picture as a JPEG document.
fn write_jpeg(picture: &RgbImage, path: &Path, quality: u8) -> std::io::Result<()> {
    let mut bytes = Vec::new();
    write_jpeg_to(picture, &mut bytes, quality)?;
    std::fs::write(path, bytes)
}

/// Writes a picture as a JPEG document.
fn write_jpeg_to(picture: &RgbImage, bytes: &mut Vec<u8>, quality: u8) -> std::io::Result<()> {
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(bytes, quality);
    encoder
        .encode_image(&DynamicImage::ImageRgb8(picture.clone()))
        .map_err(|error| std::io::Error::other(error.to_string()))
}

/// Writes a picture as a PNG document.
fn encode_png(picture: &DynamicImage) -> Result<Vec<u8>, image::ImageError> {
    let mut bytes = Vec::new();
    picture.write_to(
        &mut std::io::Cursor::new(&mut bytes),
        image::ImageFormat::Png,
    )?;
    Ok(bytes)
}

/// Draws the caption of a free account on a picture.
///
/// The original draws the mark of the application and the caption with the
/// font of the operating system. The port draws the caption with a small
/// font of its own, because the original needs a font that the connector does
/// not carry.
fn draw_free_caption(picture: &mut RgbImage) {
    let width = picture.width() as f64;
    let height = picture.height() as f64;
    let smallest = width.min(height);
    let font_size = (smallest * 0.018).max(1.0);
    let scale = ((font_size / 7.0).round() as i64).max(1) as u32;
    let letter_spacing = (font_size * 0.12).max(1.0) as u32;
    let margin = (smallest * 0.022).max(1.0) as u32;
    let shadow = ((font_size * 0.07).round() as i64).max(1) as u32;

    let glyph_width = 5 * scale;
    let glyph_height = 7 * scale;
    let text_width: u32 = FREE_CAPTION
        .chars()
        .map(|character| {
            if character == ' ' {
                glyph_width / 2 + letter_spacing
            } else {
                glyph_width + letter_spacing
            }
        })
        .sum::<u32>()
        .saturating_sub(letter_spacing);

    let mut left = width as u32 + margin;
    left = left.saturating_sub(text_width);
    let top = height as u32 + margin;
    let top = top.saturating_sub(glyph_height);

    let mut cursor = left;
    for character in FREE_CAPTION.chars() {
        let advance = if character == ' ' {
            glyph_width / 2 + letter_spacing
        } else {
            glyph_width + letter_spacing
        };
        if character != ' ' {
            if let Some(glyph) = glyph_of(character) {
                draw_glyph(picture, glyph, cursor, top, scale, SHADOW_COLOUR);
                draw_glyph(
                    picture,
                    glyph,
                    cursor.saturating_add(shadow),
                    top.saturating_add(shadow),
                    scale,
                    TEXT_COLOUR,
                );
            }
        }
        cursor = cursor.saturating_add(advance);
    }
}

/// The glyph of a letter of the caption.
fn glyph_of(character: char) -> Option<&'static [u8; 7]> {
    match character {
        'A' => Some(&[0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11]),
        'B' => Some(&[0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E]),
        'E' => Some(&[0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F]),
        'F' => Some(&[0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10]),
        'I' => Some(&[0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x1F]),
        'K' => Some(&[0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11]),
        'N' => Some(&[0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11]),
        'O' => Some(&[0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E]),
        'R' => Some(&[0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11]),
        'T' => Some(&[0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04]),
        'X' => Some(&[0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11]),
        _ => None,
    }
}

/// Draws a glyph on a picture.
fn draw_glyph(
    picture: &mut RgbImage,
    glyph: &[u8; 7],
    left: u32,
    top: u32,
    scale: u32,
    colour: Colour,
) {
    for (row, bits) in glyph.iter().enumerate() {
        for column in 0..5 {
            if bits & (1 << (4 - column)) == 0 {
                continue;
            }
            for y in 0..scale {
                for x in 0..scale {
                    let px = left + column as u32 * scale + x;
                    let py = top + row as u32 * scale + y;
                    if px >= picture.width() || py >= picture.height() {
                        continue;
                    }
                    let pixel = picture.get_pixel_mut(px, py);
                    let weight = f32::from(colour.alpha) / 255.0;
                    pixel.0[0] = blend(pixel.0[0], colour.red, weight);
                    pixel.0[1] = blend(pixel.0[1], colour.green, weight);
                    pixel.0[2] = blend(pixel.0[2], colour.blue, weight);
                }
            }
        }
    }
}

/// Mixes a colour with the colour of a picture.
fn blend(background: u8, foreground: u8, weight: f32) -> u8 {
    let background = f32::from(background);
    let foreground = f32::from(foreground);
    (background * (1.0 - weight) + foreground * weight)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// The text of a field of a document.
fn text_of(payload: &Value, key: &str) -> String {
    match payload.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(value)) => value.to_string(),
        _ => String::new(),
    }
}

/// The identifier of the flight that the connector follows.
///
/// The original accepts only an identifier of letters, digits, points,
/// underscores and dashes.
fn current_flight_id(state: &AppState) -> String {
    let flight = state.flight_tracker.current_flight(false);
    let id = flight.get("Id").and_then(Value::as_str).unwrap_or_default();
    if id.is_empty() || id.len() > 96 {
        return String::new();
    }
    if !id
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '-'))
    {
        return String::new();
    }
    id.to_owned()
}

/// The value of a parameter of the query.
fn query_value(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|entry| {
        let (key, value) = entry.split_once('=')?;
        if key.eq_ignore_ascii_case(name) {
            Some(super::percent_decode(value))
        } else {
            None
        }
    })
}

/// Reads the setting of the sharing of the screenshots with the friends of
/// the pilot.
///
/// The original reads the settings of the account from the file
/// `Settings.json` and refuses the share when the file is missing, when the
/// file does not name the signed-in account or when the file does not hold
/// the account. The original does not ask whether the account allows the
/// share, because the pilot asked for it by hand, but it reads the mode of
/// the place of the picture.
fn sharing_location(state: &AppState) -> Option<String> {
    let path = state.app_data.settings_path()?;
    let bytes = std::fs::read(path).ok()?;
    let settings: Value = serde_json::from_slice(&bytes).ok()?;
    let root = settings.get("root")?;
    let user = root.get("loggedInUserID").and_then(Value::as_str)?;
    if user.trim().is_empty() {
        return None;
    }
    let account = settings.get(user)?;
    let Some(screenshots) = account.get("screenshots") else {
        // The original allows the share when the account holds no setting of
        // its own.
        return Some("exact".to_owned());
    };
    let hidden = screenshots
        .get("friendShareLocation")
        .and_then(Value::as_str)
        .is_some_and(|mode| mode.eq_ignore_ascii_case("hidden"));
    Some(if hidden { "hidden" } else { "exact" }.to_owned())
}

/// Rounds a number to the even neighbour, like .NET does.
fn round_half_even(value: f64) -> f64 {
    let rounded = value.round();
    if (value - value.trunc()).abs() == 0.5 && rounded % 2.0 != 0.0 {
        rounded - value.signum()
    } else {
        rounded
    }
}

/// The hexadecimal form of a digest, in upper case.
fn hex_uppercase(digest: &[u8]) -> String {
    digest.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// The bytes of a data URL.
fn decode_data_url(value: &str) -> Option<Vec<u8>> {
    let payload = match value.find(',') {
        Some(index) if value.starts_with("data:") => &value[index + 1..],
        _ => value,
    };
    BASE64.decode(payload.as_bytes()).ok()
}

/// The answer of the route of the edited screenshots when it fails.
fn save_error(message: &str) -> Response {
    json_response(
        StatusCode::BAD_REQUEST,
        json!({
            "saved": false,
            "error": message,
        }),
    )
}

/// The answer of the route of the shared screenshots when it fails.
fn share_error(id: &str, message: &str) -> Response {
    json_response(
        StatusCode::BAD_REQUEST,
        json!({
            "success": false,
            "id": id,
            "error": message,
        }),
    )
}

/// A JSON response with the content type of the original connector.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// A plain-text response with the content type of the original connector.
fn text_error(status: StatusCode, message: &str) -> Response {
    let mut response = Response::new(Body::from(message.to_owned()));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::{
        decode_data_url, dotnet_ticks, enumerate_images, file_name_without_extension, find_image,
        round_half_even, safe_screenshot_id, source_version_with,
    };
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[test]
    fn refuses_the_names_that_would_leave_the_folder() {
        assert!(safe_screenshot_id("MSFS_20261214_101500_123"));
        assert!(!safe_screenshot_id(""));
        assert!(!safe_screenshot_id("."));
        assert!(!safe_screenshot_id(".."));
        assert!(!safe_screenshot_id("a/b"));
        assert!(!safe_screenshot_id("a\\b"));
        assert!(!safe_screenshot_id("a:b"));
        assert!(!safe_screenshot_id("a*b"));
    }

    #[test]
    fn names_the_pictures_without_their_extension() {
        assert_eq!(file_name_without_extension("MSFS_1.jpg"), "MSFS_1");
        assert_eq!(file_name_without_extension("MSFS.1.png"), "MSFS.1");
        assert_eq!(file_name_without_extension("MSFS"), "MSFS");
    }

    #[test]
    fn prefers_the_picture_of_the_type_jpeg() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-screenshots-test-{}-order",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("the folder of the pictures");
        std::fs::write(directory.join("b.jpg"), b"one").expect("the picture");
        std::fs::write(directory.join("b.png"), b"two").expect("the picture");
        std::fs::write(directory.join("a.jpg"), b"three").expect("the picture");
        std::fs::write(directory.join("notes.txt"), b"four").expect("the file");

        let pictures = enumerate_images(&directory);
        let names: Vec<String> = pictures
            .iter()
            .map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        assert_eq!(names, vec!["a.jpg".to_owned(), "b.jpg".to_owned()]);
        assert!(find_image(&directory, "b").is_some());
        assert!(find_image(&directory, "missing").is_none());

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn names_the_version_of_a_picture_like_the_original() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-screenshots-test-{}-version",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("the folder of the pictures");
        let path = directory.join("a.jpg");
        std::fs::write(&path, b"12345").expect("the picture");
        let metadata = std::fs::metadata(&path).expect("the metadata of the picture");
        let version = source_version_with(&metadata);
        assert!(version.contains("-5"), "{version}");

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn counts_the_ticks_of_the_calendar_of_dot_net() {
        let ticks = dotnet_ticks(UNIX_EPOCH);
        assert_eq!(ticks, 621_355_968_000_000_000);
        // One second of the calendar of .NET holds ten million ticks.
        let ticks = dotnet_ticks(UNIX_EPOCH + Duration::from_secs(1));
        assert_eq!(ticks, 621_355_968_010_000_000);
    }

    #[test]
    fn rounds_the_middle_of_a_number_to_the_even_neighbour() {
        assert_eq!(round_half_even(0.5), 0.0);
        assert_eq!(round_half_even(1.5), 2.0);
        assert_eq!(round_half_even(2.5), 2.0);
        assert_eq!(round_half_even(2.4), 2.0);
        assert_eq!(round_half_even(2.6), 3.0);
    }

    #[test]
    fn reads_the_bytes_of_a_data_url() {
        assert_eq!(
            decode_data_url("data:image/png;base64,aGk="),
            Some(b"hi".to_vec())
        );
        assert_eq!(decode_data_url("aGk="), Some(b"hi".to_vec()));
        assert_eq!(decode_data_url("not base64!"), None);
    }

    #[test]
    fn survives_a_missing_folder() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-screenshots-test-{}-missing",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        assert!(enumerate_images(&directory).is_empty());
        let _ = SystemTime::now();
    }
}
