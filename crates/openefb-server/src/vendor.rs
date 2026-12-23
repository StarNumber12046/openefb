//! The addresses of the services of efbX.
//!
//! The original connector names the addresses of the services of efbX in its
//! own code. The port keeps the same addresses, so that the port works
//! against the services of efbX, and it lets the environment replace every
//! address, so that the port may work against another backend later.
//!
//! Every address has the name of an environment variable. An empty value in
//! the environment disables the service that the address serves, as if the
//! service could not be reached, and the routes that need it answer the
//! failure of the original.

/// The address of the repository of the packages of the applications.
pub(crate) const REPOSITORY: &str = "https://repo.efbx.io/";

/// The address of the backend of efbX that keeps the records of the
/// installations.
pub(crate) const RECORDS: &str = "https://api2.efbx.io/";

/// The address of the web service of efbX that keeps the order of the
/// applications.
pub(crate) const ORDER: &str = "https://efbx.io/php/";

/// The address of the service of the charts of the account.
pub(crate) const CHARTS: &str = "https://api2.efbx.io/charts/";

/// The address of the service of the archives of the tiles of the map.
pub(crate) const TILES: &str = "https://tiles.efbx.io/";

/// The address of the service of the tiles of the significant weather.
pub(crate) const SIGWX: &str = "https://www.simbrief.com/ofp/sigwx/tiling/tiles/";

/// The address of the service of the weather of the airports.
pub(crate) const WEATHER: &str = "https://weather.efbx.io/v1/";

/// The address of the service of the tiles of the rain.
pub(crate) const WEATHER_TILES: &str = "https://api2.efbx.io/weather/";

/// The address of the service of the social network of efbX.
pub(crate) const SOCIAL: &str = "https://api2.efbx.io/";

/// The address of the service of the link of Discord.
pub(crate) const DISCORD: &str = "https://api2.efbx.io/discord/";

/// The address of the service that receives the screenshots of Discord.
pub(crate) const DISCORD_SCREENSHOTS: &str = "https://discord-screenshots.efbx.io/";

/// The address of the service that links the account of Raven.
pub(crate) const RAVEN: &str = "https://api2.efbx.io/raven/";

/// The address of the service that receives the presence of the pilot.
///
/// The original opens a secure WebSocket to this address and publishes the
/// state of the pilot every minute.
pub(crate) const PRESENCE: &str = "wss://efbx-presence.katiepilot.workers.dev/ws";

/// The address of the service that connects the device of Navigraph.
pub(crate) const NAVIGRAPH: &str = "https://efbx.io/php/";

/// The address of the service that holds the history of VATSIM.
pub(crate) const VATSIM_HISTORY: &str = "https://vatsim-history.efbx.io/history/v1/";

/// The address of the service that validates the session of the account.
pub(crate) const VALIDATE: &str = "https://api2.efbx.io/auth/validate.php";

/// The address of the service that renews the session of the account.
pub(crate) const REFRESH: &str = "https://api2.efbx.io/auth/refreshTokens.php";

/// The address of the service that resolves the stream of the installation.
pub(crate) const APP_STREAM: &str = "https://api2.efbx.io/version/checkVersion.php";

/// The address of the service that holds the catalogue of the applications of
/// the account.
pub(crate) const APP_CATALOGUE: &str = "https://efbx.io/php/getUserApps.php";

/// The address of the service that holds the catalogue of the application
/// store.
pub(crate) const APP_STORE: &str = "https://efbx.io/php/getAppStoreData.php";

/// The address of the service that holds the summary of the billing account.
pub(crate) const BILLING: &str = "https://api2.efbx.io/billing/summary-paddle.php";

/// The address of the service that drives the payments of the account.
pub(crate) const BILLING_API: &str = "https://api2.efbx.io/billing/";

/// The address of the service of the developers of efbX.
pub(crate) const DEVELOPER: &str = "https://api2.efbx.io/developer/";

/// The address of the service of the data of the developers of efbX.
pub(crate) const DEV_DATA: &str = "https://efbx.io/data/";

/// The address of the portal of the account, which may read the identity of
/// the device.
pub(crate) const ACCOUNT_PORTAL: &str = "https://account.efbx.io";

/// The address of the service of the logos of the airlines.
pub(crate) const AIRLINE_LOGO: &str = "https://api2.efbx.io/get/airlineLogo.php";

/// The address of the service of the table of the scores of the game of the
/// bird.
pub(crate) const FLAPPYBIRD: &str = "https://api2.efbx.io/get/";

/// The address of the service that keeps the scores of the game of the bird.
pub(crate) const FLAPPYBIRD_SCORE: &str = "https://efbx.io/php/";

