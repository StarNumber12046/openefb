const REGISTERED_ROUTES: &str = include_str!("endpoint_routes.txt");

/// OpenEFB-specific routes layered on top of the original 251-route inventory
/// (e.g. same-origin proxies to the self-hosted `openefb-backend`).
const OPENEFB_ROUTES: &[&str] = &[
    "GET /oauth/discord/login",
    "GET /oauth/discord/callback",
    "POST /efbx/cloud/signin",
    "POST /efbx/cloud/signup",
];

const SHARED_ROUTES: &[&str] = &[
    "GET /efbx/simdata",
    "GET /simdata/status",
    "GET /efbx/settings/get",
    "GET /efbx/simdata/getdata",
    "POST /efbx/simdata/storedata",
    "POST /efbx/settings/store",
    "POST /efbx/private-store",
];

pub(crate) fn canonical_route(path: &str) -> Option<&'static str> {
    registered_routes()
        .filter_map(|route| route.split_once(' '))
        .find_map(|(_, route_path)| match_pattern(path, route_path).then_some(route_path))
}

pub(crate) fn is_api_path(path: &str) -> bool {
    if path.eq_ignore_ascii_case("/auth") || canonical_route(path).is_some() {
        return true;
    }

    [
        "/efbx/",
        "/oauth/",
        "/aircraft/",
        "/scenery/",
        "/simdata/",
        "/gsx/",
        "/ini/",
        "/tfdi/",
    ]
    .iter()
    .any(|prefix| {
        path.get(..prefix.len())
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(prefix))
    })
}

pub(crate) fn allows(caller: &str, method: &str, path: &str) -> bool {
    let method = if method == "HEAD" { "GET" } else { method };
    let request = format!("{method} {path}");
    if !registered_routes()
        .chain(OPENEFB_ROUTES.iter().copied())
        .any(|route| match_pattern(&request, route))
    {
        return false;
    }

    if caller.eq_ignore_ascii_case("shell") || caller.eq_ignore_ascii_case("connector") {
        return true;
    }
    if caller != "unknown"
        && SHARED_ROUTES
            .iter()
            .any(|route| match_pattern(&request, route))
    {
        return true;
    }
    app_routes(caller)
        .is_some_and(|routes| routes.iter().any(|route| match_pattern(&request, route)))
}

/// Whether the original connector registers a route for the method.
///
/// The original dispatches `POST` requests through its own switch and
/// answers every other path in the shared switch. A `POST` request to a
/// path that the original does not know is reported as an unknown endpoint.
pub(crate) fn is_registered(method: &str, path: &str) -> bool {
    let method = if method == "HEAD" { "GET" } else { method };
    let request = format!("{method} {path}");
    registered_routes()
        .chain(OPENEFB_ROUTES.iter().copied())
        .any(|route| match_pattern(&request, route))
}

fn registered_routes() -> impl Iterator<Item = &'static str> {
    REGISTERED_ROUTES
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

