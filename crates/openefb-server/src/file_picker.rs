//! The picker of the files that the frontend of efbX uploads.
//!
//! The original connector answers `POST /efbx/desktop/upload-picker` with the
//! file that the pilot chose in the dialog of the file system of Windows. The
//! request carries a key that the frontend received with the page, so that no
//! other program may ask for a file of the pilot.
//!
//! The port keeps the same guard, the same kinds of files and the same
//! answers. The dialog itself lives behind the seam of the picker of the
//! paths, because the server cannot open a window of its own.
//!
//! The source is the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`: the route at the line
//! 44359, the script of the frontend at the line 3651 and the key at the
//! line 3593.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::body::Body;
use axum::extract::{ConnectInfo, Extension, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use tokio_util::io::ReaderStream;

use super::AppState;

/// The script that the frontend runs to open the picker.
pub(crate) const PICKER_SCRIPT: &str = include_str!("upload_picker.js");

/// The place of the key of the picker in the script of the frontend.
const KEY_PLACEHOLDER: &str = "__EFBX_PICKER_KEY__";

/// The place of the address of the connector in the script of the frontend.
const ORIGIN_PLACEHOLDER: &str = "__EFBX_LOCAL_ORIGIN__";

/// The kind of the file that the frontend asks for.
#[derive(Debug, Clone, Copy)]
struct PickerKind {
    /// The title of the dialog of Windows.
    title: &'static str,
    /// The filter of the files of the dialog of Windows.
    filter: &'static str,
    /// The most bytes that the file may hold.
    max_bytes: u64,
}

/// The kinds of the files that the frontend may choose.
///
/// The original answers the kinds that it does not know with the number 400.
const KINDS: &[(&str, PickerKind)] = &[
    (
        "profile",
        PickerKind {
            title: "Choose a profile picture",
            filter: "Images|*.png;*.jpg;*.jpeg;*.webp;*.gif",
            max_bytes: 10_485_760,
        },
    ),
    (
        "background",
        PickerKind {
            title: "Choose a custom background",
            filter: "Images|*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp;*.avif;*.ico;*.svg;*.tif;*.tiff;*.heic;*.heif;*.jfif|All files|*.*",
            max_bytes: 12_582_912,
        },
    ),
    (
        "volanta",
        PickerKind {
            title: "Choose a Volanta export",
            filter: "ZIP archives|*.zip",
            max_bytes: 262_144_000,
        },
    ),
];

/// The service of the picker of the files.
///
/// The service holds the key that the frontend carries and the gate that
/// refuses a second picker while the first one is open.
pub(crate) struct FilePickerService {
    /// The key that the frontend carries in its request.
    key: String,
    /// Whether a picker is open.
    busy: AtomicBool,
}

impl FilePickerService {
    /// Builds the service of the picker.
    ///
    /// The original draws the key from 32 bytes of the generator of the
    /// numbers of the operating system when the connector starts, and it
    /// writes them as a hexadecimal text in capital letters.
    pub(crate) fn new() -> Result<Self, std::io::Error> {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|error| {
            std::io::Error::other(format!(
                "failed to create the key of the file picker: {error}"
            ))
        })?;
        let key = bytes
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<String>();
        Ok(Self {
            key,
            busy: AtomicBool::new(false),
        })
    }

    /// The key that the frontend carries in its request.
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    /// Whether the key of the request is the key of the service.
    ///
    /// The original compares the two keys without the time that the
    /// comparison takes, so the port does the same.
    pub(crate) fn accepts_key(&self, key: &str) -> bool {
        let expected = self.key.as_bytes();
        let supplied = key.as_bytes();
        if expected.len() != supplied.len() {
            return false;
        }
        let mut difference = 0_u8;
        for (left, right) in expected.iter().zip(supplied.iter()) {
            difference |= left ^ right;
        }
        difference == 0
    }

    /// Claims the picker of the service.
    ///
    /// The original holds a gate of one place while the dialog of Windows is
    /// open, and it answers the second request with the number 409.
    fn claim(&self) -> bool {
        self.busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// Releases the picker of the service.
    fn release(&self) {
        self.busy.store(false, Ordering::SeqCst);
    }
}

/// The script of the frontend with the key of the picker.
///
/// The original writes the key of the picker into the script that it adds to
/// every page of the window of efbX. It writes the address of the connector
/// as a JSON text, so the script of the frontend stays valid JavaScript.
pub(crate) fn picker_script(key: &str, local_origin: &str) -> String {
    let origin = serde_json::to_string(local_origin).unwrap_or_else(|_| "\"\"".to_owned());
    PICKER_SCRIPT
        .replace(KEY_PLACEHOLDER, key)
        .replace(ORIGIN_PLACEHOLDER, &origin)
}

/// Answers `POST /efbx/desktop/upload-picker`.
///
/// The original only answers the request of the frontend of the window of
/// efbX, because the request carries the key of the picker and the address of
/// the connector.
pub(crate) async fn upload_picker(
    State(state): State<AppState>,
    method: Method,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/desktop/upload-picker");
    }

    // The original refuses the request that does not come from the window of
    // efbX on this computer, that does not carry the address of the connector
    // or that carries a key that is not the key of the picker.
    let loopback = connect_info
        .as_ref()
        .is_some_and(|extension| extension.0.ip().is_loopback());
    let authority = request_authority(&headers);
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let key = headers
        .get("x-efbx-picker-key")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if !loopback
        || authority.as_deref() != Some(state.local_origin.as_str())
        || origin != state.local_origin
        || !state.file_picker.accepts_key(key)
    {
        return StatusCode::FORBIDDEN.into_response();
    }

    let kind = headers
        .get("x-efbx-picker-kind")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let Some((_, kind)) = KINDS.iter().find(|(name, _)| *name == kind) else {
        // The original answers the kind that it does not know with the number
        // 400 and without a body.
        return StatusCode::BAD_REQUEST.into_response();
    };

    if !state.file_picker.claim() {
        return json_response(
            StatusCode::CONFLICT,
            json!({
                "error": "A file picker is already open.",
            }),
        );
    }

    let answer = state
        .local_preferences
        .path_picker()
        .pick_file(kind.title, kind.filter)
        .await;
    state.file_picker.release();

    let selected = match answer {
        Ok(selected) => selected,
        Err(error) => {
            // The original answers the refusal of the window with the number
            // 503 and every other failure of the dialog with the number 500.
            let status = if error == "gui_not_available" {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            return json_response(
                status,
                json!({
                    "error": "Unable to open or read the selected file.",
                }),
            );
        }
    };

    let Some(path) = selected else {
        // The original answers the cancellation of the pilot with the number
        // 204 and without a body.
        return StatusCode::NO_CONTENT.into_response();
    };

    let metadata = match tokio::fs::metadata(&path).await {
        Ok(metadata) => metadata,
        Err(_) => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "error": "Unable to open or read the selected file.",
                }),
            );
        }
    };
    let length = metadata.len();
    if length > kind.max_bytes {
        return json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({
                "error": format!(
                    "The selected file exceeds the {} MB limit.",
                    kind.max_bytes / 1_048_576
                ),
            }),
        );
    }

    let file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(_) => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "error": "Unable to open or read the selected file.",
                }),
            );
        }
    };
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let body = Body::from_stream(ReaderStream::new(file));
    let mut response = Response::new(body);
    *response.status_mut() = StatusCode::OK;
    let response_headers = response.headers_mut();
    response_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type_of(&path)),
    );
    response_headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&length.to_string()).expect("a valid content length"),
    );
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response_headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(value) = HeaderValue::from_str(&escape_file_name(&name)) {
        response_headers.insert(HeaderName::from_static("x-efbx-file-name"), value);
    }
    response
}

