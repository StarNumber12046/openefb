//! The repository of the packages of the application store of efbX.
//!
//! The original connector downloads the package of an application from the
//! repository of efbX, verifies it against the hash that the repository
//! publishes, extracts it in a temporary folder and replaces the folder of the
//! installed application with the extracted one.
//!
//! The repository and the service that keeps the records of the installations
//! live in the backend of efbX, so their addresses are configurable and the
//! port has no address of its own: a missing address disables the parts that
//! need it.
//!
//! The source is the decompiled `Program.cs` (`DownloadAndExtractEfbFilesAsync`)
//! and `WebServer.cs` of `efbPro_Connector` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::io::Read;
use std::path::Path;
use std::sync::RwLock;
use std::time::Duration;

use reqwest::Client;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The time that the client of the repository waits for the package.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

/// The time between two attempts of the download.
const RETRY_DELAY: Duration = Duration::from_millis(1500);

/// The number of attempts of the download.
const ATTEMPTS: usize = 3;

/// The largest package that the port accepts.
const PACKAGE_LIMIT: u64 = 2 * 1024 * 1024 * 1024;

/// The failure of the download of a package.
///
/// The original retries the failures of the network and of the disk and gives
/// up on the failures of the package itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PackageError {
    /// The failure may be retried.
    Retryable(String),
    /// The package itself is wrong.
    Fatal(String),
}

impl PackageError {
    /// The message of the failure.
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Retryable(message) | Self::Fatal(message) => message,
        }
    }

    /// Whether the failure may be retried.
    pub(crate) fn retryable(&self) -> bool {
        matches!(self, Self::Retryable(_))
    }
}

impl std::fmt::Display for PackageError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

/// The repository of the packages of the application store.
///
/// The original asks the repository of efbX for the package of an application
/// and the backend of efbX for the records of the installations.
pub(crate) struct AppRepository {
    /// The client of the repository.
    client: Client,
    /// The address of the repository of the packages.
    repository: RwLock<Option<String>>,
    /// The address of the service that keeps the records of the installations.
    records: RwLock<Option<String>>,
    /// The address of the service that keeps the order of the applications.
    order: RwLock<Option<String>>,
}

impl std::fmt::Debug for AppRepository {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AppRepository")
            .field("repository", &self.repository())
            .field("records", &self.records())
            .field("order", &self.order())
            .finish()
    }
}

impl AppRepository {
    /// Builds the repository of the packages.
    ///
    /// The original names the addresses of the services of efbX in its own
    /// code, and the port keeps them, so that the port works against the
    /// services of efbX. The environment may replace every address, so that
    /// the port may work against another backend later.
    pub(crate) fn new() -> Self {
        let client = Client::builder()
            .timeout(DOWNLOAD_TIMEOUT)
            .build()
            .unwrap_or_default();
        Self {
            client,
            repository: RwLock::new(
                super::vendor::service_address(
                    super::vendor::REPOSITORY_VARIABLE,
                    super::vendor::REPOSITORY,
                )
                .map(|origin| with_trailing_slash(origin)),
            ),
            records: RwLock::new(
                super::vendor::service_address(
                    super::vendor::RECORDS_VARIABLE,
                    super::vendor::RECORDS,
                )
                .map(|origin| with_trailing_slash(origin)),
            ),
            order: RwLock::new(
                super::vendor::service_address(super::vendor::ORDER_VARIABLE, super::vendor::ORDER)
                    .map(|origin| with_trailing_slash(origin)),
            ),
        }
    }

