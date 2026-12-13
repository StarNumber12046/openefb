//! The manuals of the account.
//!
//! The original connector keeps the manuals of the pilot in the folder
//! `Manuals` of the account. It answers them as a tree of folders and
//! documents, serves the documents itself and lets the frontend upload,
//! rename, move and remove them.

use std::cmp::Ordering;
use std::path::{Component, Path, PathBuf};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde_json::{json, Map, Value};

use super::AppState;

/// The largest body a manual route accepts.
///
/// The original reads the whole body of the request without a limit. The
/// port accepts a document of a size that every manual fits into.
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

/// The policy of the documents of HTML in the sandbox of the frontend.
const HTML_CONTENT_SECURITY_POLICY: &str = "sandbox allow-scripts; default-src 'self' data: blob: https: http:; style-src 'self' 'unsafe-inline' https: http:; script-src 'self' 'unsafe-inline' 'unsafe-eval' https: http:; img-src 'self' data: blob: https: http:; font-src 'self' data: https: http:;";

/// The response of `GET /efbx/manuals/get`.
pub(crate) async fn tree(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/manuals/get");
    }

    let Some(root) = manuals_root(&state) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if let Err(error) = std::fs::create_dir_all(&root) {
        tracing::warn!(%error, "failed to create the folder of the manuals");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    let children = build_children(&root, &root);
    let body =
        serde_json::to_string_pretty(&Value::Array(children)).unwrap_or_else(|_| "[]".to_owned());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// The response of `GET /efbx/manuals/render`.
pub(crate) async fn render(
    State(state): State<AppState>,
    method: Method,
    query: Option<&str>,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/manuals/render");
    }

    let Some(root) = manuals_root(&state) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Some(requested) = query_parameter(query, "path") else {
        return text_error(StatusCode::BAD_REQUEST, "Missing 'path' parameter.");
    };
    if requested.trim().is_empty() {
        return text_error(StatusCode::BAD_REQUEST, "Missing 'path' parameter.");
    }

    let Some(path) = resolve_inside(&root, &requested) else {
        return text_error(StatusCode::FORBIDDEN, "Forbidden path.");
    };
    let Some(document_type) = document_type(&file_name_of_path(&path)) else {
        return text_error(StatusCode::NOT_FOUND, "Manual not found.");
    };
    if !path.is_file() {
        return text_error(StatusCode::NOT_FOUND, "Manual not found.");
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return text_error(StatusCode::NOT_FOUND, "Manual not found.");
    };

    let mut response = Response::new(Body::from(bytes));
    let content_type = if document_type == "html" {
        "text/html; charset=utf-8"
    } else {
        "application/pdf"
    };
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if document_type == "html" {
        response.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(HTML_CONTENT_SECURITY_POLICY),
        );
    }
    response
}

