//! Static guarantees for the origin-replacement boundary.
//!
//! The migration policy is the only executable file that may name a legacy
//! host. Every other source file must remain independent of that namespace.

use std::path::{Path, PathBuf};

use openefb_server::{
    validate_returned_url, OriginConfig, OriginError, OriginGroup, OriginProfile,
};

#[test]
fn public_origin_configuration_has_no_defaults_and_rejects_legacy_hosts() {
    let mut standard = OriginConfig::default();
    assert!(standard.configured_origins().is_empty());
    assert_eq!(
        standard.endpoint(OriginGroup::AccountApi, "/auth/validate.php"),
        Err(OriginError::Missing(OriginGroup::AccountApi))
    );

    let legacy_host = format!("https://{}/", legacy_suffix());
    assert_eq!(
        standard.set(OriginGroup::AccountApi, Some(&legacy_host)),
        Err(OriginError::LegacyOrigin(OriginGroup::AccountApi))
    );

    let mut migration = OriginConfig::with_profile(OriginProfile::MigrationTest);
    migration
        .set(OriginGroup::AccountApi, Some(&legacy_host))
        .expect("the explicit migration profile accepts the compatibility host");
}

#[test]
fn public_returned_url_policy_requires_https_and_an_explicit_host() {
    assert_eq!(
        validate_returned_url(
            "http://bucket.r2.cloudflarestorage.com/image.png",
            &["r2.cloudflarestorage.com"],
            OriginProfile::Standard,
        ),
        Err(OriginError::InsecureReturnedUrl)
    );
    assert_eq!(
        validate_returned_url(
            "https://attacker.invalid/image.png",
            &["r2.cloudflarestorage.com"],
            OriginProfile::Standard,
        ),
        Err(OriginError::DisallowedReturnedHost(
            "attacker.invalid".to_owned()
        ))
    );

    let url = validate_returned_url(
        "https://bucket.r2.cloudflarestorage.com/image.png",
        &["r2.cloudflarestorage.com"],
        OriginProfile::Standard,
    )
    .expect("an explicitly allowed HTTPS URL");
    assert_eq!(url.host_str(), Some("bucket.r2.cloudflarestorage.com"));
}

#[test]
fn executable_sources_do_not_hard_code_legacy_service_origins() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("canonicalize the workspace root");
    let legacy_suffix = ["efb", "x.io"].concat();
    let legacy_presence = ["efb", "x-presence.katiepilot.workers.dev"].concat();
    let forbidden = [legacy_suffix, legacy_presence];

    let mut checked = 0_usize;
    for path in source_files(&workspace) {
        if path.file_name().and_then(|name| name.to_str()) == Some("legacy_migration.rs") {
            continue;
        }
        if !matches!(
            path.extension().and_then(|extension| extension.to_str()),
            Some(
                "rs" | "toml"
                    | "json"
                    | "yml"
                    | "yaml"
                    | "html"
                    | "css"
                    | "js"
                    | "ts"
                    | "tsx"
                    | "ini"
                    | "conf"
                    | "env"
                    | "sh"
                    | "bash"
                    | "zsh"
                    | "fish"
                    | "ps1"
                    | "psm1"
                    | "bat"
                    | "cmd"
                    | "py"
                    | "rb"
                    | "php"
                    | "java"
                    | "kt"
                    | "kts"
                    | "go"
                    | "c"
                    | "cc"
                    | "cpp"
                    | "h"
                    | "hpp"
                    | "cs"
                    | "swift"
                    | "lua"
                    | "sql"
                    | "xml"
            )
        ) {
            continue;
        }

        let contents = std::fs::read_to_string(&path).expect("read an executable source file");
        let contents = contents.to_ascii_lowercase();
        for origin in &forbidden {
            assert!(
                !contents.contains(origin),
                "{} contains the forbidden service origin {origin}",
                path.display()
            );
        }
        checked += 1;
    }

    assert!(checked > 0, "the source scan did not inspect any files");
}

fn legacy_suffix() -> String {
    ["efb", "x.io"].concat()
}

fn source_files(workspace: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut directories = vec![workspace.to_path_buf()];

    while let Some(directory) = directories.pop() {
        let entries = std::fs::read_dir(&directory)
            .unwrap_or_else(|error| panic!("read {}: {error}", directory.display()));
        for entry in entries {
            let path = entry.expect("read a source directory entry").path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if path.is_dir() {
                // Documentation intentionally records the historical origins.
                // Build output and Git metadata are not executable sources.
                if matches!(name, "docs" | "target" | ".git") {
                    continue;
                }
                directories.push(path);
            } else {
                files.push(path);
            }
        }
    }

    files
}
