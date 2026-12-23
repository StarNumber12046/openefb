//! The name and the picture of the account of the pilot.
//!
//! The original connector lets the pilot change the name of the account and
//! the picture of the account, and it asks the backend of efbX for the
//! change.
//!
//! The sources are the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`: the picture of the account
//! at the line 29360 and the name of the account at the line 30783.

use std::sync::RwLock;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde_json::Value;

use super::AppState;

/// The largest body that the routes of the account accept.
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

/// The largest picture of the account, in characters of the text of the
/// picture.
const MAX_PROFILE_IMAGE_CHARS: usize = 14_680_064;

/// The largest picture of the account, in bytes.
const MAX_PROFILE_IMAGE_BYTES: usize = 10_485_760;

/// The side of the picture of the account.
const PROFILE_IMAGE_SIDE: u32 = 100;

/// The timeout of one request to the backend of efbX.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// The address of the service of the account of the pilot.
///
/// The original asks the backend of efbX to keep the name and the picture of
/// the account. The address is configurable, because the services of efbX are
/// to be replaced.
pub(crate) struct UserProfileService {
    origin: RwLock<Option<String>>,
}

impl UserProfileService {
    /// Builds the service of the account of the pilot.
    pub(crate) fn new() -> Self {
        Self {
            origin: RwLock::new(super::vendor::service_address(
                super::vendor::USER_PROFILE_VARIABLE,
                super::vendor::USER_PROFILE,
            )),
        }
    }

    /// Selects the address of the service of the account of the pilot.
    pub(crate) fn set_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.origin.write() {
            *configured = origin.map(|origin| super::vendor::folder_or(&origin));
        }
    }

    /// The address of the service of the account of the pilot.
    fn origin(&self) -> Option<String> {
        self.origin.read().ok().and_then(|origin| origin.clone())
    }
}

/// Answers `POST /efbx/settings/profileimage`.
///
/// The original reads the picture of the account as a text of a picture, cuts
/// it to a square of a hundred pixels and asks the backend of efbX to keep
/// it.
pub(crate) async fn profile_image(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/settings/profileimage");
    }

    let bytes = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return invalid_json(),
    };
    let Ok(document) = serde_json::from_slice::<Value>(&bytes) else {
        return invalid_json();
    };
    let data_url = document
        .get("dataUrl")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if data_url.is_empty() || data_url.chars().count() > MAX_PROFILE_IMAGE_CHARS {
        return json_response(
            StatusCode::BAD_REQUEST,
            serde_json::json!({
                "success": false,
                "error": "missing_or_oversized_image",
            }),
        );
    }

    let Some(access_code) = state.root_access_code() else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({
                "success": false,
                "error": "signed_in_user_unavailable",
            }),
        );
    };

    let picture = match normalize_profile_image(&data_url) {
        Ok(picture) => picture,
        Err(reason) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                serde_json::json!({
                    "success": false,
                    "error": reason,
                }),
            );
        }
    };

    let Some(origin) = state.user_profile.origin() else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({
                "success": false,
                "error": "profile_image_update_rejected",
                "detail": "the service of efbX is not configured",
            }),
        );
    };

    let client = match reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build() {
        Ok(client) => client,
        Err(error) => {
            return json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                serde_json::json!({
                    "success": false,
                    "error": "profile_image_update_rejected",
                    "detail": error.to_string(),
                }),
            );
        }
    };
    let Ok(response) = client
        .post(format!("{origin}updateProfileImage.php"))
        .bearer_auth(access_code)
        .header("Origin", state.local_origin.clone())
        .header("Accept", "application/json")
        .form(&[("userImg", picture.as_str())])
        .send()
        .await
    else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({
                "success": false,
                "error": "profile_image_update_rejected",
                "detail": "the service of efbX could not be reached",
            }),
        );
    };
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return json_response(
            status,
            serde_json::json!({
                "success": false,
                "error": "profile_image_update_rejected",
                "detail": body,
            }),
        );
    }
    if let Ok(cloud) = serde_json::from_str::<Value>(&body) {
        if cloud.get("success").and_then(Value::as_bool) == Some(false) {
            let reason = cloud
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("profile_image_update_rejected")
                .to_owned();
            return json_response(
                StatusCode::BAD_REQUEST,
                serde_json::json!({
                    "success": false,
                    "error": reason,
                }),
            );
        }
    }
    json_response(
        StatusCode::OK,
        serde_json::json!({
            "success": true,
            "width": PROFILE_IMAGE_SIDE,
            "height": PROFILE_IMAGE_SIDE,
            "mimeType": "image/png",
            "userImg": picture,
        }),
    )
}