    /// Selects the address of the repository of the packages.
    ///
    /// The original names the repository of efbX. The port keeps the address
    /// of the original, and the environment or the caller may replace it, so
    /// that the port may work against another repository. A missing value
    /// disables the download of the packages.
    pub(crate) fn set_repository_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.repository.write() {
            *configured = origin.map(with_trailing_slash);
        }
    }

    /// Selects the address of the service of the records of the installations.
    ///
    /// The original names the backend of efbX. The port keeps the address of
    /// the original, and the environment or the caller may replace it, so that
    /// the port may work against another backend. A missing value disables the
    /// records of the installations.
    pub(crate) fn set_records_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.records.write() {
            *configured = origin.map(with_trailing_slash);
        }
    }

    /// Selects the address of the service of the order of the applications.
    ///
    /// The original names the web service of efbX. The port keeps the address
    /// of the original, and the environment or the caller may replace it, so
    /// that the port may work against another service. A missing value keeps
    /// the order of the applications on the disk of the account.
    pub(crate) fn set_order_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.order.write() {
            *configured = origin.map(with_trailing_slash);
        }
    }

    /// The address of the repository of the packages.
    fn repository(&self) -> Option<String> {
        self.repository
            .read()
            .ok()
            .and_then(|origin| origin.clone())
    }

    /// The address of the service of the records of the installations.
    fn records(&self) -> Option<String> {
        self.records.read().ok().and_then(|origin| origin.clone())
    }

    /// The address of the service of the order of the applications.
    fn order(&self) -> Option<String> {
        self.order.read().ok().and_then(|origin| origin.clone())
    }

    /// Downloads the package of an application and installs it.
    ///
    /// The original downloads the package of the repository, verifies it
    /// against the hash that the repository publishes, extracts it in a
    /// temporary folder and replaces the folder of the installed application
    /// with the extracted one. A failure of the network or of the disk is
    /// retried up to three times.
    pub(crate) async fn download_package(
        &self,
        repo_id: &str,
        folder_name: &str,
        root: &Path,
        stream: &str,
        token: &str,
        progress: &(dyn Fn(i64, &str) + Send + Sync),
    ) -> Result<(), PackageError> {
        if !is_valid_package_name(repo_id) || !is_valid_package_name(folder_name) {
            return Err(PackageError::Fatal("Invalid app ID or folder.".to_owned()));
        }

        let Some(origin) = self.repository() else {
            return Err(PackageError::Fatal(
                "The package of the repository cannot be downloaded, because the service of efbX is not configured."
                    .to_owned(),
            ));
        };

        let item_name = folder_name;
        let target = root.join(folder_name);
        let work = match root.parent() {
            Some(parent) => parent.join(format!(".efbx-package-{}", unique_suffix())),
            None => {
                return Err(PackageError::Fatal(
                    "The folder of the applications is invalid.".to_owned(),
                ))
            }
        };
        let backup = work.join("previous");
        if let Err(error) = std::fs::create_dir_all(&work) {
            return Err(PackageError::Retryable(error.to_string()));
        }

        let mut last = PackageError::Retryable("The package was not downloaded.".to_owned());
        for attempt in 1..=ATTEMPTS {
            let stage = work.join(format!("extract-{attempt}"));
            if let Err(error) = std::fs::create_dir_all(&stage) {
                last = PackageError::Retryable(error.to_string());
                continue;
            }

            match self
                .download_once(
                    &origin,
                    repo_id,
                    folder_name,
                    item_name,
                    &stage,
                    &target,
                    &backup,
                    stream,
                    token,
                    progress,
                )
                .await
            {
                Ok(()) => {
                    let _ = std::fs::remove_dir_all(&work);
                    return Ok(());
                }
                Err(error) => {
                    // The original restores the application that it replaced
                    // and gives up when the replacement failed.
                    if backup.exists() {
                        let _ = std::fs::remove_dir_all(&work);
                        return Err(error);
                    }
                    if !error.retryable() {
                        let _ = std::fs::remove_dir_all(&work);
                        return Err(error);
                    }
                    last = error;
                    if attempt < ATTEMPTS {
                        tokio::time::sleep(RETRY_DELAY).await;
                    }
                }
            }
        }

        let _ = std::fs::remove_dir_all(&work);
        Err(PackageError::Retryable(format!(
            "Unable to download {item_name} after {ATTEMPTS} attempts. {}",
            last.message()
        )))
    }

    /// Downloads the package of an application once.
    #[allow(clippy::too_many_arguments)]
    async fn download_once(
        &self,
        origin: &str,
        repo_id: &str,
        folder_name: &str,
        item_name: &str,
        stage: &Path,
        target: &Path,
        backup: &Path,
        stream: &str,
        token: &str,
        progress: &(dyn Fn(i64, &str) + Send + Sync),
    ) -> Result<(), PackageError> {
        progress(5, &format!("Downloading {item_name}"));

        let url = format!(
            "{origin}download.php?file={}&stream={}",
            super::escape_data_string(&format!("{repo_id}.zip")),
            super::escape_data_string(stream)
        );
        let response = self
            .client
            .get(url)
            .header("X-efbX-App", "efbX")
            .bearer_auth(token)
            .send()
            .await
            .map_err(|error| PackageError::Retryable(error.to_string()))?;
        if !response.status().is_success() {
            return Err(PackageError::Retryable(format!(
                "The package server answered with the status {}.",
                response.status().as_u16()
            )));
        }

        // The original refuses the package that the repository does not
        // publish a hash for.
        let expected = response
            .headers()
            .get("X-efbX-App-Hash")
            .and_then(|value| value.to_str().ok())
            .map(|value| value.trim().to_owned());
        let Some(expected) = expected else {
            return Err(PackageError::Fatal(
                "Package server did not return a verification hash.".to_owned(),
            ));
        };
        if !is_sha256(&expected) {
            return Err(PackageError::Fatal(
                "Invalid package verification hash.".to_owned(),
            ));
        }

        let total = response.content_length();
        let mut response = response;
        let mut bytes = Vec::new();
        loop {
            let part = response
                .chunk()
                .await
                .map_err(|error| PackageError::Retryable(error.to_string()))?;
            let Some(part) = part else {
                break;
            };
            if bytes.len() as u64 + part.len() as u64 > PACKAGE_LIMIT {
                return Err(PackageError::Fatal("The package is too large.".to_owned()));
            }
            bytes.extend_from_slice(&part);
            let received = bytes.len() as u64;
            let percent = match total {
                Some(total) if total > 0 => 10 + ((received * 70 / total) as i64).min(70),
                _ => 50,
            };
            progress(percent, &format!("Downloading {item_name}"));
        }

        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .map_err(|error| PackageError::Fatal(error.to_string()))?;

        // The original refuses the package that carries a path outside of the
        // folder of the application.
        for index in 0..archive.len() {
            let entry = archive
                .by_index(index)
                .map_err(|error| PackageError::Fatal(error.to_string()))?;
            let path = entry.name().replace('\\', "/");
            if !path.starts_with(&format!("{folder_name}/"))
                || path.split('/').any(|part| part == ".." || part == ".")
                || path.contains(':')
            {
                return Err(PackageError::Fatal(
                    "Unexpected path inside app package.".to_owned(),
                ));
            }
        }

        progress(85, &format!("Verifying {item_name}"));
        extract(&mut archive, stage).map_err(|error| {
            PackageError::Fatal(format!("The package was not extracted: {error}"))
        })?;

        let staged_app = stage.join(folder_name);
        let digest = folder_hash(&staged_app).map_err(|error| {
            PackageError::Fatal(format!("The package was not verified: {error}"))
        })?;
        if !digest.eq_ignore_ascii_case(&expected) {
            return Err(PackageError::Fatal(
                "Downloaded app does not match its published hash.".to_owned(),
            ));
        }

        progress(95, &format!("Installing {item_name}"));
        if target.exists() {
            std::fs::rename(target, backup)
                .map_err(|error| PackageError::Retryable(error.to_string()))?;
        }
        if let Err(error) = std::fs::rename(&staged_app, target) {
            // The original restores the application that it replaced.
            if backup.exists() {
                let _ = std::fs::remove_dir_all(target);
                let _ = std::fs::rename(backup, target);
            }
            return Err(PackageError::Retryable(error.to_string()));
        }

        // The original keeps the navigation data of the RouteManual of
        // Navigraph, because the account owns that data.
        if folder_name.eq_ignore_ascii_case("routemanual") && backup.exists() {
            restore_route_manual_navigation(backup, target);
        }
        let _ = std::fs::remove_dir_all(backup);

        progress(100, &format!("{item_name} ready"));
        Ok(())
    }

    /// Writes the record of the installation of an application.
    ///
    /// The original asks the backend of efbX to remember the application that
    /// the account installed.
    pub(crate) async fn post_install_record(
        &self,
        repo_id: &str,
        stream: &str,
        token: &str,
    ) -> Result<i64, String> {
        let Some(origin) = self.records() else {
            return Err(
                "The service of efbX for the record of the installation is not configured."
                    .to_owned(),
            );
        };
        let url = format!(
            "{origin}apps/addUserApp.php?stream={}",
            super::escape_data_string(stream)
        );
        let body = form(&[("appID", repo_id.to_owned())]);
        let response = self
            .client
            .post(url)
            .bearer_auth(token)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(body)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let text = response.text().await.map_err(|error| error.to_string())?;
        if !status.is_success() {
            return Err(format!("Cloud user app install failed: {text}"));
        }
        let document = serde_json::from_str::<Value>(&text)
            .map_err(|_| "Cloud user app install returned invalid JSON.".to_owned())?;
        let user_id = user_id_of(&document);
        if user_id <= 0 {
            return Err(
                "Cloud user app install did not return the authenticated user ID.".to_owned(),
            );
        }
        Ok(user_id)
    }

    /// Writes the record of the applications that the onboarding installed.
    ///
    /// The original asks the backend of efbX to remember every application of
    /// the onboarding with one request.
    pub(crate) async fn post_onboarding_apps(
        &self,
        ids: &[String],
        stream: &str,
        token: &str,
    ) -> Result<(), String> {
        let Some(origin) = self.records() else {
            return Err(
                "The service of efbX for the record of the onboarding is not configured."
                    .to_owned(),
            );
        };
        let url = format!(
            "{origin}apps/addUserApp.php?stream={}",
            super::escape_data_string(stream)
        );
        let body = form(&[("appIDs", order_json(ids))]);
        let response = self
            .client
            .post(url)
            .bearer_auth(token)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(body)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let text = response.text().await.map_err(|error| error.to_string())?;
        if !status.is_success() {
            return Err(format!("Cloud user app install failed: {text}"));
        }
        let document = serde_json::from_str::<Value>(&text)
            .map_err(|_| "Cloud user app install returned invalid JSON.".to_owned())?;
        if document.get("success").and_then(Value::as_bool) != Some(true) {
            return Err("Invalid onboarding app save response.".to_owned());
        }
        let saved = document
            .get("appIDs")
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect::<Vec<String>>()
            })
            .unwrap_or_default();
        if saved != ids {
            return Err("Invalid onboarding app save response.".to_owned());
        }
        Ok(())
    }

    /// Writes the record of the removal of an application.
    ///
    /// The original asks the backend of efbX to forget the application that
    /// the account removed.
    pub(crate) async fn post_uninstall_record(
        &self,
        repo_id: &str,
        stream: &str,
        token: &str,
    ) -> Result<i64, String> {
        let Some(origin) = self.records() else {
            return Err(
                "The service of efbX for the record of the uninstall is not configured.".to_owned(),
            );
        };
        let url = format!(
            "{origin}apps/removeUserApp.php?stream={}",
            super::escape_data_string(stream)
        );
        let body = form(&[("appID", repo_id.to_owned())]);
        let response = self
            .client
            .post(url)
            .bearer_auth(token)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(body)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let text = response.text().await.map_err(|error| error.to_string())?;
        if !status.is_success() {
            return Err(format!("Cloud user app removal failed: {text}"));
        }
        let document = serde_json::from_str::<Value>(&text)
            .map_err(|_| "Cloud user app removal returned invalid JSON.".to_owned())?;
        let user_id = user_id_of(&document);
        if user_id <= 0 {
            return Err(
                "Cloud user app removal did not return the authenticated user ID.".to_owned(),
            );
        }
        Ok(user_id)
    }

    /// Reads the stream of the installation of the account.
    ///
    /// The original asks the backend of efbX for the stream of the installation
    /// and forwards the answer.
    pub(crate) async fn get_install_stream(
        &self,
        user_id: i64,
        machine: &str,
    ) -> Result<(reqwest::StatusCode, Vec<u8>), String> {
        let Some(origin) = self.records() else {
            return Err(
                "The service of efbX for the stream of the installation is not configured."
                    .to_owned(),
            );
        };
        let url = format!(
            "{origin}stream/update.php?userID={}&macEnt={}",
            super::escape_data_string(&user_id.to_string()),
            super::escape_data_string(machine)
        );
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let bytes = response.bytes().await.map_err(|error| error.to_string())?;
        Ok((status, bytes.to_vec()))
    }

    /// Writes the stream of the installation of the account.
    ///
    /// The original asks the backend of efbX to remember the stream of the
    /// installation.
    pub(crate) async fn post_install_stream(
        &self,
        user_id: i64,
        stream: &str,
        machine: &str,
    ) -> Result<(), String> {
        let Some(origin) = self.records() else {
            return Err(
                "The service of efbX for the stream of the installation is not configured."
                    .to_owned(),
            );
        };
        let url = format!("{origin}stream/update.php");
        let body = form(&[
            ("userID", user_id.to_string()),
            ("stream", stream.to_owned()),
            ("macEnt", machine.to_owned()),
        ]);
        let response = self
            .client
            .post(url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(body)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let text = response.text().await.map_err(|error| error.to_string())?;
        if !status.is_success() {
            return Err(format!("Cloud install stream update failed: {text}"));
        }
        Ok(())
    }

    /// Writes the order of the applications of the account.
    ///
    /// The original asks the backend of efbX to remember the order that the
    /// pilot chose.
    pub(crate) async fn post_app_order(
        &self,
        order: &[String],
        revision: Option<&str>,
        stream: &str,
        token: &str,
    ) -> Result<Value, String> {
        let Some(origin) = self.order() else {
            return Err(
                "The service of efbX for the order of the applications is not configured."
                    .to_owned(),
            );
        };
        let url = format!(
            "{origin}updateUserApp.php?stream={}",
            super::escape_data_string(stream)
        );
        let mut fields = vec![("appOrder".to_owned(), order_json(order))];
        if let Some(revision) = revision {
            fields.push(("appOrderRevision".to_owned(), revision.to_owned()));
        }
        let response = self
            .client
            .post(url)
            .bearer_auth(token)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(form(&fields))
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let text = response.text().await.map_err(|error| error.to_string())?;
        if !status.is_success() {
            return Err(format!("Cloud app order update failed: {text}"));
        }
        serde_json::from_str::<Value>(&text).map_err(|_| "Invalid app order response.".to_owned())
    }
}