/// The authority of the request, like the original reads it.
///
/// The original compares the authority of the request with the address of the
/// connector, and the authority of the request comes from the header of the
/// host.
fn request_authority(headers: &HeaderMap) -> Option<String> {
    let host = headers.get(header::HOST)?.to_str().ok()?;
    Some(format!("http://{host}"))
}

/// The content type of a file, like the original names it.
///
/// The original names the type of the file with its extension and falls back
/// to the type of a file of any kind.
fn content_type_of(path: &std::path::Path) -> &'static str {
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        "tif" | "tiff" => "image/tiff",
        "zip" => "application/zip",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "avif" => "image/avif",
        _ => "application/octet-stream",
    }
}

/// The name of the file of the answer, like the original escapes it.
///
/// The original escapes the name of the file with the rules of the address of
/// the internet, so that the name may hold every character of a name of a
/// file of Windows.
fn escape_file_name(name: &str) -> String {
    let mut escaped = String::with_capacity(name.len());
    for byte in name.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                escaped.push(*byte as char);
            }
            _ => escaped.push_str(&format!("%{byte:02X}")),
        }
    }
    escaped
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
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The answer of the picker for a file that the frontend asks for.
#[cfg(test)]
mod tests {
    use super::{
        content_type_of, escape_file_name, picker_script, FilePickerService, PICKER_SCRIPT,
    };

    #[test]
    fn names_the_type_of_a_file() {
        assert_eq!(
            content_type_of(std::path::Path::new("picture.PNG")),
            "image/png"
        );
        assert_eq!(
            content_type_of(std::path::Path::new("picture.jpeg")),
            "image/jpeg"
        );
        assert_eq!(
            content_type_of(std::path::Path::new("export.zip")),
            "application/zip"
        );
        assert_eq!(
            content_type_of(std::path::Path::new("notes.txt")),
            "application/octet-stream"
        );
    }

    #[test]
    fn escapes_the_name_of_a_file() {
        assert_eq!(escape_file_name("a b.png"), "a%20b.png");
        assert_eq!(escape_file_name("caf\u{e9}.png"), "caf%C3%A9.png");
    }

    #[test]
    fn refuses_a_key_that_is_not_its_own() {
        let service = FilePickerService::new().expect("the service");
        assert!(service.accepts_key(service.key()));
        assert!(!service.accepts_key(""));
        assert!(!service.accepts_key("0000"));
    }

    #[test]
    fn writes_the_key_into_the_script_of_the_frontend() {
        assert!(PICKER_SCRIPT.contains("__EFBX_PICKER_KEY__"));
        assert!(PICKER_SCRIPT.contains("__EFBX_LOCAL_ORIGIN__"));
    }

    #[test]
    fn writes_the_address_into_the_script_as_a_text() {
        // The original writes the address of the connector as a JSON text,
        // so the script of the frontend stays valid JavaScript.
        let script = picker_script("ABCD", "http://localhost:35810");
        assert!(!script.contains("__EFBX_PICKER_KEY__"));
        assert!(!script.contains("__EFBX_LOCAL_ORIGIN__"));
        assert!(script.contains("if (location.origin !== \"http://localhost:35810\") return;"));
        assert!(script.contains("'X-EFBX-Picker-Key': 'ABCD'"));
    }

    #[test]
    fn escapes_the_address_of_the_connector() {
        let script = picker_script("ABCD", "http://localhost:35810\"; alert(1); //");
        // The quote of the address is escaped, so the text of the script stays
        // inside its string.
        assert!(script.contains(
            r#"if (location.origin !== "http://localhost:35810\"; alert(1); //") return;"#
        ));
    }
}