/// The response of `POST /efbx/manuals/upload`.
pub(crate) async fn upload(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/manuals/upload");
    }

    let Some(root) = manuals_root(&state) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let body = match read_json(request).await {
        Ok(body) => body,
        Err(_) => return text_error(StatusCode::BAD_REQUEST, "Invalid upload payload."),
    };
    if let Err(error) = std::fs::create_dir_all(&root) {
        tracing::warn!(%error, "failed to create the folder of the manuals");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    let folder_path = text_field(&body, "folderPath").trim().to_owned();
    let file_name = text_field(&body, "fileName");
    let file_base64 = text_field(&body, "fileBase64");

    let Some(destination_folder) = resolve_inside(&root, &folder_path) else {
        return text_error(StatusCode::FORBIDDEN, "Forbidden destination folder.");
    };
    if let Err(error) = std::fs::create_dir_all(&destination_folder) {
        tracing::warn!(%error, "failed to create the folder of the manual");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    let file_name = file_name_of(&file_name);
    if file_name.trim().is_empty() {
        return text_error(StatusCode::BAD_REQUEST, "Missing file name.");
    }
    let Some(document_type) = document_type(&file_name) else {
        return text_error(
            StatusCode::BAD_REQUEST,
            "Only PDF and HTML files are allowed.",
        );
    };
    if file_base64.trim().is_empty() {
        return text_error(StatusCode::BAD_REQUEST, "Missing file data.");
    }
    let Some(bytes) = decode_base64(&file_base64) else {
        return text_error(StatusCode::BAD_REQUEST, "Invalid file data.");
    };
    if bytes.is_empty() {
        return text_error(StatusCode::BAD_REQUEST, "The uploaded document is empty.");
    }
    if document_type == "pdf" && !bytes.starts_with(b"%PDF") {
        return text_error(StatusCode::BAD_REQUEST, "Uploaded file is not a valid PDF.");
    }

    let destination = unique_destination(&destination_folder, &file_name);
    if let Err(error) = std::fs::write(&destination, &bytes) {
        tracing::warn!(%error, "failed to store the manual");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    json_response(json!({
        "ok": true,
        "message": "Manual uploaded successfully.",
        "savedPath": relative_path(&root, &destination),
    }))
}

/// The response of `POST /efbx/manuals/createfolder`.
pub(crate) async fn create_folder(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/manuals/createfolder");
    }

    let Some(root) = manuals_root(&state) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let body = match read_json(request).await {
        Ok(body) => body,
        Err(_) => return text_error(StatusCode::BAD_REQUEST, "Invalid folder payload."),
    };
    if let Err(error) = std::fs::create_dir_all(&root) {
        tracing::warn!(%error, "failed to create the folder of the manuals");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    let parent_path = text_field(&body, "parentFolderPath").trim().to_owned();
    let folder_name = text_field(&body, "folderName").trim().to_owned();

    let Some(parent) = resolve_inside(&root, &parent_path) else {
        return text_error(StatusCode::FORBIDDEN, "Forbidden destination folder.");
    };
    if !parent.is_dir() {
        return text_error(StatusCode::NOT_FOUND, "Parent folder does not exist.");
    }
    if folder_name.is_empty() {
        return text_error(StatusCode::BAD_REQUEST, "Folder name is required.");
    }
    if contains_invalid_file_name_char(&folder_name) {
        return text_error(
            StatusCode::BAD_REQUEST,
            "Folder name contains invalid characters.",
        );
    }
    if folder_name == "." || folder_name == ".." {
        return text_error(StatusCode::BAD_REQUEST, "Invalid folder name.");
    }

    let Some(created) = contains_inside(&root, &parent.join(&folder_name)) else {
        return text_error(StatusCode::FORBIDDEN, "Forbidden folder path.");
    };
    if created.exists() {
        return text_error(
            StatusCode::CONFLICT,
            "A folder with that name already exists.",
        );
    }
    if let Err(error) = std::fs::create_dir_all(&created) {
        tracing::warn!(%error, "failed to create the folder of the manual");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    json_response(json!({
        "ok": true,
        "message": "Folder created successfully.",
        "createdPath": relative_path(&root, &created),
    }))
}

/// The response of `POST /efbx/manuals/rename`.
pub(crate) async fn rename(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/manuals/rename");
    }

    let Some(root) = manuals_root(&state) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let body = match read_json(request).await {
        Ok(body) => body,
        Err(_) => return text_error(StatusCode::BAD_REQUEST, "Invalid rename payload."),
    };
    if let Err(error) = std::fs::create_dir_all(&root) {
        tracing::warn!(%error, "failed to create the folder of the manuals");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    let requested = text_field(&body, "relativePath").trim().to_owned();
    let item_type = text_field(&body, "itemType").trim().to_ascii_lowercase();
    let new_name = text_field(&body, "newName").trim().to_owned();

    if requested.is_empty() || new_name.is_empty() {
        return text_error(StatusCode::BAD_REQUEST, "Missing path or new name.");
    }
    if contains_invalid_file_name_char(&new_name) || new_name == "." || new_name == ".." {
        return text_error(StatusCode::BAD_REQUEST, "Invalid new name.");
    }

    let Some(source) = resolve_inside(&root, &requested) else {
        return text_error(StatusCode::FORBIDDEN, "Forbidden path.");
    };

    match item_type.as_str() {
        "folder" => {
            if !source.is_dir() {
                return text_error(StatusCode::NOT_FOUND, "Folder not found.");
            }
            let Some(parent) = source.parent() else {
                return text_error(StatusCode::BAD_REQUEST, "Cannot rename root folder.");
            };
            let destination = parent.join(&new_name);
            if destination.exists() {
                return text_error(
                    StatusCode::CONFLICT,
                    "An item with that name already exists.",
                );
            }
            if let Err(error) = std::fs::rename(&source, &destination) {
                tracing::warn!(%error, "failed to rename the folder of the manual");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        }
        "pdf" | "html" => {
            if !source.is_file() {
                return text_error(StatusCode::NOT_FOUND, "File not found.");
            }
            let source_extension = extension_of(&file_name_of_path(&source));
            let target_name = if extension_of(&new_name).trim().is_empty() {
                format!("{new_name}{source_extension}")
            } else {
                if document_type(&new_name) != Some(item_type.as_str()) {
                    return text_error(
                        StatusCode::BAD_REQUEST,
                        "The file extension must match the document type.",
                    );
                }
                new_name.clone()
            };
            let Some(parent) = source.parent() else {
                return text_error(StatusCode::BAD_REQUEST, "Invalid file path.");
            };
            let destination = parent.join(&target_name);
            if destination.exists() {
                return text_error(
                    StatusCode::CONFLICT,
                    "An item with that name already exists.",
                );
            }
            if let Err(error) = std::fs::rename(&source, &destination) {
                tracing::warn!(%error, "failed to rename the manual");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        }
        _ => return text_error(StatusCode::BAD_REQUEST, "Invalid item type."),
    }

    ok_response()
}

/// The response of `POST /efbx/manuals/delete`.
pub(crate) async fn delete(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/manuals/delete");
    }

    let Some(root) = manuals_root(&state) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let body = match read_json(request).await {
        Ok(body) => body,
        Err(_) => return text_error(StatusCode::BAD_REQUEST, "Invalid delete payload."),
    };
    if let Err(error) = std::fs::create_dir_all(&root) {
        tracing::warn!(%error, "failed to create the folder of the manuals");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    let requested = text_field(&body, "relativePath").trim().to_owned();
    let item_type = text_field(&body, "itemType").trim().to_ascii_lowercase();

    if requested.is_empty() {
        return text_error(StatusCode::BAD_REQUEST, "Missing item path.");
    }
    let Some(target) = resolve_inside(&root, &requested) else {
        return text_error(StatusCode::FORBIDDEN, "Forbidden path.");
    };
    if target == root {
        return text_error(StatusCode::BAD_REQUEST, "Cannot delete the manuals root.");
    }

    match item_type.as_str() {
        "folder" => {
            if !target.is_dir() {
                return text_error(StatusCode::NOT_FOUND, "Folder not found.");
            }
            if let Err(error) = std::fs::remove_dir_all(&target) {
                tracing::warn!(%error, "failed to remove the folder of the manual");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        }
        "pdf" | "html" => {
            if !target.is_file() {
                return text_error(StatusCode::NOT_FOUND, "File not found.");
            }
            if let Err(error) = std::fs::remove_file(&target) {
                tracing::warn!(%error, "failed to remove the manual");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        }
        _ => return text_error(StatusCode::BAD_REQUEST, "Invalid item type."),
    }

    ok_response()
}

/// The response of `POST /efbx/manuals/move`.
pub(crate) async fn move_document(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/manuals/move");
    }

    let Some(root) = manuals_root(&state) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let body = match read_json(request).await {
        Ok(body) => body,
        Err(_) => return text_error(StatusCode::BAD_REQUEST, "Invalid move payload."),
    };
    if let Err(error) = std::fs::create_dir_all(&root) {
        tracing::warn!(%error, "failed to create the folder of the manuals");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    let requested = text_field(&body, "relativePath").trim().to_owned();
    let target_folder = text_field(&body, "targetFolderPath").trim().to_owned();
    let item_type = text_field(&body, "itemType").trim().to_ascii_lowercase();

    if requested.is_empty() || (item_type != "pdf" && item_type != "html") {
        return text_error(
            StatusCode::BAD_REQUEST,
            "Missing source path or invalid document type.",
        );
    }

    let Some(source) = resolve_inside(&root, &requested) else {
        return text_error(StatusCode::FORBIDDEN, "Forbidden path.");
    };
    let Some(target_folder) = resolve_inside(&root, &target_folder) else {
        return text_error(StatusCode::FORBIDDEN, "Forbidden path.");
    };
    if !source.is_file() {
        return text_error(StatusCode::NOT_FOUND, "File not found.");
    }
    if document_type(&file_name_of_path(&source)) != Some(item_type.as_str()) {
        return text_error(
            StatusCode::BAD_REQUEST,
            "The source file does not match the document type.",
        );
    }
    if !target_folder.is_dir() {
        return text_error(StatusCode::NOT_FOUND, "Target folder not found.");
    }

    let destination = target_folder.join(file_name_of_path(&source));
    if destination.exists() {
        return text_error(StatusCode::CONFLICT, "File already exists in target.");
    }
    if let Err(error) = std::fs::rename(&source, &destination) {
        tracing::warn!(%error, "failed to move the manual");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    ok_response()
}

/// The folder that holds the manuals of the account.
fn manuals_root(state: &AppState) -> Option<PathBuf> {
    state
        .app_data
        .manuals_folder()
        .as_deref()
        .and_then(normalise)
}

/// Builds the children of a folder of the tree of the manuals.
///
/// The original puts the folders before the documents and sorts both of
/// them without regard to case.
fn build_children(root: &Path, folder: &Path) -> Vec<Value> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };

    let mut folders: Vec<(String, PathBuf)> = Vec::new();
    let mut documents: Vec<(String, PathBuf, std::fs::Metadata)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if metadata.is_dir() {
            folders.push((name, path));
        } else if metadata.is_file() && document_type(&name).is_some() {
            documents.push((name, path, metadata));
        }
    }
    folders.sort_by(|left, right| compare_ignore_case(&left.0, &right.0));
    documents.sort_by(|left, right| compare_ignore_case(&left.0, &right.0));

    let mut children = Vec::new();
    for (_, path) in folders {
        let relative = relative_path(root, &path);
        let title = file_name_of_path(&path);
        children.push(json!({
            "id": format!("folder-{}", sanitise_id_part(&relative)),
            "type": "folder",
            "title": title,
            "relativePath": relative,
            "children": build_children(root, &path),
        }));
    }
    for (name, path, metadata) in documents {
        let relative = relative_path(root, &path);
        let Some(document_type) = document_type(&name) else {
            continue;
        };
        let modified = metadata.modified().ok();
        children.push(json!({
            "id": format!("manual-{}", sanitise_id_part(&relative)),
            "type": document_type,
            "title": file_stem(&name),
            "subtitle": modified.map(super::local_time::format_day).unwrap_or_default(),
            "url": format!("/efbx/manuals/render?path={}", super::escape_data_string(&relative)),
            "relativePath": relative,
            "fileName": name,
            "lastModifiedUtc": super::utc::format_utc(modified).unwrap_or_default(),
            "sizeBytes": metadata.len(),
        }));
    }
    children
}

/// The type of a document of the manuals.
///
/// The original accepts the documents of PDF and of HTML.
fn document_type(name: &str) -> Option<&'static str> {
    let extension = extension_of(name);
    if extension.eq_ignore_ascii_case(".pdf") {
        Some("pdf")
    } else if extension.eq_ignore_ascii_case(".html") || extension.eq_ignore_ascii_case(".htm") {
        Some("html")
    } else {
        None
    }
}

/// The extension of a name, the way `Path.GetExtension` finds it.
fn extension_of(name: &str) -> String {
    let bytes = name.as_bytes();
    for index in (0..bytes.len()).rev() {
        let byte = bytes[index];
        if byte == b'.' {
            return if index != bytes.len() - 1 {
                name[index..].to_owned()
            } else {
                String::new()
            };
        }
        if byte == b'/' || byte == b'\\' {
            break;
        }
    }
    String::new()
}

/// The name of a path without its extension.
fn file_stem(name: &str) -> String {
    let bytes = name.as_bytes();
    for index in (0..bytes.len()).rev() {
        let byte = bytes[index];
        if byte == b'.' {
            return if index != bytes.len() - 1 {
                name[..index].to_owned()
            } else {
                name.to_owned()
            };
        }
        if byte == b'/' || byte == b'\\' {
            break;
        }
    }
    name.to_owned()
}

/// The name of a path, the way `Path.GetFileName` finds it.
fn file_name_of(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let last = path.as_bytes()[path.len() - 1];
    if last == b'/' || last == b'\\' {
        return String::new();
    }
    match path.rfind(['/', '\\']) {
        Some(index) => path[index + 1..].to_owned(),
        None => path.to_owned(),
    }
}

/// The name of a path on the disk, the way `Path.GetFileName` finds it.
fn file_name_of_path(path: &Path) -> String {
    file_name_of(&path.to_string_lossy())
}

/// The part of a path that lies inside the folder of the manuals.
///
/// The original replaces the separator of the path with the separator of
/// the system and reports the path relative to the folder of the manuals.
fn relative_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Resolves a relative path inside the folder of the manuals.
///
/// The original combines the path with the folder of the manuals and
/// refuses every path that leaves the folder.
fn resolve_inside(root: &Path, relative: &str) -> Option<PathBuf> {
    let candidate = Path::new(relative);
    if candidate.is_absolute() || candidate.has_root() {
        return None;
    }
    let mut resolved = root.to_path_buf();
    for component in candidate.components() {
        match component {
            Component::Normal(part) => resolved.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if !resolved.pop() {
                    return None;
                }
            }
            Component::Prefix(_) | Component::RootDir => return None,
        }
    }
    contains_inside(root, &resolved)
}

/// Whether a path lies inside the folder of the manuals.
fn contains_inside(root: &Path, candidate: &Path) -> Option<PathBuf> {
    let normalised = normalise(candidate)?;
    if normalised == root || normalised.starts_with(root) {
        Some(normalised)
    } else {
        None
    }
}

/// Removes the relative parts of a path.
fn normalise(path: &Path) -> Option<PathBuf> {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => result.push(prefix.as_os_str()),
            Component::RootDir => result.push(std::path::MAIN_SEPARATOR.to_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !result.pop() {
                    return None;
                }
            }
            Component::Normal(part) => result.push(part),
        }
    }
    Some(result)
}

/// The identifier of an item of the tree of the manuals.
///
/// The original builds the identifier from the letters, the digits and the
/// separators of the relative path.
fn sanitise_id_part(value: &str) -> String {
    if value.trim().is_empty() {
        return "item".to_owned();
    }
    let mut sanitised = String::with_capacity(value.len());
    for character in value.to_lowercase().chars() {
        if character.is_alphanumeric() {
            sanitised.push(character);
        } else if character == ' ' || character == '-' || character == '_' || character == '.' {
            sanitised.push('-');
        }
    }
    let trimmed = sanitised.trim_matches('-');
    if trimmed.is_empty() {
        "item".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Whether a name holds a character that Windows does not allow in a name.
fn contains_invalid_file_name_char(name: &str) -> bool {
    name.chars().any(|character| {
        matches!(character, '"' | '<' | '>' | '|' | ':' | '*' | '?' | '\\')
            || (character as u32) < 32
    })
}

/// The path of a document that does not exist yet.
///
/// The original appends a number to the name of the document until the name
/// is free.
fn unique_destination(folder: &Path, name: &str) -> PathBuf {
    let candidate = folder.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let base = file_stem(name);
    let extension = extension_of(name);
    let mut counter = 2;
    loop {
        let candidate = folder.join(format!("{base} ({counter}){extension}"));
        if !candidate.exists() {
            return candidate;
        }
        counter += 1;
    }
}

/// The data of a document, the way `Convert.FromBase64String` reads it.
///
/// The original ignores the white space of the payload.
fn decode_base64(value: &str) -> Option<Vec<u8>> {
    let compact: String = value
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    BASE64.decode(compact.as_bytes()).ok()
}

/// Compares two names without regard to case.
fn compare_ignore_case(left: &str, right: &str) -> Ordering {
    left.to_ascii_uppercase().cmp(&right.to_ascii_uppercase())
}

/// The value of a query parameter.
fn query_parameter(query: Option<&str>, name: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key.eq_ignore_ascii_case(name) {
            return Some(super::percent_decode(value));
        }
    }
    None
}

/// The text of a field of the body of a request.
///
/// The original compares the names of the fields without regard to case.
fn text_field(body: &Map<String, Value>, name: &str) -> String {
    body.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| super::json_text(Some(value)))
        .unwrap_or_default()
}

/// Reads the body of a request as a JSON object.
async fn read_json(request: Request) -> Result<Map<String, Value>, ()> {
    let bytes = axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES)
        .await
        .map_err(|_| ())?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(()),
    }
}