/// The identifier of the account in the answer of the backend.
///
/// The original reads the identifier as a text and parses it, so the answer
/// may carry the identifier as a text or as a number.
fn user_id_of(document: &Value) -> i64 {
    document
        .get("userID")
        .or_else(|| document.get("userId"))
        .and_then(|value| {
            value
                .as_str()
                .and_then(|text| text.trim().parse::<i64>().ok())
                .or_else(|| value.as_i64())
        })
        .unwrap_or_default()
}

/// The address of the repository with a slash at its end.
fn with_trailing_slash(origin: String) -> String {
    if origin.ends_with('/') {
        origin
    } else {
        format!("{origin}/")
    }
}

/// The body of a form of the original.
fn form<N: AsRef<str>>(fields: &[(N, String)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in fields {
        serializer.append_pair(name.as_ref(), value);
    }
    serializer.finish()
}

/// The order of the applications as the original sends it.
fn order_json(order: &[String]) -> String {
    serde_json::to_string(&order).unwrap_or_else(|_| "[]".to_owned())
}

/// Whether the name of a package is the name that the original accepts.
///
/// The original accepts the letters, the digits, the underline and the dash.
fn is_valid_package_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// Whether the text is the digest of SHA-256 that the original accepts.
fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The suffix of the temporary folder of an installation.
fn unique_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos())
        .unwrap_or_default();
    format!("{:x}{:x}{:x}", std::process::id(), nanos, counter)
}