/// The address of the service that holds the pictures of the aircraft.
pub(crate) const AIRCRAFT_IMAGE: &str = "https://api2.efbx.io/get/planespottersImage.php";

/// The address of the service of the account of the pilot.
pub(crate) const USER_PROFILE: &str = "https://api2.efbx.io/user/";

/// The address of the service that gives the ticket of the map of the wind.
pub(crate) const WINDY_TICKET: &str = "https://api2.efbx.io/windy/embed-ticket.php";

/// The address of the map of the wind of efbX.
pub(crate) const WINDY_APPLICATION: &str = "https://windy.efbx.io/";

/// The address of the service that holds the connections of the flights.
pub(crate) const FLIGHT_CONNECTIONS: &str = "https://api2.efbx.io/flight/connections.php";

/// The address of the service of the forecast of the wind.
pub(crate) const OPEN_METEO: &str = "https://api.open-meteo.com/v1/forecast";

/// The name of the environment variable of the repository of the packages.
pub(crate) const REPOSITORY_VARIABLE: &str = "OPENEFB_ORIGIN_REPOSITORY";

/// The name of the environment variable of the records of the installations.
pub(crate) const RECORDS_VARIABLE: &str = "OPENEFB_ORIGIN_RECORDS";

/// The name of the environment variable of the order of the applications.
pub(crate) const ORDER_VARIABLE: &str = "OPENEFB_ORIGIN_ORDER";

/// The name of the environment variable of the charts of the account.
pub(crate) const CHARTS_VARIABLE: &str = "OPENEFB_ORIGIN_CHARTS";

/// The name of the environment variable of the archives of the tiles.
pub(crate) const TILES_VARIABLE: &str = "OPENEFB_ORIGIN_TILES";

/// The name of the environment variable of the tiles of the significant
/// weather.
pub(crate) const SIGWX_VARIABLE: &str = "OPENEFB_ORIGIN_SIGWX";

/// The name of the environment variable of the weather of the airports.
pub(crate) const WEATHER_VARIABLE: &str = "OPENEFB_ORIGIN_WEATHER";

/// The name of the environment variable of the tiles of the rain.
pub(crate) const WEATHER_TILES_VARIABLE: &str = "OPENEFB_ORIGIN_WEATHER_TILES";

/// The name of the environment variable of the social network of efbX.
pub(crate) const SOCIAL_VARIABLE: &str = "OPENEFB_ORIGIN_SOCIAL";

/// The name of the environment variable of the service of the presence.
pub(crate) const PRESENCE_VARIABLE: &str = "OPENEFB_ORIGIN_PRESENCE";

/// The name of the environment variable of the service of the link of
/// Discord.
pub(crate) const DISCORD_VARIABLE: &str = "OPENEFB_ORIGIN_DISCORD";

/// The name of the environment variable of the service that receives the
/// screenshots of Discord.
pub(crate) const DISCORD_SCREENSHOTS_VARIABLE: &str = "OPENEFB_ORIGIN_DISCORD_SCREENSHOTS";

/// The name of the environment variable of the service that links the account
/// of Raven.
pub(crate) const RAVEN_VARIABLE: &str = "OPENEFB_ORIGIN_RAVEN";

/// The name of the environment variable of the service of Navigraph.
pub(crate) const NAVIGRAPH_VARIABLE: &str = "OPENEFB_ORIGIN_NAVIGRAPH";

/// The name of the environment variable of the history of VATSIM.
pub(crate) const VATSIM_HISTORY_VARIABLE: &str = "OPENEFB_ORIGIN_HISTORY";

/// The name of the environment variable of the validation of the session.
pub(crate) const VALIDATE_VARIABLE: &str = "OPENEFB_ORIGIN_VALIDATE";

/// The name of the environment variable of the renewal of the session.
pub(crate) const REFRESH_VARIABLE: &str = "OPENEFB_ORIGIN_REFRESH";

/// The name of the environment variable of the stream of the installation.
pub(crate) const APP_STREAM_VARIABLE: &str = "OPENEFB_ORIGIN_APP_STREAM";

/// The name of the environment variable of the catalogue of the applications
/// of the account.
pub(crate) const APP_CATALOGUE_VARIABLE: &str = "OPENEFB_ORIGIN_APP_CATALOGUE";

/// The name of the environment variable of the catalogue of the application
/// store.
pub(crate) const APP_STORE_VARIABLE: &str = "OPENEFB_ORIGIN_APP_STORE";

/// The name of the environment variable of the summary of the billing
/// account.
pub(crate) const BILLING_VARIABLE: &str = "OPENEFB_ORIGIN_BILLING";