fn app_routes(caller: &str) -> Option<&'static [&'static str]> {
    if caller.eq_ignore_ascii_case("ebrief") {
        Some(&[
            "GET /efbx/gsx/*",
            "POST /efbx/gsx/*",
            "GET /efbx/fenix/*",
            "POST /efbx/fenix/*",
            "GET /efbx/turnaround/status",
            "POST /efbx/turnaround/action",
            "GET /efbx/disembarkation/status",
            "POST /efbx/disembarkation/*",
            "POST /efbx/doors/*",
            "POST /efbx/fuel/*",
            "POST /efbx/setpayload",
            "GET /efbx/simdata/*",
            "POST /efbx/simdata/*",
            "GET /efbx/flight/connections",
            "GET /efbx/wf2024/aircraft",
            "GET /efbx/weather/precipitation/*",
            "GET /efbx/msfs/jetway",
            "POST /efbx/msfs/jetway",
            "POST /efbx/ground-equipment/gpu",
            "POST /efbx/weather/metar",
            "POST /gsx/setpax",
            "POST /ini/setfuel",
            "POST /tfdi/md11/setfuel",
        ])
    } else if caller.eq_ignore_ascii_case("settingsapp") {
        Some(&[
            "GET /efbx/settings/*",
            "POST /efbx/settings/*",
            "GET /efbx/billing/*",
            "POST /efbx/billing/*",
            "GET /efbx/developer/key",
            "POST /efbx/developer/key",
            "DELETE /efbx/developer/key",
            "GET /efbx/privacy",
            "POST /efbx/privacy",
            "GET /efbx/social/blocked",
            "GET /efbx/social/privacy",
            "POST /efbx/social/privacy",
            "POST /efbx/social/unblock",
            "POST /efbx/navigraph/*",
            "POST /efbx/vatsim/disconnect",
            "GET /efbx/launchpad/*",
            "POST /efbx/launchpad/config",
            "GET /aircraft/installed",
            "GET /scenery/installed",
            "GET /scenery/installed/rescan",
            "GET /efbx/admin/installstream",
            "POST /efbx/admin/installstream",
            "POST /efbx/admin/path/exists",
            "POST /efbx/admin/folderpicker",
            "POST /efbx/desktop/upload-picker",
            "POST /efbx/image/upload",
            "GET /efbx/apps/catalogue",
            "GET /efbx/discord/status",
            "POST /efbx/discord/connect",
            "POST /efbx/discord/disconnect",
            "POST /efbx/raven/settings",
        ])
    } else if caller.eq_ignore_ascii_case("si_") {
        Some(&["POST /efbx/raven/embed"])
    } else if caller.eq_ignore_ascii_case("appstore") {
        Some(&[
            "GET /efbx/apps/*",
            "POST /efbx/apps/install",
            "POST /efbx/apps/uninstall",
        ])
    } else if caller.eq_ignore_ascii_case("logbook") {
        Some(&[
            "GET /efbx/aircraft/image",
            "GET /efbx/flights/*",
            "POST /efbx/flights/logbook/*",
            "POST /efbx/flights/updatelogbook",
            "POST /efbx/desktop/upload-picker",
        ])
    } else if caller.eq_ignore_ascii_case("routemanual") {
        Some(&[
            "GET /efbx/airports",
            "GET /efbx/airports/",
            "GET /efbx/airports/*",
            "GET /efbx/runways",
            "GET /efbx/runways/*",
            "GET /efbx/airspaces",
            "GET /efbx/airspaces/*",
            "POST /efbx/airspaces/query",
            "GET /efbx/tiles/*",
            "GET /efbx/sigwx/*",
            "GET /efbx/charts",
            "POST /efbx/charts/*",
            "GET /efbx/flights/current",
            "GET /efbx/flights/current/track",
            "GET /efbx/routemanual/grid-mora",
            "GET /efbx/gsx/stands",
            "POST /efbx/gsx/v2/command",
            "POST /efbx/navigation/*",
            "POST /efbx/manuals/upload",
            "GET /efbx/manuals/render",
            "GET /efbx/billing/summary",
            "GET /efbx/navdata/*",
        ])
    } else if caller.eq_ignore_ascii_case("pdfviewer") {
        Some(&[
            "GET /efbx/charts",
            "POST /efbx/charts/*",
            "GET /efbx/sigwx/*",
            "GET /efbx/flights/current",
            "GET /efbx/flights/current/track",
            "GET /efbx/lido/waypoints",
            "POST /efbx/navigation/*",
            "POST /efbx/manuals/upload",
            "GET /efbx/manuals/render",
            "GET /efbx/screenshots/render",
        ])
    } else if caller.eq_ignore_ascii_case("screenshots") {
        Some(&[
            "GET /efbx/screenshots/*",
            "POST /efbx/screenshots/*",
            "GET /efbx/social/shared-screenshots",
            "GET /efbx/social/own-screenshot-shares",
            "GET /efbx/social/shared-screenshot-url",
            "POST /efbx/social/revoke-screenshot",
            "GET /efbx/discord/status",
            "POST /efbx/discord/connect",
            "POST /efbx/discord/post-screenshot",
            "GET /efbx/discord/screenshot-destinations",
            "POST /efbx/discord/post-to-server",
            "POST /efbx/discord/post-to-destinations",
        ])
    } else if caller.eq_ignore_ascii_case("manuals") {
        Some(&["GET /efbx/manuals/*", "POST /efbx/manuals/*"])
    } else if caller.eq_ignore_ascii_case("performance") {
        Some(&[
            "GET /efbx/runways",
            "GET /efbx/runways/*",
            "GET /efbx/navigraph/session",
            "POST /efbx/navigraph/*",
            "POST /efbx/weather/metar",
        ])
    } else if caller.eq_ignore_ascii_case("simbrief") {
        Some(&[
            "GET /efbx/navigraph/session",
            "POST /efbx/navigraph/*",
            "GET /scenery/installed",
            "GET /efbx/simbrief",
            "GET /efbx/simbrief/*",
            "POST /efbx/simbrief/refresh",
            "GET /efbx/runways",
            "GET /efbx/runways/",
        ])
    } else if caller.eq_ignore_ascii_case("where2fly")
        || caller.eq_ignore_ascii_case("55bh1vuf-rwp")
    {
        Some(&["GET /scenery/installed"])
    } else if caller.eq_ignore_ascii_case("wf2024") {
        Some(&[
            "GET /efbx/wf2024/*",
            "GET /efbx/aircraft/image",
            "GET /efbx/airports",
            "GET /efbx/social/friends",
            "GET /efbx/social/presence",
            "GET /efbx/social/presence-track",
            "GET /efbx/social/shared-screenshots",
            "GET /efbx/social/shared-screenshot-url",
            "GET /efbx/flights/current",
            "GET /efbx/flights/current/track",
            "GET /efbx/airlines/logo",
            "GET /efbx/sigwx/*",
        ])
    } else if caller.eq_ignore_ascii_case("windypro") {
        Some(&[
            "GET /efbx/windy/embed",
            "GET /efbx/airports",
            "GET /scenery/installed",
            "POST /efbx/weather/metar",
        ])
    } else if caller.eq_ignore_ascii_case("avwx") {
        Some(&[
            "GET /efbx/runways",
            "GET /efbx/runways/*",
            "POST /efbx/weather/metar",
            "GET /efbx/weather/vatsim-atis",
            "GET /efbx/weather/daylight",
            "GET /efbx/weather/faa-atis",
        ])
    } else if caller.eq_ignore_ascii_case("aeroguessr") {
        Some(&["GET /efbx/runways", "GET /efbx/runways/*"])
    } else if caller.eq_ignore_ascii_case("batc") {
        Some(&[
            "GET /efbx/simbrief",
            "GET /efbx/simbrief/json",
            "GET /efbx/simbrief/xml",
            "GET /efbx/admin/ipv4",
        ])
    } else if caller.eq_ignore_ascii_case("fenix_") || caller.eq_ignore_ascii_case("fslabs_") {
        Some(&["GET /efbx/admin/ipv4"])
    } else if caller.eq_ignore_ascii_case("flappybird") {
        Some(&[
            "GET /efbx/flappybird/leaderboard",
            "POST /efbx/flappybird/storescore",
        ])
    } else if caller.eq_ignore_ascii_case("discord") {
        Some(&["POST /efbx/discord/open"])
    } else if caller.eq_ignore_ascii_case("gsxremote") {
        Some(&[
            "GET /efbx/gsx/*",
            "POST /efbx/gsx/*",
            "GET /efbx/simdata/*",
            "POST /efbx/simdata/*",
            "POST /efbx/fuel/set",
            "POST /efbx/disembarkation/start",
            "GET /efbx/disembarkation/status",
            "POST /gsx/setpax",
        ])
    } else if caller.eq_ignore_ascii_case("monitor") {
        Some(&[
            "GET /efbx/admin/data",
            "POST /efbx/admin/developer-action",
            "POST /efbx/admin/billing-action",
        ])
    } else if caller.eq_ignore_ascii_case("map-worker") {
        Some(&[
            "GET /efbx/navdata/*",
            "GET /efbx/tiles/*",
            "GET /efbx/sigwx/*",
            "GET /efbx/weather/precipitation/*",
        ])
    } else {
        None
    }
}