/// Extracts the archive of a package in the folder.
///
/// The original extracts the archive with the library of the runtime, after it
/// has refused every path outside of the folder of the application.
fn extract<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    destination: &Path,
) -> std::io::Result<()> {
    std::fs::create_dir_all(destination)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name().replace('\\', "/");
        if name.is_empty() {
            continue;
        }
        // The paths of the archive were checked before the extraction, so the
        // name cannot leave the folder of the application.
        let path = destination.join(name.replace('/', std::path::MAIN_SEPARATOR_STR));
        if entry.is_dir() {
            std::fs::create_dir_all(&path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::File::create(&path)?;
        let mut buffer = [0_u8; 81920];
        loop {
            let read = entry.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            std::io::Write::write_all(&mut file, &buffer[..read])?;
        }
    }
    Ok(())
}

/// The hash of the files of a folder, the way the original computes it.
///
/// The original hashes every file of the folder in the order of their paths,
/// feeds the digest of every file into the digest of the folder and leaves out
/// the navigation data of the RouteManual of Navigraph, which the account
/// owns.
pub(crate) fn folder_hash(folder: &Path) -> std::io::Result<String> {
    let mut files = Vec::new();
    collect_files(folder, &mut files)?;
    // The original sorts the full paths of the files with the ordinal
    // comparison of the runtime. The separator of Windows takes part in that
    // comparison, so the sort uses the same separator as the original.
    files.sort_by_key(|relative| relative.replace('/', "\\"));

    let mut hasher = Sha256::new();
    for relative in files {
        if is_external_route_manual_asset(folder, &relative) {
            continue;
        }
        let bytes = std::fs::read(folder.join(&relative))?;
        hasher.update(Sha256::digest(&bytes));
    }
    Ok(hex(&hasher.finalize()))
}

/// Collects the files of a folder, relative to the folder.
fn collect_files(folder: &Path, files: &mut Vec<String>) -> std::io::Result<()> {
    let mut stack = vec![folder.to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(&directory)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let relative = path
                .strip_prefix(folder)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            files.push(relative);
        }
    }
    Ok(())
}