/// The name of the environment variable of the service that drives the
/// payments of the account.
pub(crate) const BILLING_API_VARIABLE: &str = "OPENEFB_ORIGIN_BILLING_API";

/// The name of the environment variable of the service of the developers of
/// efbX.
pub(crate) const DEVELOPER_VARIABLE: &str = "OPENEFB_ORIGIN_DEVELOPER";

/// The name of the environment variable of the service of the data of the
/// developers of efbX.
pub(crate) const DEV_DATA_VARIABLE: &str = "OPENEFB_ORIGIN_DEV_DATA";

/// The name of the environment variable of the portal of the account.
pub(crate) const ACCOUNT_PORTAL_VARIABLE: &str = "OPENEFB_ORIGIN_ACCOUNT_PORTAL";

/// The name of the environment variable of the service of the logos of the
/// airlines.
pub(crate) const AIRLINE_LOGO_VARIABLE: &str = "OPENEFB_ORIGIN_AIRLINE_LOGO";

/// The name of the environment variable of the table of the scores of the
/// game of the bird.
pub(crate) const FLAPPYBIRD_VARIABLE: &str = "OPENEFB_ORIGIN_FLAPPYBIRD";

/// The name of the environment variable of the service that keeps the scores
/// of the game of the bird.
pub(crate) const FLAPPYBIRD_SCORE_VARIABLE: &str = "OPENEFB_ORIGIN_FLAPPYBIRD_SCORE";

/// The name of the environment variable of the service of the pictures of the
/// aircraft.
pub(crate) const AIRCRAFT_IMAGE_VARIABLE: &str = "OPENEFB_ORIGIN_AIRCRAFT_IMAGE";

/// The name of the environment variable of the service of the account of the
/// pilot.
pub(crate) const USER_PROFILE_VARIABLE: &str = "OPENEFB_ORIGIN_USER_PROFILE";

/// The name of the environment variable of the service that gives the ticket
/// of the map of the wind.
pub(crate) const WINDY_TICKET_VARIABLE: &str = "OPENEFB_ORIGIN_WINDY_TICKET";

/// The name of the environment variable of the map of the wind of efbX.
pub(crate) const WINDY_APPLICATION_VARIABLE: &str = "OPENEFB_ORIGIN_WINDY_APPLICATION";

/// The name of the environment variable of the service that holds the
/// connections of the flights.
pub(crate) const FLIGHT_CONNECTIONS_VARIABLE: &str = "OPENEFB_ORIGIN_FLIGHT_CONNECTIONS";

/// The name of the environment variable of the service of the forecast of the
/// wind.
pub(crate) const OPEN_METEO_VARIABLE: &str = "OPENEFB_ORIGIN_OPEN_METEO";

/// The address of the OpenEFB cloud service, when self-hosted.
///
/// When `OPENEFB_CLOUD_ORIGIN` is set, efbX service addresses default to this
/// origin with the service's original path. Per-service `OPENEFB_ORIGIN_*`
/// variables take precedence; other partner services keep their own origins.
pub(crate) const CLOUD_ORIGIN: &str = "";

/// The name of the environment variable of the OpenEFB cloud service.
pub(crate) const CLOUD_ORIGIN_VARIABLE: &str = "OPENEFB_CLOUD_ORIGIN";

/// Reads the cloud origin from the environment.
///
/// Returns `None` when the variable is unset or empty, so callers fall back
/// to the per-service address.
pub(crate) fn cloud_origin() -> Option<String> {
    address(CLOUD_ORIGIN_VARIABLE, CLOUD_ORIGIN).filter(|value| !value.is_empty())
}

/// Reads the address of a service from the environment.
///
/// The original connector names the addresses of the services of efbX in its
/// own code, and the port keeps them, so that the port works against the
/// services of efbX. The environment may replace every address, so that the
/// port may work against another backend later. An empty value disables the
/// service that the address serves.
pub(crate) fn address(variable: &str, default: &str) -> Option<String> {
    match std::env::var(variable) {
        Ok(value) if value.trim().is_empty() => None,
        Ok(value) => Some(value),
        Err(_) => Some(default.to_owned()),
    }
}

/// Reads the address of the folder of a service from the environment.
///
/// The address of a folder ends with a slash, so that the port may append the
/// name of a file to it.
pub(crate) fn folder(variable: &str, default: &str) -> Option<String> {
    address(variable, default).map(|value| folder_or(&value))
}

/// Turns the address of a folder into an address that ends with a slash.
///
/// The original appends the name of a file to the address of the folder of
/// the service, so the address of a folder ends with a slash.
pub(crate) fn folder_or(address: &str) -> String {
    if address.ends_with('/') {
        address.to_owned()
    } else {
        format!("{address}/")
    }
}

