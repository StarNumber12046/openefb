//! Startup bootstrap of the installed frontend tree.
//!
//! The original connector refetches the base application folders of the
//! installed `efbFiles` tree when they are missing and downloads the startup
//! page (`index.html`) before it starts serving. The port reproduces these
//! checks so the WebView never opens a tree that is missing its shared modules
//! or its shell page. While signed out, the port writes its own Discord
//! sign-in page to `index_login.html` instead of the efbX login forms.
//!
//! Every network step is best effort: when the services of efbX cannot be
//! reached, the connector keeps serving whatever is installed and logs the
//! failure instead of aborting the startup.

use std::path::Path;

/// The base application folders that the installed frontend tree always
/// needs.
pub(crate) const REQUIRED_FOLDERS: &[&str] = &[
    "css",
    "js",
    "json",
    "audio",
    "img",
    "pdfviewer",
    "fonts",
    "notPrem",
];

/// The address of the service that publishes the initial files of the shell.
const INIT_FILES: &str = "https://init.efbx.io/initFiles/";

/// The address of the repository that publishes the initial files of a stream.
const REPO_INIT_FILES: &str = "https://repo.efbx.io/initFiles/";

/// Ensures that the local login page presents Discord sign-in.
///
/// The page is rewritten on every startup so that a leftover efbX
/// `index_login.html` with password sign-in/sign-up forms is never served.
pub(crate) async fn ensure_login_page(root: &Path) -> std::io::Result<()> {
    tokio::fs::create_dir_all(root).await?;
    let path = root.join("index_login.html");
    let page = super::discord_login::LOGIN_PAGE;
    if std::fs::read_to_string(&path).ok().as_deref() == Some(page) {
        return Ok(());
    }
    tokio::fs::write(&path, page).await?;
    Ok(())
}

/// Downloads and saves the startup page of the account.
///
/// When the account is signed in, the page of the stream of the account is
/// saved to `index.html`. Otherwise the Discord sign-in page is written to
/// `index_login.html`, replacing the efbX sign-in/sign-up page.
pub(crate) async fn download_index_page(
    root: &Path,
    stream: Option<&str>,
    is_valid: bool,
) -> std::io::Result<()> {
    tokio::fs::create_dir_all(root).await?;
    if !is_valid {
        return ensure_login_page(root).await;
    }
    let stream = stream.unwrap_or("public");
    let base = if stream == "public" {
        INIT_FILES
    } else {
        REPO_INIT_FILES
    };
    let url = format!("{base}index.html");
    let client = reqwest::Client::new();
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let status = response.status();
    if !status.is_success() {
        return Err(std::io::Error::other(format!(
            "The startup page service answered with the status {status}."
        )));
    }
    let html = response
        .text()
        .await
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    if html.trim().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "The downloaded startup page was empty.",
        ));
    }
    let output = root.join("index.html");
    let file_name = output
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let temp = root.join(format!("{file_name}.download"));
    tokio::fs::write(&temp, &html).await?;
    tokio::fs::rename(&temp, &output).await?;
    Ok(())
}

/// The names of the base application folders that are missing from the tree.
pub(crate) fn missing_required_folders(root: &Path) -> Vec<String> {
    let mut missing = Vec::new();
    for folder in REQUIRED_FOLDERS {
        if !root.join(folder).is_dir() {
            missing.push(folder.to_string());
        }
    }
    missing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_all_required_folders_when_the_tree_is_empty() {
        let root =
            std::env::temp_dir().join(format!("openefb-bootstrap-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create the empty root");

        let missing = missing_required_folders(&root);
        assert_eq!(
            missing,
            REQUIRED_FOLDERS
                .iter()
                .map(|folder| folder.to_string())
                .collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reports_only_the_folders_that_are_missing() {
        let root =
            std::env::temp_dir().join(format!("openefb-bootstrap-partial-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create the empty root");
        std::fs::create_dir_all(root.join("js")).expect("create the js folder");
        std::fs::create_dir_all(root.join("css")).expect("create the css folder");

        let missing = missing_required_folders(&root);
        assert!(!missing.iter().any(|folder| folder == "js"));
        assert!(!missing.iter().any(|folder| folder == "css"));
        assert!(missing.iter().any(|folder| folder == "json"));
        assert!(missing.iter().any(|folder| folder == "audio"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn writes_the_login_page_when_it_is_missing() {
        let root =
            std::env::temp_dir().join(format!("openefb-bootstrap-login-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create the empty root");

        assert!(!root.join("index_login.html").is_file());
        ensure_login_page(&root)
            .await
            .expect("write the login page");
        assert!(root.join("index_login.html").is_file());

        // The page is already present, so a second call is a no-op.
        ensure_login_page(&root)
            .await
            .expect("repeat the login page write");
        assert!(root.join("index_login.html").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }
}