/// Whether the file is the navigation data of the RouteManual of Navigraph.
///
/// The original leaves the navigation data of the RouteManual out of the hash
/// of the folder, because the account owns that data.
fn is_external_route_manual_asset(folder: &Path, relative: &str) -> bool {
    let folder_name = folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !folder_name.eq_ignore_ascii_case("routemanual") {
        return false;
    }
    let relative = relative.replace('\\', "/");
    // The original leaves out only the files that lie directly in the folder
    // of the RouteManual.
    if relative.contains('/') {
        return false;
    }
    is_managed_route_manual_navigation(&relative)
}

/// Whether the name of a file is the navigation data of the RouteManual.
///
/// The original accepts the file `navigation.dat` and the files whose name
/// is `nav` followed by four digits and the extension `.dat`.
fn is_managed_route_manual_navigation(name: &str) -> bool {
    if name.eq_ignore_ascii_case("navigation.dat") {
        return true;
    }
    let Some(stem) = name.strip_suffix(".dat") else {
        return false;
    };
    let Some(digits) = stem.strip_prefix("nav") else {
        return false;
    };
    digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_digit())
}

/// Moves the navigation data of the RouteManual into the new installation.
///
/// The original keeps the navigation data of the RouteManual of Navigraph,
/// because the account owns that data.
fn restore_route_manual_navigation(backup: &Path, target: &Path) {
    let Ok(entries) = std::fs::read_dir(backup) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        if !is_managed_route_manual_navigation(&name) {
            continue;
        }
        let destination = target.join(&name);
        if destination.exists() {
            continue;
        }
        let _ = std::fs::rename(&path, &destination);
    }
}