/// Reads the address of a service from the environment, falling back to the
/// cloud origin when `OPENEFB_CLOUD_ORIGIN` is set and no per-service
/// `OPENEFB_ORIGIN_*` variable names an address. This applies only to efbX
/// service defaults, including presence; other partner services keep their
/// original origins.
pub(crate) fn service_address(variable: &str, default: &str) -> Option<String> {
    // Per-service environment variable takes precedence, preserving its
    // trailing slash when the caller expects a folder-style address.
    if let Ok(var_value) = std::env::var(variable) {
        if !var_value.trim().is_empty() {
            return Some(var_value.to_owned());
        }
    }
    // The cloud origin replaces efbX service origins and the presence worker.
    // Keep each default path so callers retain their endpoint. Other partner
    // services such as Open-Meteo retain their own origin.
    if let Some(cloud_origin) = cloud_origin() {
        if variable != PRESENCE_VARIABLE && !is_efbx_origin(default) {
            return Some(default.to_owned());
        }
        let path = default
            .find("://")
            .and_then(|scheme| {
                default[scheme + 3..]
                    .find('/')
                    .map(|slash| scheme + 3 + slash)
            })
            .map(|start| &default[start..])
            .unwrap_or("");
        let mut origin = cloud_origin.trim_end_matches('/').to_owned();
        if default.starts_with("ws://") || default.starts_with("wss://") {
            if origin.starts_with("https://") {
                origin = origin.replacen("https://", "wss://", 1);
            } else if origin.starts_with("http://") {
                origin = origin.replacen("http://", "ws://", 1);
            }
        }
        Some(format!("{}{path}", origin.trim_end_matches('/')))
    } else {
        Some(default.to_owned())
    }
}

/// Whether a service default is hosted by an efbX domain.
fn is_efbx_origin(default: &str) -> bool {
    let Some(authority) = default.split_once("://").map(|(_, rest)| rest) else {
        return false;
    };
    let host = authority.split('/').next().unwrap_or_default();
    let host = host
        .rsplit('@')
        .next()
        .unwrap_or(host)
        .split(':')
        .next()
        .unwrap_or(host);
    host == "efbx.io" || host.ends_with(".efbx.io")
}

#[cfg(test)]
mod tests {
    use super::folder;

    #[test]
    fn reads_the_address_of_a_service_that_the_environment_names() {
        let variable = "OPENEFB_ORIGIN_TEST_ADDRESS";
        // The environment does not name the address, so the port keeps the
        // address of the original.
        assert_eq!(
            folder(variable, "https://example.test/service"),
            Some("https://example.test/service/".to_owned())
        );
        std::env::set_var(variable, "https://other.test/");
        assert_eq!(
            folder(variable, "https://example.test/service"),
            Some("https://other.test/".to_owned())
        );
        // An empty value disables the service.
        std::env::set_var(variable, "");
        assert_eq!(folder(variable, "https://example.test/service"), None);
        std::env::remove_var(variable);
    }

    #[test]
    fn keeps_the_path_of_efbx_defaults_when_falling_back_to_the_cloud_origin() {
        let variable = "OPENEFB_ORIGIN_TEST_SERVICE_ADDRESS";
        std::env::remove_var(variable);
        std::env::set_var("OPENEFB_CLOUD_ORIGIN", "http://127.0.0.1:9876/");
        std::env::remove_var(super::PRESENCE_VARIABLE);
        assert_eq!(
            super::service_address(variable, "https://efbx.io/php/getAppStoreData.php"),
            Some("http://127.0.0.1:9876/php/getAppStoreData.php".to_owned())
        );
        assert_eq!(
            super::service_address(variable, "https://api2.efbx.io/charts/"),
            Some("http://127.0.0.1:9876/charts/".to_owned())
        );
        assert_eq!(
            super::service_address(
                super::PRESENCE_VARIABLE,
                "wss://efbx-presence.katiepilot.workers.dev/ws"
            ),
            Some("ws://127.0.0.1:9876/ws".to_owned())
        );
        assert_eq!(
            super::service_address(variable, "https://api.open-meteo.com/v1/forecast"),
            Some("https://api.open-meteo.com/v1/forecast".to_owned())
        );
        std::env::set_var(variable, "http://other.test/custom/");
        assert_eq!(
            super::service_address(variable, "https://efbx.io/php/getAppStoreData.php"),
            Some("http://other.test/custom/".to_owned())
        );
        std::env::remove_var(variable);
        std::env::remove_var("OPENEFB_CLOUD_ORIGIN");
    }
}
