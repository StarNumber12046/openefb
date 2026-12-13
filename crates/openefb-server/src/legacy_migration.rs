//! The explicit migration allowlist for legacy cloud origins.
//!
//! This module is the only executable source that may name an efbX-controlled
//! host. The values are policy, not runtime defaults: normal profiles reject
//! them, while the explicit `migration-test` profile may use them for a
//! controlled compatibility test.

/// Legacy suffixes controlled by efbX.
pub(crate) const LEGACY_CONTROLLED_SUFFIXES: &[&str] = &["efbx.io"];

/// Legacy hosts that do not use one of the controlled suffixes.
pub(crate) const LEGACY_CONTROLLED_HOSTS: &[&str] = &["efbx-presence.katiepilot.workers.dev"];

/// Legacy prefixes of manually selected background images.
///
/// These values only normalize historical settings to the local frontend
/// path. They are never contacted.
pub(crate) const LEGACY_BACKGROUND_LOCATIONS: &[&str] =
    &["https://repo.efbx.io/bgs/", "https://tiles.efbx.io/bgs/"];

/// Whether a host belongs to the legacy cloud migration boundary.
pub(crate) fn is_legacy_controlled_host(host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    LEGACY_CONTROLLED_HOSTS
        .iter()
        .any(|candidate| host == *candidate)
        || LEGACY_CONTROLLED_SUFFIXES
            .iter()
            .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
}