/// The hexadecimal text of a digest.
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::{
        collect_files, folder_hash, is_external_route_manual_asset, is_sha256,
        is_valid_package_name, with_trailing_slash, PackageError,
    };
    use std::path::{Path, PathBuf};

    #[test]
    fn accepts_the_names_that_the_original_accepts() {
        assert!(is_valid_package_name("EBRIEF"));
        assert!(is_valid_package_name("WGE2Y4D"));
        assert!(is_valid_package_name("a-b_c9"));
        assert!(!is_valid_package_name(""));
        assert!(!is_valid_package_name("a b"));
        assert!(!is_valid_package_name("a/b"));
        assert!(!is_valid_package_name("a.b"));
    }

    #[test]
    fn accepts_the_digests_that_the_original_accepts() {
        assert!(is_sha256(&"a".repeat(64)));
        assert!(is_sha256(&"A".repeat(64)));
        assert!(!is_sha256(&"a".repeat(63)));
        assert!(!is_sha256(&"g".repeat(64)));
        assert!(!is_sha256(""));
    }

    #[test]
    fn names_the_address_of_the_repository() {
        assert_eq!(
            with_trailing_slash("https://example.test/repo".to_owned()),
            "https://example.test/repo/"
        );
        assert_eq!(
            with_trailing_slash("https://example.test/repo/".to_owned()),
            "https://example.test/repo/"
        );
    }

    #[test]
    fn knows_the_failures_that_may_be_retried() {
        assert!(PackageError::Retryable("network".to_owned()).retryable());
        assert!(!PackageError::Fatal("package".to_owned()).retryable());
    }

    #[test]
    fn hashes_the_files_of_a_folder_in_the_order_of_their_paths() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-app-repository-{}-{}",
            std::process::id(),
            "hash"
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(directory.join("nested")).expect("the folder");
        std::fs::write(directory.join("b.txt"), b"second").expect("the file");
        std::fs::write(directory.join("a.txt"), b"first").expect("the file");
        std::fs::write(directory.join("nested").join("c.txt"), b"third").expect("the file");

        let digest = folder_hash(&directory).expect("the digest of the folder");
        // The digest of the folder is the digest of the digests of its files
        // in the order of their paths.
        let expected = {
            use sha2::{Digest, Sha256};
            let mut hasher = Sha256::new();
            for bytes in [&b"first"[..], &b"second"[..], &b"third"[..]] {
                hasher.update(Sha256::digest(bytes));
            }
            let mut text = String::new();
            for byte in hasher.finalize() {
                text.push_str(&format!("{byte:02x}"));
            }
            text
        };
        assert_eq!(digest, expected);

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn leaves_the_navigation_data_of_the_route_manual_out_of_the_hash() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-app-repository-{}-{}",
            std::process::id(),
            "route-manual"
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(directory.join("routemanual")).expect("the folder");
        std::fs::write(directory.join("routemanual").join("app.bin"), b"app").expect("the file");
        std::fs::write(
            directory.join("routemanual").join("navigation.dat"),
            b"navigation",
        )
        .expect("the file");
        std::fs::write(directory.join("routemanual").join("nav1234.dat"), b"nav")
            .expect("the file");
        std::fs::write(directory.join("routemanual").join("nav12.dat"), b"nav").expect("the file");

        assert!(is_external_route_manual_asset(
            &directory.join("routemanual"),
            "navigation.dat"
        ));
        assert!(is_external_route_manual_asset(
            &directory.join("routemanual"),
            "nav1234.dat"
        ));
        assert!(!is_external_route_manual_asset(
            &directory.join("routemanual"),
            "nav12.dat"
        ));
        assert!(!is_external_route_manual_asset(
            &directory.join("routemanual"),
            "nested/navigation.dat"
        ));
        assert!(!is_external_route_manual_asset(
            &directory,
            "navigation.dat"
        ));

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn collects_the_files_of_a_folder() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-app-repository-{}-{}",
            std::process::id(),
            "collect"
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(directory.join("nested")).expect("the folder");
        std::fs::write(directory.join("a.txt"), b"a").expect("the file");
        std::fs::write(directory.join("nested").join("b.txt"), b"b").expect("the file");

        let mut files = Vec::new();
        collect_files(&directory, &mut files).expect("the files of the folder");
        files.sort();
        assert_eq!(files.len(), 2);
        assert!(files.iter().any(|file| file.ends_with("a.txt")));
        assert!(files.iter().any(|file| file.ends_with("b.txt")));

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn names_the_folder_of_the_temporary_installation() {
        let path = PathBuf::from("C:\\apps").join("efbFiles");
        assert_eq!(path.file_name(), Some(Path::new("efbFiles").as_os_str()));
    }
}