/// Answers `POST /efbx/settings/username`.
///
/// The original asks the backend of efbX to keep the new name of the account.
pub(crate) async fn username(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/settings/username");
    }

    let bytes = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return invalid_json(),
    };
    let Ok(document) = serde_json::from_slice::<Value>(&bytes) else {
        return invalid_json();
    };
    let username = document
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if username.chars().count() < 3
        || username.chars().count() > 64
        || !username
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
    {
        return json_response(
            StatusCode::BAD_REQUEST,
            serde_json::json!({
                "success": false,
                "error": "invalid_username",
                "message": "Username must be between 3 and 64 characters and can only contain letters, numbers, dots, hyphens and underscores.",
            }),
        );
    }

    let Some(access_code) = state.root_access_code() else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({
                "success": false,
                "error": "signed_in_user_unavailable",
            }),
        );
    };

    let Some(origin) = state.user_profile.origin() else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({
                "success": false,
                "error": "username_service_unavailable",
            }),
        );
    };

    let client = match reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build() {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(%error, "the client of the account could not be built");
            return json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                serde_json::json!({
                    "success": false,
                    "error": "username_service_unavailable",
                }),
            );
        }
    };
    let Ok(response) = client
        .post(format!("{origin}updateUsername.php"))
        .bearer_auth(access_code)
        .header("Origin", state.local_origin.clone())
        .header("Accept", "application/json")
        .form(&[("username", username.as_str())])
        .send()
        .await
    else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({
                "success": false,
                "error": "username_service_unavailable",
            }),
        );
    };
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    let cloud = serde_json::from_str::<Value>(&body).ok();
    let accepted = status.is_success()
        && cloud
            .as_ref()
            .and_then(|cloud| cloud.get("success"))
            .and_then(Value::as_bool)
            == Some(true);
    if accepted {
        let saved = cloud
            .as_ref()
            .and_then(|cloud| cloud.get("username"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(username.as_str())
            .to_owned();
        return json_response(
            StatusCode::OK,
            serde_json::json!({
                "success": true,
                "username": saved,
            }),
        );
    }

    let reason = cloud
        .as_ref()
        .and_then(|cloud| cloud.get("error"))
        .and_then(Value::as_str)
        .unwrap_or("username_update_rejected")
        .to_owned();
    let message = cloud
        .as_ref()
        .and_then(|cloud| cloud.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("The username could not be updated.")
        .to_owned();
    let answer_status = if status.is_success() {
        StatusCode::BAD_GATEWAY
    } else {
        status
    };
    json_response(
        answer_status,
        serde_json::json!({
            "success": false,
            "error": reason,
            "message": message,
        }),
    )
}

/// Cuts the picture of the account to a square of a hundred pixels.
///
/// The original reads the picture of the account as a text of a picture of
/// PNG, JPEG, WEBP or GIF, cuts the middle of it and writes it again as a
/// picture of PNG. The port reads the pictures of PNG and JPEG, because the
/// library of pictures of the port knows no other format.
fn normalize_profile_image(data_url: &str) -> Result<String, &'static str> {
    let Some(rest) = data_url
        .strip_prefix("data:")
        .or_else(|| data_url.strip_prefix("DATA:"))
    else {
        return Err("unsupported_image_type");
    };
    let Some((kind, data)) = rest.split_once(',') else {
        return Err("unsupported_image_type");
    };
    if !kind.to_ascii_lowercase().ends_with(";base64") {
        return Err("unsupported_image_type");
    }
    let kind = kind[..kind.len() - ";base64".len()].to_ascii_lowercase();
    if !matches!(
        kind.as_str(),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) {
        return Err("unsupported_image_type");
    }
    if !data.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=' | b'\r' | b'\n')
    }) {
        return Err("unsupported_image_type");
    }
    let source = BASE64
        .decode(data.as_bytes())
        .map_err(|_| "invalid_image_base64")?;
    if source.is_empty() || source.len() > MAX_PROFILE_IMAGE_BYTES {
        return Err("image_too_large");
    }
    let mime = detect_image_mime_type(&source);
    if mime.is_empty() {
        return Err("unsupported_image_type");
    }
    let picture = image::load_from_memory(&source).map_err(|_| "invalid_image_data")?;
    let width = picture.width();
    let height = picture.height();
    if width == 0 || height == 0 || width > 12_000 || height > 12_000 {
        return Err("invalid_image_dimensions");
    }
    let side = width.min(height);
    let left = (width - side) / 2;
    let top = (height - side) / 2;
    let square = picture.crop_imm(left, top, side, side);
    let small = square.resize_exact(
        PROFILE_IMAGE_SIDE,
        PROFILE_IMAGE_SIDE,
        image::imageops::FilterType::Triangle,
    );
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(small.into())
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .map_err(|_| "invalid_image_data")?;
    Ok(BASE64.encode(bytes))
}

/// The kind of a picture, as the original reads it from the first bytes.
fn detect_image_mime_type(bytes: &[u8]) -> &'static str {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 216 && bytes[2] == 0xFF {
        return "image/jpeg";
    }
    if bytes.len() >= 8
        && bytes[0] == 137
        && bytes[1] == 80
        && bytes[2] == 78
        && bytes[3] == 71
        && bytes[4] == 13
        && bytes[5] == 10
        && bytes[6] == 26
        && bytes[7] == 10
    {
        return "image/png";
    }
    if bytes.len() >= 12
        && bytes[0] == 82
        && bytes[1] == 73
        && bytes[2] == 70
        && bytes[3] == 70
        && bytes[8] == 87
        && bytes[9] == 69
        && bytes[10] == 66
        && bytes[11] == 80
    {
        return "image/webp";
    }
    if bytes.len() >= 6
        && bytes[0] == 71
        && bytes[1] == 73
        && bytes[2] == 70
        && bytes[3] == 56
        && (bytes[4] == 55 || bytes[4] == 57)
        && bytes[5] == 97
    {
        return "image/gif";
    }
    ""
}

/// The answer of the original for a body of JSON that it cannot read.
fn invalid_json() -> Response {
    json_response(
        StatusCode::BAD_REQUEST,
        serde_json::json!({
            "success": false,
            "error": "invalid_json",
        }),
    )
}

/// A JSON response of the routes.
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
