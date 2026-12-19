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

/// The name of the environment variable of the backend of efbX.
///
/// The variable names one address that replaces every address of efbX at
/// once. The path of every address stays the same, so that the client app
/// reaches the same routes of the backend as it reaches of the services of
/// efbX.
pub(crate) const EFBX_VARIABLE: &str = "OPENEFB_ORIGIN_EFBX";

/// Reads the address of a service from the environment.
///
/// The original connector names the addresses of the services of efbX in its
/// own code, and the port keeps them, so that the port works against the
/// services of efbX. The environment may replace every address, so that the
/// port may work against another backend later. An empty value disables the
/// service that the address serves.
///
/// The address of the backend of efbX replaces every address of efbX that the
/// environment does not name. The path of the address stays the same, so that
/// the routes of the backend answer the same paths as the services of efbX.
pub(crate) fn address(variable: &str, default: &str) -> Option<String> {
    match std::env::var(variable) {
        Ok(value) if value.trim().is_empty() => None,
        Ok(value) => Some(value),
        Err(_) => Some(rewritten(default)),
    }
}

/// Reads the address of the backend of efbX from the environment.
///
/// The address replaces every address of efbX at once. The environment may
/// name it, so that the client app may switch to a local backend without
/// naming every service of efbX on its own.
pub(crate) fn efbx_backend() -> Option<String> {
    match std::env::var(EFBX_VARIABLE) {
        Ok(value) if value.trim().is_empty() => None,
        Ok(value) => Some(value.trim().to_owned()),
        Err(_) => None,
    }
}

/// Replaces the address of the backend of efbX with the address of the
/// service that it names.
///
/// The path of the address of the service stays the same, so that the routes
/// of the backend answer the same paths as the service that it replaces. An
/// address that does not belong to efbX stays the same.
pub(crate) fn rewritten(address: &str) -> String {
    let Some(backend) = efbx_backend() else {
        return address.to_owned();
    };
    rewrite(address, &backend).unwrap_or_else(|| address.to_owned())
}

/// Replaces the address of a service of efbX with the address of the backend
/// of efbX.
///
/// The path of the address of the service stays the same and the path of the
/// backend becomes the folder that holds the service. The answer is `None`
/// when the address does not belong to efbX or when the backend is not an
/// address.
pub(crate) fn rewrite(address: &str, backend: &str) -> Option<String> {
    let target = url::Url::parse(address).ok()?;
    if !is_efbx_host(target.host_str().unwrap_or_default()) {
        return None;
    }
    let base = url::Url::parse(backend).ok()?;
    if base.cannot_be_a_base() {
        return None;
    }

    let mut rewritten = base.clone();
    let prefix = base.path().trim_end_matches('/');
    let path = format!("{prefix}{}", target.path());
    rewritten.set_path(&path);
    rewritten.set_query(target.query());
    rewritten.set_fragment(target.fragment());
    Some(rewritten.to_string())
}

/// Whether the host of an address belongs to efbX.
fn is_efbx_host(host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    host == "efbx.io" || host.ends_with(".efbx.io")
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

#[cfg(test)]
mod tests {
    use super::{folder, rewrite};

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
    fn replaces_the_host_of_every_service_of_efbx() {
        let backend = "http://127.0.0.1:35811/";
        assert_eq!(
            rewrite("https://api2.efbx.io/auth/validate.php", backend).as_deref(),
            Some("http://127.0.0.1:35811/auth/validate.php")
        );
        assert_eq!(
            rewrite("https://tiles.efbx.io/pmtiles3/airport.pmtiles", backend).as_deref(),
            Some("http://127.0.0.1:35811/pmtiles3/airport.pmtiles")
        );
        assert_eq!(
            rewrite("https://weather.efbx.io/v1/", backend).as_deref(),
            Some("http://127.0.0.1:35811/v1/")
        );
        assert_eq!(
            rewrite(
                "https://vatsim-history.efbx.io/history/v1/manifest.json",
                backend
            )
            .as_deref(),
            Some("http://127.0.0.1:35811/history/v1/manifest.json")
        );
        assert_eq!(
            rewrite("https://account.efbx.io", backend).as_deref(),
            Some("http://127.0.0.1:35811/")
        );
    }

    #[test]
    fn keeps_the_addresses_of_the_other_services() {
        let backend = "http://127.0.0.1:35811/";
        assert_eq!(
            rewrite("https://www.simbrief.com/ofp/sigwx/", backend),
            None
        );
        assert_eq!(
            rewrite("https://api.open-meteo.com/v1/forecast", backend),
            None
        );
        assert_eq!(rewrite("not an address", backend), None);
    }

    #[test]
    fn keeps_the_folder_of_the_backend() {
        let backend = "http://127.0.0.1:35811/efbx/";
        assert_eq!(
            rewrite("https://api2.efbx.io/billing/", backend).as_deref(),
            Some("http://127.0.0.1:35811/efbx/billing/")
        );
    }
}