/// The answer of the original connector when the item was changed.
fn ok_response() -> Response {
    json_response(json!({ "ok": true }))
}

/// A JSON response of the manuals.
fn json_response(value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// An answer with an error message.
fn text_error(status: StatusCode, error: &str) -> Response {
    let mut response = Response::new(Body::from(error.to_owned()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
}

#[cfg(test)]
mod tests {
    use super::{
        compare_ignore_case, document_type, extension_of, file_name_of, file_stem,
        sanitise_id_part, unique_destination,
    };
    use std::cmp::Ordering;

    #[test]
    fn finds_the_type_of_a_document() {
        assert_eq!(document_type("manual.pdf"), Some("pdf"));
        assert_eq!(document_type("manual.PDF"), Some("pdf"));
        assert_eq!(document_type("manual.html"), Some("html"));
        assert_eq!(document_type("manual.htm"), Some("html"));
        assert_eq!(document_type("manual.txt"), None);
        assert_eq!(document_type("manual"), None);
    }

    #[test]
    fn finds_the_extension_of_a_name() {
        assert_eq!(extension_of("manual.pdf"), ".pdf");
        assert_eq!(extension_of("manual."), "");
        assert_eq!(extension_of("manual"), "");
        assert_eq!(extension_of(".pdf"), ".pdf");
        assert_eq!(extension_of("folder/manual.pdf"), ".pdf");
    }

    #[test]
    fn finds_the_name_without_the_extension() {
        assert_eq!(file_stem("manual.pdf"), "manual");
        assert_eq!(file_stem("a.b.pdf"), "a.b");
        assert_eq!(file_stem("manual"), "manual");
    }

    #[test]
    fn finds_the_name_of_a_path() {
        assert_eq!(file_name_of("manual.pdf"), "manual.pdf");
        assert_eq!(file_name_of("folder/manual.pdf"), "manual.pdf");
        assert_eq!(file_name_of("folder\\manual.pdf"), "manual.pdf");
        assert_eq!(file_name_of("folder/"), "");
        assert_eq!(file_name_of(""), "");
    }

    #[test]
    fn builds_the_identifier_of_an_item() {
        assert_eq!(sanitise_id_part("folder/manual.pdf"), "foldermanual-pdf");
        assert_eq!(sanitise_id_part("Aircraft Type"), "aircraft-type");
        assert_eq!(sanitise_id_part("..."), "item");
        assert_eq!(sanitise_id_part(""), "item");
    }

    #[test]
    fn compares_the_names_without_regard_to_case() {
        assert_eq!(compare_ignore_case("alpha", "Beta"), Ordering::Less);
        assert_eq!(compare_ignore_case("alpha", "alpha"), Ordering::Equal);
    }

    #[test]
    fn keeps_the_name_of_a_document_that_exists() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-manuals-unique-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&directory).expect("create the test directory");
        std::fs::write(directory.join("manual.pdf"), b"%PDF").expect("write the manual");

        let destination = unique_destination(&directory, "manual.pdf");
        assert_eq!(
            destination.file_name().and_then(|name| name.to_str()),
            Some("manual (2).pdf")
        );

        let _ = std::fs::remove_dir_all(&directory);
    }
}