fn match_pattern(value: &str, pattern: &str) -> bool {
    if let Some(prefix) = pattern.strip_suffix('*') {
        value
            .get(..prefix.len())
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(prefix))
    } else {
        value.eq_ignore_ascii_case(pattern)
    }
}

#[cfg(test)]
mod tests {
    use super::{allows, canonical_route, is_api_path, registered_routes};

    #[test]
    fn retains_the_original_registered_route_inventory() {
        let routes = registered_routes().collect::<Vec<_>>();
        assert_eq!(routes.len(), 251);
        assert_eq!(
            routes
                .iter()
                .filter(|route| route.starts_with("GET "))
                .count(),
            135
        );
        assert_eq!(
            routes
                .iter()
                .filter(|route| route.starts_with("POST "))
                .count(),
            115
        );
        assert_eq!(
            routes
                .iter()
                .filter(|route| route.starts_with("DELETE "))
                .count(),
            1
        );
    }

    #[test]
    fn matches_wildcards_and_applies_caller_rules() {
        assert_eq!(
            canonical_route("/efbx/weather/precipitation/example.png"),
            Some("/efbx/weather/precipitation/*")
        );
        assert!(is_api_path("/efbx/not-registered"));
        assert!(is_api_path("/oauth/not-registered"));
        assert!(!is_api_path("/site.css"));
        assert!(allows("shell", "GET", "/efbx/charts"));
        assert!(allows("routemanual", "GET", "/efbx/tiles/example.png"));
        assert!(allows("routemanual", "GET", "/efbx/settings/get"));
        assert!(!allows("unknown", "GET", "/efbx/settings/get"));
    }
}
