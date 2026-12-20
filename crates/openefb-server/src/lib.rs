use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;

use axum::extract::{ConnectInfo, Extension, Request, State};
use axum::http::Method;
use axum::middleware;
use axum::response::{Json, Response};
use axum::routing::get;
use axum::Router;
use serde_json::json;
use tokio::sync::oneshot;
use tracing::{error, info, warn};

mod account_session;
mod admin_api;
mod aircraft_adapters;
mod aircraft_context;
mod aircraft_fuel;
pub mod aircraft_ops;
mod aircraft_payload;
mod aircraft_profiles;
mod airline_logo;
mod airports;
mod airports_api;
mod airspaces;
mod allocator;
mod analytics;
mod app_archive;
mod app_catalogue;
mod app_repository;
mod app_routes;
mod app_store;
mod backgrounds;
mod billing;
mod chart_geometry;
mod chart_pdf;
mod chart_theme;
mod charts;
mod cloud_api;
mod connector_api;
mod connector_http;
mod developer;
mod development;
mod device_identity;
mod diagnostics;
mod discord;
mod disembarkation;
mod door_api;
mod door_core;
mod ebrief;
mod endpoint_policy;
mod fenix;
pub mod fenix_efb;
mod fenix_simbrief;
mod file_picker;
mod fir_lookup;
mod flappybird;
mod flight_connections;
mod flight_recovery;
mod flight_tracker;
mod frontend_api;
mod frontend_bootstrap;
mod fslabs;
mod fuel_api;
mod fuel_core;
mod grid_mora;
mod gsx;
mod gui_control;
mod identity;
mod images;
mod installed_aircraft;
mod installed_version;
mod installer;
mod jetway;
mod launcher;
mod lido;
mod live_activity;
mod local_ipv4;
mod local_preferences;
mod local_time;
mod logbook;
mod logbook_repair;
mod magnetic_track;
mod manuals;
mod mobile_app;
mod nav_api;
mod nav_pack;
mod navigraph;
mod oauth;
mod origin_proxy;
mod payload_api;
mod pmdg_broadcast;
pub mod pmdg_cdu;
mod premium_required;
mod presence;
mod raven;
mod runway_intersections;
mod runways;
mod runways_api;
mod scenery;
mod screenshot_capture;
mod screenshots;
mod session_api;
mod settings_events;
mod settings_file;
mod sim_api;
mod sim_bridge;
mod sim_diagnostics;
mod sim_probe;
mod sim_state;
mod simbrief;
mod simbrief_restart;
mod simdata;
mod social_api;
mod static_files;
mod tracked_logbook;
mod updater;
mod utc;
mod vatsim;
mod vatsim_history;
mod vendor;
mod verified_session;
mod version_api;
mod visited_countries;
mod volanta_import;
mod vpilot;
mod vpilot_capture;
mod weather;
mod wf2024;
mod winds;
mod windy;

pub use account_session::{
    default_app_data_root, AccountSessionConfig, AccountSessionService, AuthenticatedSession,
    SessionError,
};
pub use aircraft_ops::{
    AircraftCommand, AircraftCommandSender, AircraftOps, AircraftOpsSlot, PayloadStationInfo,
};
pub use aircraft_profiles::AircraftProfileCatalogue;
pub use airports::{AirportCache, AirportLookupItem};
pub use app_archive::ArchiveKeyError;
pub use app_catalogue::AppCatalogueEntry;
pub use connector_api::ApiAccountError;
pub use fenix_efb::{FenixEfbError, FenixEfbImporter, FenixEfbSlot};
pub use gui_control::{GuiCommand, GuiControl};
pub use installed_version::installed_efbx_version;
pub use jetway::{JetwayContext, NativeJetway, NativeParking};
pub use live_activity::LiveActivityRegistration;
pub use local_preferences::{PathPicker, PathPickerAnswer, WindowsStartup};
pub use oauth::OAuthConfig;
pub use pmdg_cdu::{PmdgCduKey, PmdgCduScreen};
pub use runways::{Runway, RunwayCache, RunwayDataset};
pub use sim_state::{AccountStatus, Location, PayloadStation, SimState};
pub use updater::{check_update, download_installer, InstallerError, UpdateReport};
pub use verified_session::VerifiedSession;

pub const CONNECTOR_PORT: u16 = 35810;
pub const CONNECTOR_LOOPBACK_ORIGIN: &str = "http://127.0.0.1:35810";

/// The path of the settings file of the connector.
///
/// The original reads `%APPDATA%\efbX\Settings.json`.
fn settings_file_path() -> std::path::PathBuf {
    account_session::default_app_data_root().join("Settings.json")
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind_addr: SocketAddr,
    pub app_name: &'static str,
    pub app_version: &'static str,
    /// Root of the installed `efbFiles` tree. It remains external to this
    /// repository because the frontend payload is proprietary.
    pub frontend_root: Option<std::path::PathBuf>,
    /// The origin of the original efbX backend from which frontend static
    /// assets and encrypted application archives are fetched when they are
    /// not available on disk. When set, the server can run without a local
    /// `efbFiles` tree.
    pub remote_frontend_origin: Option<String>,
}

pub struct ServerHandle {
    pub local_addr: SocketAddr,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    archives: Arc<app_archive::AppArchiveStore>,
    api_access: Arc<connector_api::ConnectorApiAccess>,
    app_catalogue: Arc<app_catalogue::AppCatalogue>,
    /// The repository of the packages of the application store.
    app_repository: Arc<app_repository::AppRepository>,
    /// The order of the applications and the journal of the onboarding.
    app_store: Arc<app_store::AppStore>,
    oauth: Arc<oauth::OAuthService>,
    app_data: frontend_api::AppDataPaths,
    device_identity: Arc<std::sync::RwLock<Option<String>>>,
    session_authenticated: Arc<AtomicBool>,
    sim_state: Arc<sim_state::SimStateStore>,
    /// The tracker of the flight of the pilot.
    flight_tracker: Arc<flight_tracker::FlightTracker>,
    /// The offer of the disembarkation of an arrival.
    disembarkation: Arc<disembarkation::Disembarkation>,
    account_status: Arc<std::sync::RwLock<sim_state::AccountStatus>>,
    nav_packs: Arc<nav_pack::NavPackStore>,
    simulator: Option<sim_bridge::SimulatorHandle>,
    simulator_lifecycle: Arc<openefb_simconnect::lifecycle::Lifecycle>,
    simulator_control: Arc<std::sync::RwLock<Option<sim_bridge::SimulatorControl>>>,
    aircraft_ops: aircraft_ops::AircraftOpsSlot,
    aircraft_profiles: Arc<std::sync::RwLock<Option<Arc<AircraftProfileCatalogue>>>>,
    installed_aircraft: Arc<installed_aircraft::InstalledAircraftStore>,
    verified_session: Arc<verified_session::VerifiedSessionStore>,
    airports: Arc<airports::AirportStore>,
    airport_cache: Arc<std::sync::RwLock<Option<airports::AirportCache>>>,
    /// The runway dataset of the connector.
    runways: Arc<runways::RunwayStore>,
    runway_cache: Arc<std::sync::RwLock<Option<runways::RunwayCache>>>,
    /// The airspaces of the map of efbX.
    airspaces: Arc<airspaces::AirspaceService>,
    /// The service of the intersections of the runways.
    intersections: Arc<runway_intersections::IntersectionService>,
    /// The store of the credentials of the connection of Navigraph.
    navigraph: Arc<navigraph::NavigraphStore>,
    loaded_shell_stream: Arc<std::sync::RwLock<Option<String>>>,
    installed_version: Arc<std::sync::RwLock<Option<String>>>,
    session: Arc<std::sync::RwLock<Option<AuthenticatedSession>>>,
    session_service: Arc<std::sync::RwLock<Option<Arc<AccountSessionService>>>>,
    gsx: Arc<gsx::GsxService>,
    /// The client and the endpoints of the efbX backend.
    cloud: Arc<cloud_api::CloudService>,
    /// The client and the endpoints of the services of the weather.
    weather: Arc<weather::WeatherService>,
    /// The callsign of the flight plan of the operator.
    simbrief_callsign: Arc<std::sync::RwLock<String>>,
    /// The identifier of the plan of SimBrief that the connector holds.
    simbrief_request_id: Arc<std::sync::RwLock<String>>,
    /// The client of the service of SimBrief.
    simbrief_client: Arc<simbrief::SimBriefClient>,
    /// The client of the GraphQL service of the Fenix aircraft.
    fenix: Option<Arc<fenix::FenixClient>>,
    /// The hidden electronic flight bag of the Fenix aircraft.
    fenix_efb: fenix_efb::FenixEfbSlot,
    /// The client of the service that writes the fuel of the FS Labs
    /// aircraft.
    fslabs: Option<Arc<fslabs::FslabsClient>>,
    /// The local data of the WF2024 application.
    wf2024: Arc<wf2024::Wf2024Store>,
    /// The cache of the history of VATSIM.
    vatsim_history: Arc<vatsim_history::VatsimHistoryCache>,
    /// The seams of the routes of the local preferences.
    local_preferences: local_preferences::LocalPreferences,
    /// The relays of the services of efbX and of its partners.
    origin_proxy: Arc<origin_proxy::OriginProxy>,
    /// The commands that the connector sends to the window of efbX.
    gui: Arc<gui_control::GuiControl>,
    /// The capture of the transmissions of vPilot.
    vpilot_capture: Arc<vpilot_capture::VpilotCapture>,
    /// The service of the logos of the airlines.
    airline_logo: Arc<airline_logo::AirlineLogoService>,
    /// The service of the code of the application of the mobile phone.
    mobile_qr: Arc<mobile_app::MobileQrService>,
    /// The logbook of the account.
    logbook: Arc<logbook::LogbookStore>,
    /// The flight that ended while the connector was not running and that
    /// waits for the airports of the account.
    pending_flight: Arc<std::sync::Mutex<Option<flight_tracker::TrackedFlight>>>,
    /// The client that publishes the presence of the pilot.
    presence: Arc<presence::PresenceService>,
    /// The service of the link of Discord.
    discord: Arc<discord::DiscordService>,
    /// The service of the link of Raven.
    raven: Arc<raven::RavenService>,
    /// The service of the pictures of the aircraft.
    aircraft_images: Arc<images::AircraftImageService>,
    /// The service of the account of the pilot.
    user_profile: Arc<identity::UserProfileService>,
    /// The service of the game of the bird that flies.
    flappybird: Arc<flappybird::FlappybirdService>,
    /// The cache of the scenery that is installed.
    installed_scenery: Arc<scenery::InstalledSceneryStore>,
    /// The cache of the cells of the minimum usable altitudes.
    grid_mora: Arc<grid_mora::GridMoraStore>,
    /// The service of the forecast of the wind.
    winds: Arc<winds::WindForecastService>,
    /// The registration of the live activity of the flight.
    live_activity: Arc<live_activity::LiveActivityService>,
    /// The service of the map of the wind of efbX.
    windy: Arc<windy::WindyService>,
    /// The service of the connections of the flights of efbX.
    flight_connections: Arc<flight_connections::FlightConnectionsService>,
}

impl ServerHandle {
    /// The command that the window of efbX has to carry out.
    ///
    /// The original closes its own window and starts itself again. The port
    /// splits the connector and the window, so the shell of the port takes
    /// the command and carries it out.
    pub fn take_gui_command(&self) -> Option<GuiCommand> {
        self.gui.take()
    }

    /// Whether the connector waits for the window of efbX to carry out a
    /// command.
    pub fn has_gui_command(&self) -> bool {
        self.gui.is_pending()
    }

    /// The shared control of the window of efbX.
    ///
    /// The shell of the port polls the control, because the window of efbX
    /// and the connector of efbX live in different threads.
    pub fn gui_control(&self) -> GuiControl {
        (*self.gui).clone()
    }
    /// Binds the verified account used when signing frontend API requests.
    pub fn bind_account(&self, account: &str) -> Result<(), ApiAccountError> {
        self.api_access.bind_account(account)
    }

    /// Applies a restored efbX account session to the running server.
    ///
    /// The account is bound for the lifetime of the process, the session AES
    /// key unlocks the encrypted application archives and the authenticated
    /// catalogue decides which application documents receive an
    /// application-scoped token.
    pub fn apply_session(
        &self,
        session: &AuthenticatedSession,
        catalogue: &[AppCatalogueEntry],
    ) -> Result<(), SessionApplyError> {
        self.bind_account(&session.user_id)
            .map_err(SessionApplyError::Account)?;
        if let Some(key) = session.aes_key_base64.as_deref() {
            self.set_archive_key_base64(key)
                .map_err(SessionApplyError::Archive)?;
            // The original encrypts the packs of the airspaces with the same
            // key that the validation of the session returns.
            self.airspaces.set_aes_key_base64(Some(key.to_owned()));
            // The original downloads the packs of the airspaces once it knows
            // the key that encrypts them.
            self.airspaces.start_refresh();
        }
        self.set_app_catalogue(catalogue);
        self.set_device_identity(&session.device_identity);
        // The original private store requires a signed-in account with a
        // non-empty access code.
        self.session_authenticated
            .store(!session.access_token.trim().is_empty(), Ordering::Release);
        // The simulator status reports the subscription of the account.
        if let Ok(mut status) = self.account_status.write() {
            status.is_premium = session.premium;
            status.is_founder = session.founder;
        }
        // The original publishes the verified session in
        // `/efbx/auth/session`.
        self.set_verified_session(session);
        if let Ok(mut stored) = self.session.write() {
            *stored = Some(session.clone());
        }
        // The original reads the access code of the running session every
        // time that it opens the connection to the service of the presence.
        self.presence
            .set_token(Some(session.access_token.trim().to_owned()));
        Ok(())
    }

    /// Publishes the verified account session.
    ///
    /// The original keeps the session in a static dictionary and answers
    /// `/efbx/auth/session` with it.
    pub fn set_verified_session(&self, session: &AuthenticatedSession) {
        self.verified_session
            .set_valid(verified_session::VerifiedSession {
                user_id: session.user_id.trim().to_owned(),
                username: session.username.trim().to_owned(),
                email: session.email.trim().to_owned(),
                first_name: session.first_name.trim().to_owned(),
                last_name: session.last_name.trim().to_owned(),
            });
    }

    /// Records that no account is signed in.
    ///
    /// The original reports the reason in `/efbx/auth/session`.
    pub fn set_session_failure(&self, reason: &str) {
        self.verified_session.set_failure(reason);
        // The original does not publish the presence of a pilot that is not
        // signed in.
        self.presence.set_token(None);
    }

    /// Selects the service that restores and refreshes the account session.
    ///
    /// The original refreshes the application catalogue from the backend
    /// when the frontend asks for it.
    pub fn set_session_service(&self, service: Arc<AccountSessionService>) {
        // The original publishes the identity of the installation to the
        // portal of the account, so that the portal binds the account to the
        // installation before the account is signed in.
        if let Some(identity) = service.device_identity() {
            self.set_device_identity(&identity);
        }
        if let Ok(mut configured) = self.session_service.write() {
            *configured = Some(service);
        }
    }

    /// Publishes the latest snapshot of the simulator.
    ///
    /// The original keeps the telemetry of the aircraft in the static
    /// `Location` class. The simulator adapter of the Rust connector
    /// publishes the same values here.
    pub fn publish_sim_state(&self, state: SimState) {
        let moment = state.updated_at.unwrap_or_else(std::time::SystemTime::now);
        // The original hands every snapshot of the simulator to the tracker
        // of the flight, so the port does the same.
        self.flight_tracker.observe(&state);
        // The original writes the flight of the pilot into the logbook of the
        // account when the flight ends, and it offers the disembarkation of
        // the arrival when it wrote the flight.
        if let Some(flight) = self.flight_tracker.take_finished_flight() {
            let outcome = tracked_logbook::append_flight_of_the_account(
                &self.logbook,
                &self.app_data,
                &self.airports,
                &flight,
            );
            if matches!(
                outcome,
                tracked_logbook::AppendOutcome::Appended | tracked_logbook::AppendOutcome::Present
            ) {
                self.flight_tracker.mark_flight_written();
            }
            if matches!(outcome, tracked_logbook::AppendOutcome::Appended) {
                let aircraft = state.title.clone().unwrap_or_default();
                self.disembarkation
                    .offer(&flight.id, flight.break_reason.as_deref(), &aircraft);
            }
            // The original keeps the flight that ended for the presence of the
            // pilot, so that the presence still names the flight while the
            // pilot does not fly.
            self.flight_tracker.retain_for_presence(&flight);
        }
        // The original writes the flight of the pilot into its recovery file
        // every five seconds, and it removes the file when the flight is in
        // the logbook of the account.
        self.persist_tracked_flight(moment);
        // The original writes the file of the presence when the flight that
        // the presence keeps changes.
        self.apply_presence_change();
        self.sim_state.publish(state);
    }

    /// Writes the flight of the pilot into its recovery file.
    ///
    /// The original keeps the flight of the pilot in
    /// `Flights/current_flight_state.json`, so that the flight survives a
    /// crash of the connector.
    fn persist_tracked_flight(&self, moment: std::time::SystemTime) {
        let Some(folder) = self.app_data.flights_folder() else {
            return;
        };
        if self.flight_tracker.flight_is_written() {
            flight_recovery::delete_state(&folder);
            return;
        }
        if let Some(flight) = self.flight_tracker.flight_to_persist(moment) {
            if let Err(error) = flight_recovery::write_state(&folder, &flight) {
                tracing::warn!(%error, "the flight of the pilot could not be written");
            }
        }
    }

    /// Writes the flight of the pilot into its recovery file when the
    /// connector stops.
    ///
    /// The original writes the flight of the pilot when it stops, so that the
    /// flight does not lose the samples of its route.
    fn flush_tracked_flight(&self) {
        let Some(folder) = self.app_data.flights_folder() else {
            return;
        };
        if self.flight_tracker.flight_is_written() {
            flight_recovery::delete_state(&folder);
            return;
        }
        if let Some(flight) = self.flight_tracker.flight_to_flush() {
            if let Err(error) = flight_recovery::write_state(&folder, &flight) {
                tracing::warn!(%error, "the flight of the pilot could not be written");
            }
        }
    }

    /// Writes the change of the flight that the presence keeps into its file.
    ///
    /// The original writes the file of the presence when the flight that ended
    /// is kept and it removes the file when a new flight starts.
    fn apply_presence_change(&self) {
        apply_presence_change(&self.flight_tracker, &self.app_data);
    }

    /// Removes the published snapshot of the simulator.
    pub fn clear_sim_state(&self) {
        self.sim_state.clear();
    }

    /// Offers the disembarkation of an arrival.
    ///
    /// The original offers the disembarkation of an arrival when the flight
    /// of the pilot ends, and it forgets the offer when the flight broke.
    /// The port offers it from the tracker of the flight, and this seam lets
    /// the shell and the tests offer an arrival directly.
    pub fn offer_disembarkation(
        &self,
        flight_id: &str,
        break_reason: Option<&str>,
        aircraft: &str,
    ) {
        self.disembarkation.offer(flight_id, break_reason, aircraft);
    }

    /// The published snapshot of the simulator.
    pub fn sim_state(&self) -> SimState {
        self.sim_state.snapshot()
    }

    /// Starts the connection to Microsoft Flight Simulator.
    ///
    /// The original connector opens the SimConnect session as soon as it
    /// starts and reconnects whenever the simulator appears. The Rust port
    /// does the same in a background thread.
    pub fn start_simulator(&mut self) -> Result<(), String> {
        if self.simulator.is_some() {
            return Ok(());
        }
        #[cfg(windows)]
        {
            let transport = openefb_simconnect::native::NativeTransport::load()
                .map_err(|error| error.to_string())?;
            // The original starts the companion applications of the Launchpad
            // with the session of the simulator.
            let launchpad = Arc::new(launcher::Launchpad::new(
                self.app_data.clone(),
                Arc::clone(&self.account_status),
                Arc::clone(&self.installed_aircraft),
            ));
            let (handle, commands) = sim_bridge::start(
                transport,
                Arc::clone(&self.sim_state),
                Arc::clone(&self.simulator_lifecycle),
                Some(launchpad),
                Arc::clone(&self.flight_tracker),
            );
            // The original writes to the simulator from the thread that
            // owns the SimConnect session, so the port hands the commands
            // of the routes over to that thread.
            if let Some(control) = self
                .simulator_control
                .read()
                .ok()
                .and_then(|control| control.clone())
            {
                control.set_commands(commands);
            }
            self.simulator = Some(handle);
            Ok(())
        }
        #[cfg(not(windows))]
        {
            Err("the SimConnect adapter is only available on Windows".to_owned())
        }
    }

    /// Stops the connection to Microsoft Flight Simulator.
    pub fn stop_simulator(&mut self) {
        if let Some(mut simulator) = self.simulator.take() {
            simulator.stop();
        }
    }

    /// The health of the SimConnect session.
    ///
    /// The original reports the same snapshot in its diagnostics.
    pub fn simulator_health(&self) -> Option<openefb_simconnect::HealthSnapshot> {
        Some(self.simulator_lifecycle.health_snapshot(
            sim_bridge::is_simulator_process_running(),
            std::time::SystemTime::now(),
        ))
    }

    /// Applies the account facts that the simulator status reports.
    pub fn set_account_status(&self, status: sim_state::AccountStatus) {
        if let Ok(mut configured) = self.account_status.write() {
            *configured = status;
        }
    }

    /// Applies the user group that the version check reported.
    pub fn set_user_group(&self, user_group: i64) {
        if let Ok(mut configured) = self.account_status.write() {
            configured.user_group = user_group;
        }
    }

    /// Selects the folder that holds the installed navigation packages.
    ///
    /// The original keeps the downloaded navigation pack in
    /// `%LOCALAPPDATA%\efbX\navdata` and serves the PMTiles archives inside
    /// it from `/efbx/navdata`.
    pub fn set_navigation_pack_folder(&self, folder: Option<std::path::PathBuf>) {
        self.nav_packs.set_folder(folder);
    }

    /// The installed aircraft that were found by the last scan.
    ///
    /// The original scans the package folders of every simulator when it
    /// starts and answers `/aircraft/installed` from that cache.
    pub fn installed_aircraft(&self) -> installed_aircraft::InstalledAircraftSnapshot {
        self.installed_aircraft.snapshot()
    }

    /// Scans the package folders of every simulator again.
    ///
    /// The original refreshes the cache when `/aircraft/installed/rescan` is
    /// called and when it scans the simulator content at startup.
    pub fn rescan_installed_aircraft(&self) -> installed_aircraft::InstalledAircraftSnapshot {
        self.installed_aircraft.rescan()
    }

    /// Scans the package folders of every simulator in the background.
    ///
    /// The original scans the simulator content when it starts, so the
    /// frontend can ask for the installed aircraft without waiting for the
    /// scan to finish.
    pub fn start_installed_aircraft_scan(&self) {
        let store = Arc::clone(&self.installed_aircraft);
        std::thread::spawn(move || {
            let snapshot = store.rescan();
            tracing::info!(
                success = snapshot.success,
                reason = %snapshot.reason,
                count = snapshot.count,
                "The installed aircraft were scanned"
            );
        });
    }

    /// Selects the settings file that holds the simulator directories.
    ///
    /// The original reads `%APPDATA%\efbX\Settings.json`, so the port uses
    /// the same file. The seam exists for the tests.
    pub fn set_installed_aircraft_settings_path(&self, settings_path: std::path::PathBuf) {
        self.installed_aircraft.set_settings_path(settings_path);
    }

    /// Selects the settings file that holds the simulator directories of the
    /// scenery.
    ///
    /// The original reads `%APPDATA%\efbX\Settings.json` for the scan of the
    /// scenery too, so the port uses the same file. The seam exists for the
    /// tests.
    pub fn set_installed_scenery_settings_path(&self, settings_path: std::path::PathBuf) {
        self.installed_scenery.set_settings_path(settings_path);
    }

    /// Scans the packages of the scenery again.
    ///
    /// The original refreshes the cache of the scenery when the pilot asks
    /// for it and when it scans the simulator content at startup.
    pub fn rescan_installed_scenery(&self) -> scenery::InstalledScenerySnapshot {
        self.installed_scenery.rescan()
    }

    /// Forgets the cells of the minimum usable altitudes.
    ///
    /// The original forgets the cells when the route manual is installed or
    /// when it is removed, because the cells come from the archive of the
    /// route manual.
    pub fn forget_grid_mora(&self) {
        self.grid_mora.invalidate();
    }

    /// The registration of the live activity of the flight.
    ///
    /// The original keeps the registration of the live activity of the phone
    /// of the pilot in the program, and the shell of the port reads it here.
    pub fn live_activity_registration(&self) -> Option<live_activity::LiveActivityRegistration> {
        self.live_activity.registration()
    }

    /// Publishes the catalogue of the aircraft profiles.
    ///
    /// The original reads `AircraftProfiles.json` from the directory of its
    /// assembly. The catalogue decides which route the fuel and the
    /// payload adapters use for the loaded aircraft.
    pub fn set_aircraft_profiles(&self, catalogue: Option<Arc<AircraftProfileCatalogue>>) {
        if let Ok(mut configured) = self.aircraft_profiles.write() {
            *configured = catalogue;
        }
    }

    /// Reads the catalogue of the aircraft profiles of the installation.
    ///
    /// The original reads `AircraftProfiles.json` from the directory of its
    /// assembly. The port looks at the directory of the frontend first,
    /// because that is the directory of the installed application.
    pub fn load_aircraft_profiles(&self, frontend_root: Option<&std::path::Path>) {
        let Some(path) = aircraft_profiles::profiles_path(frontend_root) else {
            info!("The aircraft profiles of the installation were not found");
            return;
        };
        match AircraftProfileCatalogue::load(&path) {
            Ok(catalogue) => {
                info!(
                    count = catalogue.len(),
                    path = %path.display(),
                    "The aircraft profiles of the installation were loaded"
                );
                self.set_aircraft_profiles(Some(Arc::new(catalogue)));
            }
            Err(error) => {
                error!(%error, path = %path.display(), "The aircraft profiles could not be read");
            }
        }
    }

    /// Replaces the operations on the aircraft.
    ///
    /// The original writes to the simulator through the thread that owns
    /// the SimConnect session. The seam exists for the tests.
    pub fn set_aircraft_ops(&self, ops: Arc<dyn aircraft_ops::AircraftOps>) {
        self.aircraft_ops.set(ops);
    }

    /// Overrides the address of the remote server of GSX.
    ///
    /// The original connects to the port that the addons of Couatl name. The
    /// seam lets the tests of the connector speak with a fake server of GSX.
    pub fn set_gsx_endpoint(&self, endpoint: Option<String>) {
        self.gsx.set_endpoint(endpoint);
    }

    /// Overrides the check of the processes of the simulator and of GSX.
    ///
    /// The original only connects to GSX when the simulator and GSX run. The
    /// seam lets the tests of the connector speak with a fake server of GSX
    /// without a simulator.
    pub fn set_gsx_prerequisites_satisfied(&self, satisfied: Option<bool>) {
        self.gsx.set_prerequisites_satisfied(satisfied);
    }

    /// Selects the cache of the airport dataset.
    ///
    /// The original keeps the dataset and the AIRAC state below
    /// `%APPDATA%\efbX\cache`.
    pub fn set_airport_cache(&self, cache: AirportCache) {
        if let Ok(mut configured) = self.airport_cache.write() {
            *configured = Some(cache);
        }
    }

    /// Publishes the airport lookup table.
    ///
    /// The original builds the table from the cached dataset and publishes
    /// it in `/efbx/airports`. The seam exists for the tests and for ports
    /// that manage the dataset themselves.
    pub fn set_airport_lookup(&self, items: Vec<AirportLookupItem>) {
        self.airports.publish(items);
        // The original writes the flight that had already ended into the
        // logbook of the account when the airports of the account are known.
        self.finalize_pending_flight();
    }

    /// Names the stream that the loaded shell was built for.
    ///
    /// The original downloads the startup page of the account and names the
    /// stream it used. The port serves the installed page and names the
    /// stream that the account is entitled to.
    pub fn set_loaded_shell_stream(&self, stream: Option<&str>) {
        if let Ok(mut configured) = self.loaded_shell_stream.write() {
            *configured = stream
                .map(str::trim)
                .filter(|stream| !stream.is_empty())
                .map(str::to_owned);
        }
    }

    /// Names the version of the installed efbX application.
    ///
    /// The original reports the version of its own executable in
    /// `/efbx/version`, so the frontend can tell the pilot that the
    /// installed shell is outdated.
    pub fn set_installed_version(&self, version: Option<&str>) {
        if let Ok(mut configured) = self.installed_version.write() {
            *configured = version
                .map(str::trim)
                .filter(|version| !version.is_empty())
                .map(str::to_owned);
        }
    }

    /// Loads the airport lookup in the background.
    ///
    /// The original downloads the airport dataset when the cache is missing
    /// or when it belongs to an older AIRAC cycle.
    pub fn start_airport_load(&self) {
        let Some(cache) = self
            .airport_cache
            .read()
            .ok()
            .and_then(|cache| cache.clone())
        else {
            return;
        };

        let store = Arc::clone(&self.airports);
        let logbook = Arc::clone(&self.logbook);
        let app_data = self.app_data.clone();
        let disembarkation = Arc::clone(&self.disembarkation);
        let pending_flight = Arc::clone(&self.pending_flight);
        std::thread::spawn(move || match load_airport_lookup(&cache) {
            Ok(items) => {
                info!(count = items.len(), "The airport lookup is ready");
                store.publish(items);
                // The original writes the flight that had already ended into
                // the logbook of the account when the airports of the account
                // are known.
                finalize_pending_flight(
                    &logbook,
                    &app_data,
                    &store,
                    &disembarkation,
                    &pending_flight,
                );
            }
            Err(error) => {
                error!(%error, "The airport lookup could not be loaded");
            }
        });
    }

    /// Publishes the runway dataset.
    ///
    /// The original builds the dataset from the cached file and publishes it
    /// in `/efbx/runways`. The seam exists for the tests and for ports that
    /// manage the dataset themselves.
    pub fn set_runway_dataset(&self, rows: Vec<Runway>) {
        let mut rows = rows;
        let changed = runways::apply_runway_overrides(&mut rows);
        let json = runways::write_runway_json(&rows, !changed);
        self.runways.publish(runways::RunwayDataset { rows, json });
    }

    /// Selects the cache of the runway dataset.
    ///
    /// The original keeps the runway dataset of OurAirports below
    /// `%APPDATA%\efbX\cache`.
    pub fn set_runway_cache(&self, cache: RunwayCache) {
        if let Ok(mut configured) = self.runway_cache.write() {
            *configured = Some(cache);
        }
    }

    /// Loads the runway dataset in the background.
    ///
    /// The original downloads the runway dataset when the cache is missing
    /// or when it belongs to an older AIRAC cycle.
    pub fn start_runway_load(&self) {
        let Some(cache) = self
            .runway_cache
            .read()
            .ok()
            .and_then(|cache| cache.clone())
        else {
            return;
        };

        let store = Arc::clone(&self.runways);
        std::thread::spawn(move || match load_runway_dataset(&cache) {
            Ok(dataset) => {
                info!(count = dataset.rows.len(), "The runway dataset is ready");
                store.publish(dataset);
            }
            Err(error) => {
                error!(%error, "The runway dataset could not be loaded");
            }
        });
    }

    /// Waits until the airport lookup is ready.
    ///
    /// The original waits for the airport data before it shows the frontend,
    /// because the frontend refuses to start without the airport list.
    pub fn wait_for_airport_data(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if self.airports.snapshot().is_some() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        self.airports.snapshot().is_some()
    }

    /// Selects the original `%APPDATA%\efbX` directory.
    ///
    /// The directory holds the shared settings file, the privacy consent and
    /// the private application data of every account. The settings file is
    /// repaired immediately, exactly like the original connector does when
    /// it starts.
    pub fn set_app_data_root(&self, root: Option<std::path::PathBuf>) {
        self.app_data.set_root(root.clone());
        self.app_store.set_root(root.clone());
        if let Some(root) = root {
            settings_file::SettingsFile::ensure_healthy_on_startup(&root.join("Settings.json"));
            // The original keeps the answers of the airports of the runways
            // below the cache of the account.
            self.intersections
                .set_cache_directory(root.join("cache").join("intersections"));
            // The original keeps the last transmission of vPilot below the
            // cache of the account.
            self.vpilot_capture
                .set_cache_directory(root.join(vpilot_capture::audio_cache_folder()));
            // The original keeps the packs of the airspaces below the cache of
            // the account.
            self.airspaces
                .set_cache(Some(airspaces::AirspaceCache::in_app_data(&root)));
            // The original downloads the packs of the airspaces in the
            // background when it starts.
            self.airspaces.start_refresh();
        }
        // The original reads the flight of the pilot from its recovery file
        // when it starts, so that the flight survives a crash of the
        // connector.
        self.restore_tracked_flight();
        // The original reads the flight that the presence keeps from its own
        // file when it starts, so that the presence of the pilot still names
        // the flight that ended.
        self.restore_retained_presence();
    }

    /// Reads the flight that the presence of the pilot keeps from its file.
    ///
    /// The original keeps the flight that ended in
    /// `Flights/last_presence_flight_state.json`, so that the presence of the
    /// pilot still names the flight while the pilot does not fly.
    fn restore_retained_presence(&self) {
        let Some(folder) = self.app_data.flights_folder() else {
            return;
        };
        let Some(flight) = presence::read_state(&folder) else {
            return;
        };
        self.flight_tracker.restore_retained_presence(flight);
    }

    /// Reads the flight of the pilot from its recovery file.
    ///
    /// The original writes a flight that had already ended into the logbook of
    /// the account and it follows the flight that was still running.
    fn restore_tracked_flight(&self) {
        let Some(folder) = self.app_data.flights_folder() else {
            return;
        };
        let Some(flight) = flight_recovery::read_state(&folder) else {
            return;
        };
        if flight.status.eq_ignore_ascii_case("completed") {
            // The original writes the flight that had already ended into the
            // logbook of the account when it starts. The entry of the logbook
            // names the airports of the flight, so the flight waits for the
            // lookup of the airports.
            if let Ok(mut pending) = self.pending_flight.lock() {
                *pending = Some(flight);
            }
            self.finalize_pending_flight();
            return;
        }
        self.flight_tracker.restore(flight);
    }

    /// Writes the flight that ended while the connector was not running into
    /// the logbook of the account.
    ///
    /// The original writes the flight when the connector starts, but it keeps
    /// the flight when the logbook does not accept it and it writes it again
    /// later.
    fn finalize_pending_flight(&self) {
        finalize_pending_flight(
            &self.logbook,
            &self.app_data,
            &self.airports,
            &self.disembarkation,
            &self.pending_flight,
        );
    }

    /// Publishes the installation-bound device identity of this session.
    pub fn set_device_identity(&self, identity: &str) {
        if let Ok(mut configured) = self.device_identity.write() {
            *configured = Some(identity.trim().to_ascii_lowercase());
        }
    }

    /// Replaces the authenticated installed-app catalogue. The catalogue
    /// determines which disk-backed application HTML documents receive an
    /// application-scoped API token.
    pub fn set_app_catalogue(&self, entries: &[AppCatalogueEntry]) {
        self.app_catalogue.replace(entries);
    }

    /// Removes the authenticated installed-app catalogue.
    pub fn clear_app_catalogue(&self) {
        self.app_catalogue.clear();
    }

    /// Selects the root containing the original per-account `Users`
    /// directories. VATSIM OAuth credentials and the credentials of the
    /// connection of Navigraph are stored below this root.
    pub fn set_oauth_user_data_root(&self, root: Option<std::path::PathBuf>) {
        self.oauth.set_user_data_root(root.clone());
        self.navigraph.set_users_root(root);
    }

    /// Installs the Base64-encoded AES key returned by the authenticated
    /// efbX session. Existing decoded archives are discarded when the key
    /// changes.
    pub fn set_archive_key_base64(&self, encoded_key: &str) -> Result<(), ArchiveKeyError> {
        self.archives.set_key_base64(encoded_key)
    }

    /// Removes the authenticated archive key and discards decoded archives.
    pub fn clear_archive_key(&self) {
        self.archives.clear_key();
    }

    /// Selects the endpoints of the efbX backend.
    ///
    /// The original asks the backend for the catalogue of the application
    /// store and for the summary of the billing account. The endpoints
    /// default to the servers of efbX.
    pub fn set_cloud_endpoints(
        &self,
        app_store_url: Option<String>,
        billing_summary_url: Option<String>,
    ) {
        self.cloud.set_app_store_url(app_store_url);
        self.cloud.set_billing_summary_url(billing_summary_url);
    }

    /// Selects the address of the service that drives the payments.
    ///
    /// The original asks the backend for the revision of the billing, for the
    /// portal of the payment method, for the transaction of the payment and
    /// for the preview of the upgrade of the account. The address defaults to
    /// the server of efbX.
    pub fn set_billing_api_origin(&self, url: Option<String>) {
        self.cloud.set_billing_api_url(url);
    }

    /// Selects the address of the service of the presence.
    ///
    /// The original publishes the presence of the pilot in a WebSocket to the
    /// service of efbX. The address is configurable, because the services of
    /// efbX are to be replaced.
    pub fn set_presence_url(&self, url: Option<String>) {
        self.presence.set_url(url);
    }

    /// Selects the addresses of the services of Discord.
    ///
    /// The original relays the routes of the link of Discord to the backend of
    /// efbX and it sends the screenshots of the pilot to the service that
    /// holds them. The addresses are configurable, because the services of
    /// efbX are to be replaced.
    pub fn set_discord_origins(&self, origin: Option<String>, screenshots: Option<String>) {
        self.discord.set_origin(origin);
        self.discord.set_screenshots_origin(screenshots);
    }

    /// Selects the address of the service that links the account of Raven.
    ///
    /// The original asks the backend of efbX for the link of the account of
    /// Raven. The address is configurable, because the services of efbX are
    /// to be replaced.
    pub fn set_raven_origin(&self, origin: Option<String>) {
        self.raven.set_origin(origin);
    }

    /// Selects the addresses of the service of VATSIM.
    ///
    /// The original asks the service of VATSIM for the token and for the
    /// profile of the pilot. The addresses are configurable, so that a test
    /// may answer them without the network.
    pub fn set_vatsim_endpoints(&self, token_url: Option<String>, user_url: Option<String>) {
        self.oauth.set_endpoints(token_url, user_url);
    }

    /// Selects the addresses of the services of the developers of efbX.
    ///
    /// The original asks the backend of efbX for the key of the developer and
    /// for the approval of a developer, and it asks the service of the data
    /// for the pages of the developers. The addresses are configurable, because
    /// the services of efbX are to be replaced.
    pub fn set_developer_origins(&self, developer: Option<String>, dev_data: Option<String>) {
        self.cloud.set_developer_url(developer);
        self.cloud.set_dev_data_url(dev_data);
    }

    /// Selects the address of the service of the account of the pilot.
    ///
    /// The original asks the backend of efbX to keep the name and the picture
    /// of the account. The address is configurable, because the services of
    /// efbX are to be replaced.
    pub fn set_user_profile_origin(&self, origin: Option<String>) {
        self.user_profile.set_origin(origin);
    }

    /// Selects the address of the service of the pictures of the aircraft.
    ///
    /// The original asks the backend of efbX for the picture of the aircraft
    /// of the flight of the pilot. The address is configurable, because the
    /// services of efbX are to be replaced.
    pub fn set_aircraft_image_origin(&self, origin: Option<String>) {
        self.aircraft_images.set_url(origin);
    }

    /// Selects the addresses of the services of the game of the bird that
    /// flies.
    ///
    /// The original asks the backend of efbX for the table of the scores and
    /// for the storage of the score. The addresses are configurable, because
    /// the services of efbX are to be replaced.
    pub fn set_flappybird_origins(&self, leaderboard: Option<String>, score: Option<String>) {
        self.flappybird.set_leaderboard_origin(leaderboard);
        self.flappybird.set_score_origin(score);
    }

    /// Selects the address of the service of the forecast of the wind.
    ///
    /// The original asks Open-Meteo for the forecast of the wind of the legs of
    /// the flight. The address is configurable, because the services of efbX
    /// are to be replaced.
    pub fn set_open_meteo_origin(&self, origin: Option<String>) {
        self.winds.set_origin(origin);
    }

    /// Selects the address of the backend of efbX.
    ///
    /// The original asks many services of efbX, and every one of them has an
    /// address of its own. The method replaces the address of every service
    /// of efbX at once, so that the client app switches to another backend
    /// with one address and without touching the routes.
    ///
    /// The path of every address stays the same, so that the routes of the
    /// backend answer the same paths as the services of efbX. The services
    /// that do not belong to efbX, like SimBrief and Open-Meteo, keep their
    /// own addresses.
    ///
    /// A missing address restores the addresses of the services of efbX.
    pub fn set_efbx_origin(&self, origin: Option<String>) {
        let origin = origin
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());

        // The address of the backend replaces the address of every service of
        // efbX and keeps the path of the service, so that the routes of the
        // backend answer the same paths as the services of efbX. The
        // environment may name the address of a single service, and that
        // address wins over the address of the backend.
        let select = |variable: &str, default: &str| -> Option<String> {
            match std::env::var(variable) {
                Ok(value) if value.trim().is_empty() => None,
                Ok(value) => Some(value),
                Err(_) => match &origin {
                    Some(origin) => vendor::rewrite(default, origin),
                    None => Some(default.to_owned()),
                },
            }
        };

        self.app_repository
            .set_repository_origin(select(vendor::REPOSITORY_VARIABLE, vendor::REPOSITORY));
        self.app_repository
            .set_records_origin(select(vendor::RECORDS_VARIABLE, vendor::RECORDS));
        self.app_repository
            .set_order_origin(select(vendor::ORDER_VARIABLE, vendor::ORDER));
        self.origin_proxy
            .set_charts_origin(select(vendor::CHARTS_VARIABLE, vendor::CHARTS));
        self.origin_proxy
            .set_tiles_origin(select(vendor::TILES_VARIABLE, vendor::TILES));
        self.origin_proxy
            .set_weather_origin(select(vendor::WEATHER_VARIABLE, vendor::WEATHER));
        self.origin_proxy.set_weather_tiles_origin(select(
            vendor::WEATHER_TILES_VARIABLE,
            vendor::WEATHER_TILES,
        ));
        self.origin_proxy
            .set_social_origin(select(vendor::SOCIAL_VARIABLE, vendor::SOCIAL));
        self.discord
            .set_origin(select(vendor::DISCORD_VARIABLE, vendor::DISCORD));
        self.discord.set_screenshots_origin(select(
            vendor::DISCORD_SCREENSHOTS_VARIABLE,
            vendor::DISCORD_SCREENSHOTS,
        ));
        self.raven
            .set_origin(select(vendor::RAVEN_VARIABLE, vendor::RAVEN));
        self.navigraph
            .set_origin(select(vendor::NAVIGRAPH_VARIABLE, vendor::NAVIGRAPH));
        self.vatsim_history.set_origin(select(
            vendor::VATSIM_HISTORY_VARIABLE,
            vendor::VATSIM_HISTORY,
        ));
        self.cloud
            .set_app_store_url(select(vendor::APP_STORE_VARIABLE, vendor::APP_STORE));
        self.cloud
            .set_billing_summary_url(select(vendor::BILLING_VARIABLE, vendor::BILLING));
        self.cloud
            .set_billing_api_url(select(vendor::BILLING_API_VARIABLE, vendor::BILLING_API));
        self.cloud
            .set_developer_url(select(vendor::DEVELOPER_VARIABLE, vendor::DEVELOPER));
        self.cloud
            .set_dev_data_url(select(vendor::DEV_DATA_VARIABLE, vendor::DEV_DATA));
        self.airline_logo
            .set_url(select(vendor::AIRLINE_LOGO_VARIABLE, vendor::AIRLINE_LOGO));
        self.flappybird
            .set_leaderboard_origin(select(vendor::FLAPPYBIRD_VARIABLE, vendor::FLAPPYBIRD));
        self.flappybird.set_score_origin(select(
            vendor::FLAPPYBIRD_SCORE_VARIABLE,
            vendor::FLAPPYBIRD_SCORE,
        ));
        self.aircraft_images.set_url(select(
            vendor::AIRCRAFT_IMAGE_VARIABLE,
            vendor::AIRCRAFT_IMAGE,
        ));
        self.user_profile
            .set_origin(select(vendor::USER_PROFILE_VARIABLE, vendor::USER_PROFILE));
        self.windy.set_origins(
            select(vendor::WINDY_TICKET_VARIABLE, vendor::WINDY_TICKET),
            select(
                vendor::WINDY_APPLICATION_VARIABLE,
                vendor::WINDY_APPLICATION,
            ),
        );
        self.flight_connections.set_origin(select(
            vendor::FLIGHT_CONNECTIONS_VARIABLE,
            vendor::FLIGHT_CONNECTIONS,
        ));
        self.mobile_qr.set_portal(select(
            vendor::ACCOUNT_PORTAL_VARIABLE,
            vendor::ACCOUNT_PORTAL,
        ));
        self.airspaces
            .set_tiles_origin(select(vendor::TILES_VARIABLE, vendor::TILES));
        self.set_session_origins(
            select(vendor::VALIDATE_VARIABLE, vendor::VALIDATE),
            select(vendor::REFRESH_VARIABLE, vendor::REFRESH),
            select(vendor::APP_STREAM_VARIABLE, vendor::APP_STREAM),
            select(vendor::APP_CATALOGUE_VARIABLE, vendor::APP_CATALOGUE),
        );
    }

    /// Selects the addresses of the session of the account.
    ///
    /// The original reads the session of the account from the backend of efbX
    /// and it writes it back to it. The addresses are configurable, because
    /// the services of efbX are to be replaced.
    fn set_session_origins(
        &self,
        validate: Option<String>,
        refresh: Option<String>,
        app_stream: Option<String>,
        app_catalogue: Option<String>,
    ) {
        let Ok(service) = self.session_service.write() else {
            return;
        };
        let Some(service) = service.as_ref() else {
            return;
        };
        service.set_addresses(validate, refresh, app_stream, app_catalogue);
    }

    /// Selects the addresses of the service of the map of the wind of efbX.
    ///
    /// The original asks the backend of efbX for a ticket of the map of the
    /// wind and it sends the pilot to the map of the wind of efbX. The
    /// addresses are configurable, because the services of efbX are to be
    /// replaced.
    pub fn set_windy_origins(&self, ticket: Option<String>, application: Option<String>) {
        self.windy.set_origins(ticket, application);
    }

    /// Selects the address of the service of the connections of the flights.
    ///
    /// The original asks the backend of efbX for the flights that connect with
    /// the flight of the pilot. The address is configurable, because the
    /// services of efbX are to be replaced.
    pub fn set_flight_connections_origin(&self, origin: Option<String>) {
        self.flight_connections.set_origin(origin);
    }

    /// Selects the endpoints of the services of the weather.
    ///
    /// The original relays the ATIS of VATSIM, the daylight of a place and
    /// the ATIS of the FAA to the frontend. The endpoints default to the
    /// public services of the weather.
    pub fn set_weather_endpoints(
        &self,
        vatsim_atis_url: Option<String>,
        daylight_url: Option<String>,
        faa_atis_url: Option<String>,
    ) {
        self.weather.set_vatsim_atis_url(vatsim_atis_url);
        self.weather.set_daylight_url(daylight_url);
        self.weather.set_faa_atis_url(faa_atis_url);
    }

    /// Selects the metadata of the tiles of the map.
    ///
    /// The original reads the geometry of the taxiways of an airport from the
    /// tiles of OpenFreeMap. The seam exists for the tests.
    pub fn set_intersection_metadata_url(&self, url: &str) {
        self.intersections.set_metadata_url(url);
    }

    /// Selects the database of the WF2024 application.
    ///
    /// The original reads the database out of the folder `Data` of its
    /// installation. The path is configurable so that the tests can point the
    /// routes at a database of their own.
    pub fn set_wf2024_asset_path(&self, path: Option<std::path::PathBuf>) {
        self.wf2024.set_asset_path(path);
    }

    /// Selects the address of the service of JetLog.
    ///
    /// The original asks the service of JetLog for an aircraft that the
    /// register of the installation does not know. The address is
    /// configurable so that the tests can point the route at a mock service.
    pub fn set_jetlog_url(&self, url: Option<String>) {
        self.wf2024.set_jetlog_url(url);
    }

    /// Selects the address of the service that holds the history of VATSIM.
    ///
    /// The original asks the service of efbX for the history of VATSIM. The
    /// address is configurable so that the tests may point the routes at a
    /// mock service and so that the service may be replaced.
    pub fn set_vatsim_history_origin(&self, origin: Option<String>) {
        self.vatsim_history.set_origin(origin);
    }

    /// Selects the address of the service that connects Navigraph.
    ///
    /// The original asks the service of efbX for the connection of the device
    /// and for the renewal of the token. The address is configurable so that
    /// the tests may point the routes at a mock service and so that the
    /// service may be replaced. A missing address disables the routes of the
    /// connection.
    pub fn set_navigraph_origin(&self, origin: Option<String>) {
        self.navigraph.set_origin(origin);
    }

    /// Selects the address of the service that holds the charts of the
    /// account.
    ///
    /// The original asks the backend of efbX for the charts of the account.
    /// The address is configurable so that the tests may point the route at a
    /// mock service and so that the backend may be replaced. A missing address
    /// answers the failure of the original, as if the service could not be
    /// reached.
    pub fn set_charts_origin(&self, origin: Option<String>) {
        self.origin_proxy.set_charts_origin(origin);
    }

    /// Selects the address of the service that holds the archives of the tiles
    /// of the map.
    ///
    /// The original asks the service of the tiles of efbX for the archives.
    /// The address is configurable so that the tests may point the route at a
    /// mock service and so that the service may be replaced. A missing address
    /// answers the failure of the original, as if the service could not be
    /// reached.
    pub fn set_tiles_origin(&self, origin: Option<String>) {
        self.origin_proxy.set_tiles_origin(origin.clone());
        // The original downloads the packs of the airspaces from the same
        // service that holds the archives of the tiles.
        self.airspaces.set_tiles_origin(origin);
    }

    /// Selects the address of the service that holds the tiles of the
    /// significant weather.
    ///
    /// The original asks SimBrief for the tiles of the significant weather.
    /// The address is configurable so that the tests may point the route at a
    /// mock service and so that the service may be replaced. A missing address
    /// answers the failure of the original, as if the service could not be
    /// reached.
    pub fn set_sigwx_origin(&self, origin: Option<String>) {
        self.origin_proxy.set_sigwx_origin(origin);
    }

    /// Selects the address of the service that holds the weather of the
    /// airports.
    ///
    /// The original asks the service of the weather of efbX for the weather of
    /// the airports. The address is configurable so that the tests may point
    /// the route at a mock service and so that the service may be replaced. A
    /// missing address answers the failure of the original, as if the service
    /// could not be reached.
    pub fn set_weather_origin(&self, origin: Option<String>) {
        self.origin_proxy.set_weather_origin(origin);
    }

    /// Selects the address of the service that holds the tiles of the rain.
    ///
    /// The original asks the backend of efbX for the tiles of the rain. The
    /// address is configurable so that the tests may point the route at a mock
    /// service and so that the backend may be replaced. A missing address
    /// answers the failure of the original, as if the service could not be
    /// reached.
    pub fn set_weather_tiles_origin(&self, origin: Option<String>) {
        self.origin_proxy.set_weather_tiles_origin(origin);
    }

    /// Selects the address of the service of the social network of efbX.
    ///
    /// The original asks the backend of efbX for the share of a screenshot
    /// with the friends of the pilot. The address is configurable so that the
    /// tests may point the route at a mock service and so that the backend
    /// may be replaced. A missing address refuses the share, as if the
    /// service could not be reached.
    pub fn set_social_origin(&self, origin: Option<String>) {
        self.origin_proxy.set_social_origin(origin);
    }

    /// Selects the address of the service of the logos of the airlines.
    ///
    /// The original asks the backend of efbX for the logo of an airline. The
    /// address is configurable so that the tests may point the route at a mock
    /// service and so that the backend may be replaced. A missing address
    /// answers the failure of the original, as if the service could not be
    /// reached.
    pub fn set_airline_logo_url(&self, url: Option<String>) {
        self.airline_logo.set_url(url);
    }

    /// Selects the address of the portal of the account.
    ///
    /// The original asks the portal of the account for the code of the
    /// application of the mobile phone. The address is configurable so that the
    /// tests may point the route at a mock service and so that the portal may
    /// be replaced. A missing address refuses the code.
    pub fn set_mobile_qr_portal(&self, portal: Option<String>) {
        self.mobile_qr.set_portal(portal);
    }

    /// Names the stream of the repository of the applications.
    ///
    /// The original resolves the stream once and keeps it until the device
    /// identity of the installation changes. The port publishes the stream
    /// that the session of the account names, and it accepts the stream as a
    /// hint, so that the tests may point the routes of the application store
    /// at a mock service.
    pub fn set_app_stream(&self, stream: Option<String>) {
        self.app_store.set_stream(stream);
    }

    /// Selects the address of the repository of the packages of the
    /// applications.
    ///
    /// The original downloads the package of an application from the
    /// repository of efbX. The address is configurable so that the tests may
    /// point the route at a mock service and so that the repository may be
    /// replaced. A missing address disables the download of the packages.
    pub fn set_app_repository_origin(&self, origin: Option<String>) {
        self.app_repository.set_repository_origin(origin);
    }

    /// Selects the address of the service that keeps the records of the
    /// installations.
    ///
    /// The original writes the record of an installation and the record of a
    /// removal to the backend of efbX and reads the stream of the
    /// installation from it. The address is configurable so that the tests may
    /// point the routes at a mock service and so that the backend may be
    /// replaced. A missing address disables the records.
    pub fn set_app_records_origin(&self, origin: Option<String>) {
        self.app_repository.set_records_origin(origin);
    }

    /// Selects the address of the service that keeps the order of the
    /// applications.
    ///
    /// The original writes the order of the applications to the web service of
    /// efbX. The address is configurable so that the tests may point the route
    /// at a mock service and so that the service may be replaced. A missing
    /// address keeps the order on the disk of the account.
    pub fn set_app_order_origin(&self, origin: Option<String>) {
        self.app_repository.set_order_origin(origin);
    }

    /// The access token of the social routes of the original.
    ///
    /// The original prefers the access token of the verified session.
    fn social_access_token(&self) -> Option<String> {
        self.session
            .read()
            .ok()
            .and_then(|session| {
                session
                    .as_ref()
                    .map(|session| session.access_token.trim().to_owned())
            })
            .filter(|token| !token.is_empty())
    }

    /// Ensures that the local login page exists.
    ///
    /// The original writes a small fallback page when `index_login.html` is
    /// missing, so the shell always has a page to show when signing in is
    /// unavailable.
    pub async fn ensure_login_page(&self, root: &std::path::Path) {
        let _ = frontend_bootstrap::ensure_login_page(root).await;
    }

    /// Downloads and saves the startup page of the account.
    ///
    /// When the account is signed in, the page of the stream of the account
    /// is saved to `index.html`. Otherwise the invalid page is saved to
    /// `index_login.html`.
    pub async fn download_index_page(
        &self,
        root: &std::path::Path,
        stream: Option<&str>,
        is_valid: bool,
    ) {
        let _ = frontend_bootstrap::download_index_page(root, stream, is_valid).await;
    }

    /// Ensures that the base application folders of the frontend tree exist.
    ///
    /// The original refetches the base application folders of the installed
    /// `efbFiles` tree when they are missing. The port downloads every
    /// required folder that is absent from the tree from the repository of
    /// efbX. A failure to download one folder does not stop the refetch of
    /// the remaining folders.
    pub async fn ensure_base_apps(&self, root: &std::path::Path, stream: &str) {
        let Some(token) = self.social_access_token() else {
            tracing::warn!(
                "The base applications cannot be refetched because no access token is available"
            );
            return;
        };
        let missing = frontend_bootstrap::missing_required_folders(root);
        if missing.is_empty() {
            return;
        }
        for folder in missing {
            let folder_for_log = folder.clone();
            if let Err(error) = self
                .app_repository
                .download_package(
                    &folder,
                    &folder,
                    root,
                    stream,
                    &token,
                    &move |percent, stage| {
                        tracing::info!(folder = %folder_for_log, percent, stage, "refetching base application");
                    },
                )
                .await
            {
                tracing::warn!(folder = %folder, %error, "failed to refetch a base application");
            }
        }
    }

    /// Selects the folder of the cache of the history of VATSIM.
    ///
    /// The original keeps the cache in the folder `cache` of the account. The
    /// folder is configurable so that the tests may keep the cache of their
    /// own.
    pub fn set_vatsim_history_directory(&self, directory: std::path::PathBuf) {
        self.vatsim_history.set_directory(directory);
    }

    /// Selects the registration of efbX in the start of Windows.
    ///
    /// The original writes the registration into the registry of the current
    /// user. The seam exists so that the tests do not change the registration
    /// of the machine of the pilot.
    pub fn set_windows_startup(&self, startup: Arc<dyn local_preferences::WindowsStartup>) {
        self.local_preferences.set_windows_startup(startup);
    }

    /// Selects the dialog that asks the pilot for a folder.
    ///
    /// The original opens the dialog of the file system in the window of the
    /// connector. The shell of the port provides the dialog.
    pub fn set_path_picker(&self, picker: Arc<dyn local_preferences::PathPicker>) {
        self.local_preferences.set_path_picker(picker);
    }

    /// Selects the executable that the start of Windows launches.
    ///
    /// The original registers its launcher. The port registers the
    /// executable of the shell until the launcher of the port is packaged.
    pub fn set_startup_executable(&self, executable: Option<std::path::PathBuf>) {
        self.local_preferences.set_startup_executable(executable);
    }

    /// Selects the address of the GraphQL service of the Fenix aircraft.
    ///
    /// The original talks to the service that the simulator of the Fenix
    /// aircraft runs on the loopback interface. The address is configurable
    /// so that the tests can point the routes at a mock service.
    pub fn set_fenix_graphql_url(&self, url: Option<String>) {
        if let Some(client) = self.fenix.as_ref() {
            client.set_graphql_url(url);
        }
    }

    /// Publishes the hidden electronic flight bag of the Fenix aircraft.
    ///
    /// The original opens the electronic flight bag of the Fenix aircraft in
    /// a hidden window of WebView2 when it imports a plan of SimBrief. The
    /// window of the platform is the default, and the tests replace it with
    /// a double.
    pub fn set_fenix_efb_importer(&self, importer: Option<Arc<dyn FenixEfbImporter>>) {
        self.fenix_efb.set(importer);
    }

    /// Selects the address of the service that writes the fuel of the FS
    /// Labs aircraft.
    ///
    /// The original talks to the service that the simulator of the FS Labs
    /// aircraft runs on the loopback interface. The address is configurable
    /// so that the tests can point the routes at a mock service.
    pub fn set_fslabs_set_fuel_url(&self, url: Option<String>) {
        if let Some(client) = self.fslabs.as_ref() {
            client.set_url(url);
        }
    }

    /// Publishes the callsign of the flight plan of the operator.
    ///
    /// The original names the background of the airline of the callsign when
    /// the account follows the airline.
    pub fn set_simbrief_callsign(&self, callsign: &str) {
        if let Ok(mut configured) = self.simbrief_callsign.write() {
            *configured = callsign.trim().to_ascii_uppercase();
        }
    }

    /// Publishes the identifier of the plan of SimBrief that the connector
    /// holds.
    ///
    /// The original keeps the plan of SimBrief in a static field and fills
    /// it when it imports the plan into the electronic flight bag of the
    /// Fenix aircraft. The route of the planned fuel refuses a plan that is
    /// not the plan that the connector holds.
    pub fn set_simbrief_request_id(&self, request_id: &str) {
        if let Ok(mut configured) = self.simbrief_request_id.write() {
            *configured = request_id.trim().to_owned();
        }
    }

    /// Selects the address of the service of SimBrief.
    ///
    /// The original downloads the plan of the pilot from the public service
    /// of SimBrief. The address is configurable so that the tests can point
    /// the routes at a mock service.
    pub fn set_simbrief_fetcher_url(&self, url: Option<String>) {
        self.simbrief_client.set_url(url);
    }

    /// Signals the Axum server to stop accepting new connections and waits for
    /// the server thread to finish its graceful shutdown.
    pub fn shutdown(&mut self) {
        // The original writes the flight of the pilot into its recovery file
        // when it stops.
        self.flush_tracked_flight();
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }

        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                error!("OpenEFB server thread panicked during shutdown");
            }
        }
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.vpilot_capture.stop_monitor();
        // The original stops the client of the presence when the connector
        // shuts down.
        self.presence.stop();
        self.shutdown();
    }
}

/// The failures that can occur while applying an account session.
#[derive(Debug)]
pub enum SessionApplyError {
    Account(ApiAccountError),
    Archive(ArchiveKeyError),
}

impl std::fmt::Display for SessionApplyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionApplyError::Account(error) => write!(formatter, "{error}"),
            SessionApplyError::Archive(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for SessionApplyError {}

pub fn spawn_server(config: ServerConfig) -> Result<ServerHandle, std::io::Error> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let listener = runtime.block_on(tokio::net::TcpListener::bind(config.bind_addr))?;
    let local_addr = listener.local_addr()?;
    // Configure the archive store before wrapping it in an Arc, because some
    // setters need mutable access.
    let app_data = frontend_api::AppDataPaths::default();
    let mut archives = app_archive::AppArchiveStore::new(config.frontend_root.clone());
    // The original reads the key of the encrypted application archives from
    // the answer of the validation of the session. The environment may name
    // the key, so that the client app reads the archives that are already
    // installed before the account is signed in.
    if let Some(key) = std::env::var("EFBX_AES_KEY")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    {
        match archives.set_key_base64(&key) {
            Ok(()) => {
                info!("the key of the encrypted application archives came from the environment")
            }
            Err(error) => {
                warn!(%error, "the key of the encrypted application archives of the environment was refused")
            }
        }
    }
    // The original serves frontend static assets and encrypted application
    // archives from its own backend. The environment may name that backend,
    // so that the server can run without a local `efbFiles` tree: it fetches
    // missing assets and archives from the original backend, decrypts them,
    // and serves them back.
    if let Some(origin) = config.remote_frontend_origin.clone() {
        archives.set_remote_origin(Some(origin.clone()));
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("the HTTP client of the remote asset proxy");
        archives.set_remote_client(client);
        info!("remote frontend asset proxy enabled for {origin}");
    }
    if let Some(root) = app_data.root() {
        let cache_dir = root.join("cache").join("assets");
        archives.set_cache_dir(cache_dir);
    }
    let archives = Arc::new(archives);
    let api_access = Arc::new(connector_api::ConnectorApiAccess::new()?);
    let app_catalogue = Arc::new(app_catalogue::AppCatalogue::default());
    let oauth = Arc::new(
        oauth::OAuthService::new(OAuthConfig::default())
            .map_err(|error| std::io::Error::other(error.to_string()))?,
    );
    let device_identity = Arc::new(std::sync::RwLock::new(None));
    let session_authenticated = Arc::new(AtomicBool::new(false));
    let sim_data = Arc::new(frontend_api::SimDataStore::default());
    let sim_state = Arc::new(sim_state::SimStateStore::default());
    // The original downloads the airport list of OurAirports, so the port
    // keeps the same lookup table for the tracker of the flight.
    let airports = Arc::new(airports::AirportStore::default());
    // The original follows the flight of the pilot in the static
    // `FlightTracker`, so the port keeps the tracker in the state of the
    // server.
    let flight_tracker = Arc::new(flight_tracker::FlightTracker::new(Arc::clone(&airports)));
    // The original keeps the offer of the disembarkation of an arrival in a
    // static field, so the port keeps it in the state of the server.
    let disembarkation = Arc::new(disembarkation::Disembarkation::new());
    let account_status = Arc::new(std::sync::RwLock::new(sim_state::AccountStatus::default()));
    let nav_packs = Arc::new(nav_pack::default_store(config.frontend_root.clone()));
    // The original keeps the lifecycle of the connector in the process, so it
    // exists even before the native session was opened. The diagnostics
    // routes report it.
    let simulator_lifecycle = Arc::new(openefb_simconnect::lifecycle::Lifecycle::new());
    let simulator = sim_bridge::SimulatorControl::new(Arc::clone(&simulator_lifecycle));
    let command_slot = simulator.command_slot();
    let simulator_control = Arc::new(std::sync::RwLock::new(Some(simulator)));
    // The original always owns the lifecycle of the connector, so the
    // routes can always ask it to write to the simulator.
    let aircraft_ops = aircraft_ops::AircraftOpsSlot::new();
    aircraft_ops.set(Arc::new(aircraft_ops::SimulatorAircraftOps::new(
        Arc::clone(&sim_state),
        command_slot,
    )));
    let aircraft_profiles = Arc::new(std::sync::RwLock::new(None));
    let installed_aircraft = Arc::new(installed_aircraft::InstalledAircraftStore::new(
        settings_file_path(),
    ));
    // The original scans the packages of scenery with the same scan that
    // finds the aircraft, so the port keeps a cache of its own.
    let installed_scenery = Arc::new(scenery::InstalledSceneryStore::new(settings_file_path()));
    let verified_session = Arc::new(verified_session::VerifiedSessionStore::default());
    // The original writes the flight of the pilot into the logbook of the
    // account, so the connector and the routes share the same logbook.
    let logbook = Arc::new(logbook::LogbookStore::default());
    let airport_cache = Arc::new(std::sync::RwLock::new(None));
    let runways = Arc::new(runways::RunwayStore::default());
    let runway_cache = Arc::new(std::sync::RwLock::new(None));
    let intersections = Arc::new(runway_intersections::IntersectionService::new());
    // The original downloads the airspaces of five countries as packs of
    // GeoJSON and keeps them in an encrypted cache.
    let airspaces = Arc::new(airspaces::AirspaceService::new());
    airspaces.set_runtime(runtime.handle().clone());
    let navigraph = Arc::new(navigraph::NavigraphStore::new());
    // The original downloads the packages of the applications from the
    // repository of efbX and writes the records of the installations to its
    // backend.
    let app_repository = Arc::new(app_repository::AppRepository::new());
    // The original keeps the order of the applications and the journal of the
    // onboarding on the disk of the account.
    let app_store = Arc::new(app_store::AppStore::default());
    let loaded_shell_stream = Arc::new(std::sync::RwLock::new(None));
    let installed_version = Arc::new(std::sync::RwLock::new(None));
    let session = Arc::new(std::sync::RwLock::new(None));
    let session_service = Arc::new(std::sync::RwLock::new(None));
    let gsx = Arc::new(gsx::GsxService::new());
    // The original writes the flags of the automation of GSX through the
    // session of the simulator before it sends a command to GSX.
    gsx.set_aircraft_ops(aircraft_ops.clone());
    // The original reads the speed of the aircraft and the state of the
    // parking brake when it publishes the progress of the departure.
    gsx.set_sim_state(Arc::clone(&sim_state));
    let cloud = Arc::new(
        cloud_api::CloudService::new().map_err(|error| std::io::Error::other(error.to_string()))?,
    );
    let weather = Arc::new(
        weather::WeatherService::new().map_err(|error| std::io::Error::other(error.to_string()))?,
    );
    let simbrief_callsign = Arc::new(std::sync::RwLock::new(String::new()));
    let simbrief_request_id = Arc::new(std::sync::RwLock::new(String::new()));
    let simbrief_cache = Arc::new(simbrief::SimBriefCache::default());
    let simbrief_client = Arc::new(simbrief::SimBriefClient::new());
    let fenix = Arc::new(fenix::FenixClient::new());
    // The original opens the electronic flight bag of the Fenix aircraft in
    // a hidden window of WebView2 when it imports a plan of SimBrief.
    let fenix_efb = fenix_efb::FenixEfbSlot::default();
    fenix_efb.set(fenix_efb::platform_importer());
    let fslabs = Arc::new(fslabs::FslabsClient::new());
    // The original reads the database of the WF2024 application out of the
    // folder of its installation.
    let wf2024 = Arc::new(wf2024::Wf2024Store::new(Some(wf2024::asset_path(
        config.frontend_root.as_deref(),
    ))));
    // The original keeps the history of VATSIM in the cache of the account.
    let vatsim_history = Arc::new(vatsim_history::VatsimHistoryCache::new(
        vatsim_history::VatsimHistoryCache::default_directory(),
    ));
    // The original registers efbX in the start of Windows and asks the
    // window of the connector for a folder.
    let local_preferences = local_preferences::LocalPreferences::default();
    // The original relays the services of efbX and of its partners. Their
    // addresses are configurable, because the services of efbX are to be
    // replaced.
    let origin_proxy = Arc::new(origin_proxy::OriginProxy::new());
    // The connector and the window of efbX live in different threads, so the
    // commands of the window travel through a shared object.
    let gui = Arc::new(gui_control::GuiControl::new());
    // The capture of the transmissions of vPilot, the service of the logos
    // of the airlines and the service of the code of the application of the
    // mobile phone live for the lifetime of the connector.
    let vpilot_capture = Arc::new(vpilot_capture::VpilotCapture::default());
    let airline_logo = Arc::new(
        airline_logo::AirlineLogoService::new()
            .map_err(|error| std::io::Error::other(error.to_string()))?,
    );
    let mobile_qr = Arc::new(
        mobile_app::MobileQrService::new()
            .map_err(|error| std::io::Error::other(error.to_string()))?,
    );
    // The original publishes the presence of the pilot in a WebSocket to the
    // service of efbX, so the port keeps a client of its own.
    let presence = Arc::new(presence::PresenceService::new());
    let presence_signal = presence.signal();
    // The original relays the routes of the link of Discord to the backend of
    // efbX, so the port keeps a client of its own.
    let discord = Arc::new(discord::DiscordService::new());
    // The original asks the backend of efbX for the link of the account of
    // Raven, so the port keeps a client of its own.
    let raven = Arc::new(raven::RavenService::new());
    // The original keeps the pictures of the aircraft in a cache of its own.
    let aircraft_images = Arc::new(
        images::AircraftImageService::new()
            .map_err(|error| std::io::Error::other(error.to_string()))?,
    );
    // The original asks the backend of efbX for the name and the picture of
    // the account, and it asks the backend for the table of the scores of the
    // game of the bird that flies.
    let user_profile = Arc::new(identity::UserProfileService::new());
    let flappybird = Arc::new(flappybird::FlappybirdService::new());
    // The original reads the table of the minimum usable altitudes from the
    // archive of the route manual, and it keeps the cells in memory.
    let grid_mora = Arc::new(grid_mora::GridMoraStore::new());
    // The original asks Open-Meteo for the forecast of the wind of the legs.
    let winds = Arc::new(winds::WindForecastService::new());
    // The original draws the key of the picker of the files when the
    // connector starts and it writes the key into the script of the
    // frontend.
    let file_picker = Arc::new(
        file_picker::FilePickerService::new()
            .map_err(|error| std::io::Error::other(error.to_string()))?,
    );
    // The original keeps the registration of the live activity of the flight
    // in the program.
    let live_activity = Arc::new(live_activity::LiveActivityService::new());
    // The original asks the backend of efbX for a ticket of the map of the
    // wind and it asks the backend for the connections of the flights.
    let windy = Arc::new(windy::WindyService::new());
    let flight_connections = Arc::new(flight_connections::FlightConnectionsService::new());
    // The original asks for an immediate update of the presence when the
    // flight starts, when the plan changes and when the identity of the
    // pilot changes.
    flight_tracker.set_presence_signal(presence_signal.clone());
    api_access.set_picker_key(file_picker.key().to_owned());
    // The original publishes the identity of the installation to the portal
    // of the account as soon as it starts, so that the portal binds the
    // account to the installation before the account is signed in.
    if let Ok(identity) =
        device_identity::DeviceIdentityStore::new(account_session::default_device_identity_path())
            .resolve(None)
    {
        if let Ok(mut configured) = device_identity.write() {
            *configured = Some(identity.identity().to_owned());
        }
    }
    let state = AppState {
        app_name: config.app_name,
        app_version: config.app_version,
        local_origin: format!("http://localhost:{CONNECTOR_PORT}"),
        frontend_root: config.frontend_root,
        archives: Arc::clone(&archives),
        api_access: Arc::clone(&api_access),
        app_catalogue: Arc::clone(&app_catalogue),
        app_repository: Arc::clone(&app_repository),
        app_store: Arc::clone(&app_store),
        oauth: Arc::clone(&oauth),
        app_data: app_data.clone(),
        device_identity: Arc::clone(&device_identity),
        session_authenticated: Arc::clone(&session_authenticated),
        sim_data,
        sim_state: Arc::clone(&sim_state),
        flight_tracker: Arc::clone(&flight_tracker),
        account_status: Arc::clone(&account_status),
        nav_packs: Arc::clone(&nav_packs),
        simulator_control: Arc::clone(&simulator_control),
        aircraft_ops: aircraft_ops.clone(),
        aircraft_profiles: Arc::clone(&aircraft_profiles),
        installed_aircraft: Arc::clone(&installed_aircraft),
        verified_session: Arc::clone(&verified_session),
        airports: Arc::clone(&airports),
        runways: Arc::clone(&runways),
        airspaces: Arc::clone(&airspaces),
        intersections: Arc::clone(&intersections),
        navigraph: Arc::clone(&navigraph),
        loaded_shell_stream: Arc::clone(&loaded_shell_stream),
        installed_version: Arc::clone(&installed_version),
        session: Arc::clone(&session),
        session_service: Arc::clone(&session_service),
        simbrief_cache: Arc::clone(&simbrief_cache),
        simbrief_client: Arc::clone(&simbrief_client),
        fenix: Some(Arc::clone(&fenix)),
        fenix_efb: fenix_efb.clone(),
        fenix_simbrief_gate: Arc::new(tokio::sync::Mutex::new(())),
        fslabs: Some(Arc::clone(&fslabs)),
        gsx: Arc::clone(&gsx),
        gsx_fuel_job: Arc::new(gsx::FuelJobStore::new()),
        gsx_timeout_health: Arc::new(gsx::TimeoutHealth::new()),
        gsx_restart_gate: Arc::new(tokio::sync::Mutex::new(())),
        gsx_turnaround: Arc::new(gsx::Turnaround::new()),
        ebrief_turnaround: Arc::new(ebrief::TurnaroundStatus::new()),
        disembarkation: Arc::clone(&disembarkation),
        cloud: Arc::clone(&cloud),
        weather: Arc::clone(&weather),
        backgrounds: Arc::new(backgrounds::BackgroundSync::default()),
        settings_events: settings_events::SettingsEvents::default(),
        simbrief_callsign: Arc::clone(&simbrief_callsign),
        simbrief_request_id: Arc::clone(&simbrief_request_id),
        vpilot: Arc::new(vpilot::VpilotBridge::default()),
        logbook: Arc::clone(&logbook),
        visited_countries: Arc::new(visited_countries::VisitedCountriesStore::default()),
        import_progress: Arc::new(volanta_import::ImportProgressStore::default()),
        install_state: Arc::new(std::sync::RwLock::new(installer::InstallState::default())),
        fueling_active: Arc::new(AtomicBool::new(false)),
        fueling_status: Arc::new(simdata::FuelingStatusStore::default()),
        busy_doors: Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())),
        pending_equipment: Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())),
        pmdg_cdu_busy: Arc::new(std::sync::Mutex::new(false)),
        pmdg_broadcast: Arc::new(pmdg_broadcast::PmdgBroadcastStore::default()),
        manual_door_commands: Arc::new(AtomicI64::new(0)),
        wf2024: Arc::clone(&wf2024),
        vatsim_history: Arc::clone(&vatsim_history),
        local_preferences: local_preferences.clone(),
        origin_proxy: Arc::clone(&origin_proxy),
        gui: Arc::clone(&gui),
        usage: Arc::new(analytics::Usage::default()),
        airline_logo: Arc::clone(&airline_logo),
        vpilot_capture: Arc::clone(&vpilot_capture),
        mobile_qr: Arc::clone(&mobile_qr),
        fir_lookup: Arc::new(fir_lookup::FirLookup::default()),
        session_id: generate_session_id(),
        presence_signal: presence_signal.clone(),
        discord: Arc::clone(&discord),
        raven: Arc::clone(&raven),
        aircraft_images: Arc::clone(&aircraft_images),
        user_profile: Arc::clone(&user_profile),
        flappybird: Arc::clone(&flappybird),
        installed_scenery: Arc::clone(&installed_scenery),
        grid_mora: Arc::clone(&grid_mora),
        winds: Arc::clone(&winds),
        file_picker: Arc::clone(&file_picker),
        live_activity: Arc::clone(&live_activity),
        windy: Arc::clone(&windy),
        flight_connections: Arc::clone(&flight_connections),
    };
    // The original publishes the state of the pilot every minute, so the port
    // builds the snapshot of the presence from the state of the connector.
    {
        let snapshot_state = state.clone();
        presence.set_provider(Arc::new(move || snapshot_state.presence_snapshot()));
    }
    let app = router(state, Arc::clone(&api_access));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();

    // The original starts the monitor of the capture of vPilot when the
    // connector starts.
    vpilot_capture.start_monitor();

    // The original starts the client of the presence when the server of the
    // connector starts.
    presence.start(&runtime);

    let thread = std::thread::Builder::new()
        .name("openefb-server".to_owned())
        .spawn(move || {
            let result = runtime.block_on(async move {
                axum::serve(
                    listener,
                    app.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                    info!("OpenEFB server received shutdown signal");
                })
                .await
            });

            if let Err(error) = result {
                error!(%error, "OpenEFB server stopped with an error");
            }
        })?;

    Ok(ServerHandle {
        local_addr,
        shutdown: Some(shutdown_tx),
        thread: Some(thread),
        archives,
        api_access,
        app_catalogue,
        app_repository,
        app_store,
        oauth,
        app_data,
        device_identity,
        session_authenticated,
        sim_state,
        flight_tracker,
        disembarkation: Arc::clone(&disembarkation),
        account_status,
        nav_packs,
        simulator: None,
        simulator_lifecycle,
        simulator_control,
        aircraft_ops,
        aircraft_profiles,
        installed_aircraft,
        verified_session,
        airports,
        airport_cache,
        runways,
        runway_cache,
        airspaces: Arc::clone(&airspaces),
        intersections,
        navigraph,
        loaded_shell_stream,
        installed_version,
        session,
        session_service,
        gsx,
        cloud,
        weather,
        simbrief_callsign,
        simbrief_request_id,
        simbrief_client,
        fenix: Some(Arc::clone(&fenix)),
        fenix_efb,
        fslabs: Some(Arc::clone(&fslabs)),
        wf2024: Arc::clone(&wf2024),
        vatsim_history: Arc::clone(&vatsim_history),
        local_preferences: local_preferences.clone(),
        origin_proxy: Arc::clone(&origin_proxy),
        gui: Arc::clone(&gui),
        vpilot_capture: Arc::clone(&vpilot_capture),
        airline_logo: Arc::clone(&airline_logo),
        mobile_qr: Arc::clone(&mobile_qr),
        logbook: Arc::clone(&logbook),
        pending_flight: Arc::new(std::sync::Mutex::new(None)),
        presence: Arc::clone(&presence),
        discord: Arc::clone(&discord),
        raven: Arc::clone(&raven),
        aircraft_images: Arc::clone(&aircraft_images),
        user_profile: Arc::clone(&user_profile),
        flappybird: Arc::clone(&flappybird),
        installed_scenery: Arc::clone(&installed_scenery),
        grid_mora: Arc::clone(&grid_mora),
        winds: Arc::clone(&winds),
        live_activity: Arc::clone(&live_activity),
        windy: Arc::clone(&windy),
        flight_connections: Arc::clone(&flight_connections),
    })
}

/// Writes the change of the flight that the presence keeps into its file.
///
/// The original writes the file of the presence when the flight that ended is
/// kept and it removes the file when a new flight starts.
fn apply_presence_change(
    flight_tracker: &flight_tracker::FlightTracker,
    app_data: &frontend_api::AppDataPaths,
) {
    let Some(folder) = app_data.flights_folder() else {
        return;
    };
    match flight_tracker.take_presence_change() {
        Some(flight_tracker::PresenceChange::Retained(flight)) => {
            if let Err(error) = presence::write_state(&folder, &flight) {
                tracing::warn!(%error, "the flight of the presence could not be written");
            }
        }
        Some(flight_tracker::PresenceChange::Cleared) => presence::delete_state(&folder),
        None => {}
    }
}

/// Writes the flight that ended while the connector was not running into the
/// logbook of the account.
///
/// The original writes the flight when the connector starts, but it keeps the
/// flight when the logbook does not accept it and it writes it again later.
/// The entry of the logbook names the airports of the flight, so the flight
/// waits for the lookup of the airports.
fn finalize_pending_flight(
    logbook: &logbook::LogbookStore,
    app_data: &frontend_api::AppDataPaths,
    airports: &airports::AirportStore,
    disembarkation: &disembarkation::Disembarkation,
    pending_flight: &std::sync::Mutex<Option<flight_tracker::TrackedFlight>>,
) {
    let Some(folder) = app_data.flights_folder() else {
        return;
    };
    let Some(flight) = pending_flight
        .lock()
        .ok()
        .and_then(|mut pending| pending.take())
    else {
        return;
    };
    if airports.snapshot().is_none() {
        keep_pending_flight(pending_flight, flight);
        return;
    }
    let outcome =
        tracked_logbook::append_flight_of_the_account(logbook, app_data, airports, &flight);
    match outcome {
        tracked_logbook::AppendOutcome::Appended => {
            // The original removes the recovery files when the flight of the
            // pilot is in the logbook of the account.
            flight_recovery::delete_state(&folder);
            let aircraft = flight.aircraft_title.clone().unwrap_or_default();
            disembarkation.offer(&flight.id, flight.break_reason.as_deref(), &aircraft);
        }
        tracked_logbook::AppendOutcome::Present => {
            flight_recovery::delete_state(&folder);
        }
        tracked_logbook::AppendOutcome::Failed => {
            keep_pending_flight(pending_flight, flight);
        }
    }
}

/// Keeps the flight that ended for a later write into the logbook.
fn keep_pending_flight(
    pending_flight: &std::sync::Mutex<Option<flight_tracker::TrackedFlight>>,
    flight: flight_tracker::TrackedFlight,
) {
    if let Ok(mut pending) = pending_flight.lock() {
        *pending = Some(flight);
    }
}

/// The identifier of the session of the connector.
///
/// The original builds the identifier from the moment of the start and six
/// random bytes, and keeps it for the whole run of the connector.
fn generate_session_id() -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default();
    let mut bytes = [0_u8; 6];
    if getrandom::fill(&mut bytes).is_err() {
        // The original never fails, because the system always has random
        // bytes. The port falls back to the moment of the start, so that the
        // identifier stays unique enough for the frontend.
        return format!("{millis}-{:012x}", millis & 0xffff_ffff_ffff);
    }
    let random = bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("{millis}-{random}")
}

fn router(state: AppState, api_access: Arc<connector_api::ConnectorApiAccess>) -> Router {
    Router::new()
        .route("/openefb/health", get(health))
        .route("/openefb/status", get(status))
        .fallback(dispatch)
        .layer(middleware::from_fn(connector_http::preflight))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&api_access),
            connector_api::guard,
        ))
        // The original serves the page of the subscription before it checks
        // the access of the API, so the middleware of the page runs before
        // the check of the access.
        .layer(middleware::from_fn_with_state(
            state.clone(),
            premium_required::guard,
        ))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&api_access),
            connector_http::cors,
        ))
        .with_state(state)
}

/// Dispatches a request the way the original connector does.
///
/// The original connector is a raw `HttpListener` that dispatches on
/// `context.Request.Url.LocalPath.ToLower()`, so every API route matches
/// without regard to case.
///
/// It also sends `POST` requests through a dedicated switch. A `POST` to a
/// path that the original does not know is reported as an unknown endpoint
/// instead of being served from the frontend tree.
async fn dispatch(
    State(state): State<AppState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    request: Request,
) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_ascii_lowercase();
    let headers = request.headers().clone();

    match path.as_str() {
        "/oauth/login" => oauth::login(State(state)).await,
        "/oauth/callback" => oauth::callback(State(state), request.uri().clone()).await,
        "/oauth/close" => oauth::close().await,
        "/auth" => vatsim::sign_in(State(state), method, request).await,
        "/oauth/vatsim/validate" => vatsim::validate(State(state), method, request).await,
        "/oauth/vatsim/refresh" => vatsim::refresh(State(state), method, request).await,
        "/efbx/vatsim/disconnect" => vatsim::disconnect(State(state), method).await,
        "/efbx/auth/session" => session_api::verified_session(State(state), method).await,
        "/efbx/airports" | "/efbx/airports/" => {
            airports_api::airport_list(State(state), method).await
        }
        "/efbx/airports/nearest" => {
            airports_api::nearest_airport(State(state), method, request.uri().query()).await
        }
        "/efbx/settings/get" => frontend_api::settings_get(State(state), method).await,
        "/efbx/settings/store" => frontend_api::settings_store(State(state), method, request).await,
        "/efbx/scratchpad" => local_preferences::scratchpad(State(state), method, request).await,
        "/efbx/privacy" => local_preferences::privacy(State(state), method, headers, request).await,
        "/efbx/settings/windows-startup" => {
            local_preferences::windows_startup(State(state), method, connect_info, request).await
        }
        "/efbx/settings/backups" => {
            local_preferences::backup_settings(State(state), method, request).await
        }
        "/efbx/admin/path/exists" => {
            local_preferences::path_exists(State(state), method, request).await
        }
        "/efbx/admin/folderpicker" => {
            local_preferences::folder_picker(State(state), method, request).await
        }
        "/efbx/admin/ipv4" | "/efbx/admin/localips" => {
            admin_api::local_ipv4(State(state), method).await
        }
        "/efbx/admin/sessionid" => admin_api::session_id(State(state), method).await,
        "/efbx/admin/killgui" => admin_api::kill_gui(State(state), method).await,
        "/efbx/admin/shutdown" => admin_api::shutdown(State(state), method).await,
        "/efbx/developer/key" => developer::key(State(state), method, request).await,
        "/efbx/admin/data" => {
            let remote = connect_info.as_ref().map(|extension| extension.0.ip());
            developer::data_page(State(state), method, request, remote).await
        }
        "/efbx/admin/billing-action" => {
            let remote = connect_info.as_ref().map(|extension| extension.0.ip());
            developer::billing_action(State(state), method, request, remote).await
        }
        "/efbx/admin/developer-action" => {
            let remote = connect_info.as_ref().map(|extension| extension.0.ip());
            developer::developer_action(State(state), method, request, remote).await
        }
        "/efbx/user/logout" => admin_api::logout(State(state), method).await,
        "/efbx/auth/retry" => admin_api::auth_retry(State(state), method).await,
        "/efbx/settings/createuser" => admin_api::create_user(State(state), method, request).await,
        "/efbx/image/get" => admin_api::image_get(State(state), method).await,
        "/efbx/settings/profileimage" => {
            identity::profile_image(State(state), method, request).await
        }
        "/efbx/settings/username" => identity::username(State(state), method, request).await,
        "/efbx/image/upload" => images::upload(State(state), method, request).await,
        "/efbx/aircraft/image" => images::aircraft_image(State(state), method, request).await,
        "/efbx/flappybird/leaderboard" => {
            flappybird::leaderboard(State(state), method, request).await
        }
        "/efbx/flappybird/storescore" => {
            flappybird::store_score(State(state), method, request).await
        }
        "/efbx/lido/waypoints" => lido::waypoints(State(state), method).await,
        "/efbx/lido/waypoints/status" => lido::waypoints_status(State(state), method).await,
        "/efbx/lido/navaids" => lido::navaids(State(state), method).await,
        "/efbx/lido/navaids/status" => lido::navaids_status(State(state), method).await,
        "/efbx/windy/embed" => windy::embed(State(state), method, headers, request).await,
        "/efbx/flight/connections" => {
            flight_connections::connections(State(state), method, request).await
        }
        "/efbx/navigation/magnetictrack" => {
            magnetic_track::magnetic_track(State(state), method, request).await
        }
        "/efbx/navigation/winds" => winds::forecast(State(state), method, request).await,
        "/efbx/routemanual/grid-mora" => grid_mora::viewport(State(state), method, request).await,
        "/efbx/desktop/upload-picker" => {
            file_picker::upload_picker(State(state), method, connect_info, headers).await
        }
        "/efbx/liveactivity/register" => {
            live_activity::register(State(state), method, request).await
        }
        "/efbx/dev/flights/taxi-in" => {
            let remote = connect_info.as_ref().map(|extension| extension.0.ip());
            development::taxi_in(State(state), method, remote).await
        }
        "/efbx/diagnostics/memory" => diagnostics::memory(State(state), method).await,
        "/efbx/analytics/app-active" => {
            analytics::app_active(State(state), method, headers, request).await
        }
        "/efbx/airlines/logo" => airline_logo::logo(State(state), method, request).await,
        "/efbx/audio/vpilot-capture/status" => {
            vpilot_capture::capture_status(State(state), method).await
        }
        "/efbx/audio/vpilot-capture/restart" => {
            vpilot_capture::capture_restart(State(state), method).await
        }
        "/efbx/audio/last-transmission" => {
            vpilot_capture::last_transmission(State(state), method, request).await
        }
        "/efbx/mobile-app/qr" => mobile_app::qr(State(state), method, request).await,
        "/efbx/fir/lookup" => fir_lookup::lookup(State(state), method, request).await,
        "/efbx/discord/status" | "/efbx/discord/screenshot-destinations" => {
            discord::link_get(State(state), method, request).await
        }
        "/efbx/discord/open" | "/efbx/discord/connect" | "/efbx/discord/disconnect" => {
            discord::link_post(State(state), method, request).await
        }
        "/efbx/discord/post-screenshot"
        | "/efbx/discord/post-to-server"
        | "/efbx/discord/post-to-destinations" => {
            discord::screenshot_post(State(state), method, request).await
        }
        "/efbx/raven/settings" | "/efbx/raven/embed" => {
            let remote = connect_info.as_ref().map(|extension| extension.0.ip());
            let local = connect_info.as_ref().map(|extension| extension.0.ip());
            raven::action(State(state), method, request, remote, local).await
        }
        "/efbx/social/friends"
        | "/efbx/social/requests"
        | "/efbx/social/blocked"
        | "/efbx/social/privacy"
        | "/efbx/social/summary"
        | "/efbx/social/realtime-token"
        | "/efbx/social/presence"
        | "/efbx/social/presence-track"
        | "/efbx/social/search"
        | "/efbx/social/shared-screenshots"
        | "/efbx/social/own-screenshot-shares"
        | "/efbx/social/shared-screenshot-url"
        | "/efbx/social/request"
        | "/efbx/social/respond"
        | "/efbx/social/remove"
        | "/efbx/social/block"
        | "/efbx/social/unblock"
        | "/efbx/social/revoke-screenshot" => {
            // The route of the privacy of the pilot accepts a reading and a
            // change, so the method decides the answer of the connector.
            if method == Method::POST {
                social_api::post(State(state), method, request).await
            } else {
                social_api::get(State(state), method, request).await
            }
        }
        "/efbx/flights/current/restart-from-simbrief" => {
            simbrief_restart::restart_from_simbrief(State(state), method, request).await
        }
        "/efbx/settings/apps" => frontend_api::app_catalogue(State(state), method).await,
        "/efbx/settings/appids" => frontend_api::app_ids(State(state), method).await,
        "/efbx/settings/user" => frontend_api::sync_user_apps(State(state), method, request).await,
        "/efbx/settings/events" => settings_events::settings_events(State(state), method).await,
        "/efbx/apps/catalogue" => cloud_api::app_catalogue(State(state), method).await,
        "/efbx/billing/summary" => cloud_api::billing_summary(State(state), method).await,
        "/efbx/billing/revision" => billing::revision(State(state), method).await,
        "/efbx/billing/payment-method-portal" => {
            billing::payment_method_portal(State(state), method, request).await
        }
        "/efbx/billing/checkout" => billing::checkout(State(state), method, request).await,
        "/efbx/billing/upgrade-preview" => {
            billing::upgrade_preview(State(state), method, request).await
        }
        "/efbx/billing/refresh-apps" => billing::refresh_apps(State(state), method).await,
        "/efbx/backgrounds/state" => background_state(State(state), method).await,
        "/efbx/vpilot/message" => vpilot::message(State(state), request, connect_info).await,
        "/efbx/vpilot/messages" => {
            vpilot::messages(State(state), method, request.uri().query()).await
        }
        "/efbx/vpilot/status" => vpilot::status(State(state), method).await,
        "/efbx/vpilot/events" => vpilot::events(State(state), method).await,
        "/efbx/flights/current" => {
            flight_tracker::current_flight(State(state), method, request).await
        }
        "/efbx/flights/current/track" => {
            flight_tracker::current_flight_track(State(state), method, request).await
        }
        "/efbx/flights/logbook" => logbook::logbook(State(state), method).await,
        "/efbx/flights/logbook/revision" => logbook::revision(State(state), method).await,
        "/efbx/flights/logbook/countries" => {
            visited_countries::countries(State(state), method, headers, request.uri().query()).await
        }
        "/efbx/flights/logbook/countries/map" => {
            visited_countries::countries_map(State(state), method, headers, request.uri().query())
                .await
        }
        "/efbx/flights/logbook/import/status" => logbook::import_status(State(state), method).await,
        "/efbx/flights/logbook/import/volanta" => {
            volanta_import::import(State(state), method, headers, request).await
        }
        "/efbx/flights/logbook/import/volanta/analyze" => {
            volanta_import::analyze(State(state), method, request).await
        }
        "/efbx/flights/logbook/delete" => logbook::delete(State(state), method, request).await,
        "/efbx/flights/logbook/repair" => {
            logbook_repair::repair(State(state), method, headers, request).await
        }
        "/efbx/flights/updatelogbook" => logbook::update(State(state), method, request).await,
        "/efbx/manuals/get" => manuals::tree(State(state), method).await,
        "/efbx/manuals/render" => {
            manuals::render(State(state), method, request.uri().query()).await
        }
        "/efbx/manuals/upload" => manuals::upload(State(state), method, request).await,
        "/efbx/manuals/createfolder" => manuals::create_folder(State(state), method, request).await,
        "/efbx/manuals/rename" => manuals::rename(State(state), method, request).await,
        "/efbx/manuals/delete" => manuals::delete(State(state), method, request).await,
        "/efbx/manuals/move" => manuals::move_document(State(state), method, request).await,
        "/efbx/charts/pdf-geometry" => charts::pdf_geometry(method, request).await,
        "/efbx/charts/theme" => charts::theme(State(state), method, headers, request).await,
        "/efbx/charts" => origin_proxy::charts(State(state), method, request).await,
        "/efbx/weather/vatsim-atis" => weather::vatsim_atis(State(state), method).await,
        "/efbx/weather/metar" => origin_proxy::metar(State(state), method, request).await,
        "/efbx/runways" | "/efbx/runways/" => {
            runways_api::runways(State(state), method, request.uri().query()).await
        }
        "/efbx/runways/intersections" => {
            runways_api::intersections(State(state), method, request.uri().query()).await
        }
        "/efbx/airspaces"
        | "/efbx/airspaces/"
        | "/efbx/airspaces/list"
        | "/efbx/airspaces/status" => airspaces::list(State(state), method).await,
        "/efbx/airspaces/query" => airspaces::query(State(state), method, request).await,
        "/efbx/navigraph/session" => navigraph::session(State(state), method).await,
        "/efbx/navigraph/auth" => navigraph::auth(State(state), method, request).await,
        "/efbx/navigraph/refresh" => navigraph::refresh(State(state), method, request).await,
        "/efbx/navigraph/disconnect" => navigraph::disconnect(State(state), method).await,
        "/efbx/simbrief" | "/efbx/simbrief/json" => simbrief::plan(State(state), method).await,
        "/efbx/simbrief/xml" => simbrief::xml(State(state), method).await,
        "/efbx/simbrief/request-id" => simbrief::request_id(State(state), method).await,
        "/efbx/simbrief/refresh" => simbrief::refresh(State(state), method, request).await,
        "/efbx/fenix/simbrief/apply" | "/efbx/fenix/simbrief/import" => {
            fenix_simbrief::import(State(state), method, headers).await
        }
        "/efbx/screenshots/get" => {
            screenshots::catalogue(State(state), method, request.uri().query()).await
        }
        "/efbx/screenshots/render" => {
            screenshots::render(State(state), method, request.uri().query()).await
        }
        "/efbx/screenshots/take" => screenshots::take(State(state), method).await,
        "/efbx/screenshots/save" => screenshots::save(State(state), method, request).await,
        "/efbx/screenshots/delete" => screenshots::delete(State(state), method, request).await,
        "/efbx/screenshots/share" => screenshots::share(State(state), method, request).await,
        "/efbx/turnaround/status" => ebrief::turnaround_status(State(state), method).await,
        "/efbx/turnaround/action" => ebrief::turnaround_action(State(state), method, request).await,
        "/efbx/disembarkation/status" => disembarkation::status(State(state), method).await,
        "/efbx/disembarkation/start" => disembarkation::start(State(state), method, request).await,
        "/efbx/disembarkation/complete" => {
            disembarkation::complete(State(state), method, request).await
        }
        "/efbx/disembarkation/secure-aircraft" => {
            disembarkation::secure_aircraft(State(state), method, request).await
        }
        "/efbx/msfs/jetway" => {
            if method == Method::POST {
                ebrief::native_jetway_post(State(state), method, request).await
            } else {
                ebrief::native_jetway_get(State(state), method).await
            }
        }
        "/efbx/wf2024/aircraft" => wf2024::aircraft_lookup(State(state), method, request).await,
        _ if path.starts_with("/efbx/wf2024/vatsim-history/") => {
            vatsim_history::history(State(state), method, request).await
        }
        "/efbx/weather/daylight" => {
            weather::daylight(State(state), method, request.uri().query()).await
        }
        "/efbx/weather/faa-atis" => {
            weather::faa_atis(State(state), method, request.uri().query()).await
        }
        "/efbx/launcher" => launcher::launch(State(state), method, request).await,
        "/efbx/admin/msfslauncher" => launcher::msfs_launcher(State(state), method).await,
        "/efbx/launchpad/scan" => {
            launcher::launchpad_scan(State(state), method, headers, connect_info).await
        }
        "/efbx/launchpad/config" => {
            if method == Method::POST {
                launcher::launchpad_config_post(
                    State(state),
                    method,
                    headers,
                    connect_info,
                    request,
                )
                .await
            } else {
                launcher::launchpad_config_get(State(state), method, headers, connect_info).await
            }
        }
        "/efbx/apps/install/status" => installer::install_status(State(state), method).await,
        "/efbx/apps/install/bin" => {
            installer::install_bin(State(state), method, request.uri().query()).await
        }
        "/efbx/apps/install" => installer::install_app(State(state), method, request, false).await,
        "/efbx/apps/onboarding/install" => {
            installer::install_app(State(state), method, request, true).await
        }
        "/efbx/apps/onboarding/commit" => {
            app_routes::onboarding_commit(State(state), method, request).await
        }
        "/efbx/apps/reorder" | "/efbx/apps/draft-order" => {
            app_routes::reorder_apps(State(state), method, request).await
        }
        "/efbx/apps/retire-routemanual-lite" => {
            app_routes::retire_route_manual_lite(State(state), method, request).await
        }
        "/efbx/apps/stream" => installer::apps_stream(State(state), method).await,
        "/efbx/apps/uninstall" => installer::uninstall_app(State(state), method, request).await,
        "/efbx/admin/installstream" => {
            if method == Method::POST {
                installer::install_stream_post(State(state), method, request).await
            } else {
                installer::install_stream_get(State(state), method, request.uri().query()).await
            }
        }
        "/efbx/version" => version_api::version(State(state), method).await,
        "/efbx/simdata/getdata" => frontend_api::sim_data_get(State(state), method).await,
        "/efbx/simdata/storedata" => {
            frontend_api::sim_data_store(State(state), method, request).await
        }
        "/efbx/simdata" => sim_api::sim_data(State(state), method).await,
        "/efbx/simdata/getfuel" => simdata::get_fuel(State(state), method).await,
        "/efbx/simdata/setfuel" => simdata::set_fuel(State(state), method, request).await,
        "/efbx/simdata/fuelingstatus" => simdata::fueling_status(State(state), method).await,
        "/efbx/simdata/fuelingplan" => simdata::fueling_plan(State(state), method, request).await,
        "/efbx/simdata/cancelfueling" => simdata::cancel_fueling(State(state), method).await,
        "/efbx/simdata/resetuplift" => simdata::reset_uplift(State(state), method).await,
        "/efbx/simdata/finalloadsheet" => simdata::final_loadsheet(State(state), method).await,
        "/simdata/status" => sim_api::sim_status(State(state), method).await,
        "/efbx/simconnect/health" => sim_diagnostics::health(State(state), method).await,
        "/efbx/simconnect/reconnect" => {
            sim_diagnostics::reconnect(
                State(state),
                method,
                request.headers().clone(),
                connect_info,
            )
            .await
        }
        "/efbx/admin/macent" => frontend_api::device_identity(State(state), method).await,
        "/efbx/private-store" => frontend_api::private_store(State(state), method, request).await,
        "/efbx/fuel/set" => fuel_api::fuel_set(State(state), method, request).await,
        "/efbx/fuel/check-order" => fuel_api::fuel_check_order(State(state), method, request).await,
        "/efbx/fuel/reset-aircraft" => {
            fuel_api::reset_aircraft(State(state), method, request).await
        }
        "/ini/setfuel" => aircraft_adapters::ini_set_fuel(State(state), method, request).await,
        "/tfdi/md11/setfuel" => {
            aircraft_adapters::tfdi_md11_set_fuel(State(state), method, request).await
        }
        "/efbx/fenix/fuel/capacity" => {
            aircraft_adapters::fenix_fuel_capacity(State(state), method).await
        }
        "/efbx/fenix/fuel/planned" => {
            aircraft_adapters::fenix_planned_fuel(State(state), method, headers, request).await
        }
        "/efbx/setpayload" => payload_api::payload_set(State(state), method, request).await,
        "/efbx/doors/set" => door_api::manual_door_set(State(state), method, request).await,
        "/efbx/doors/equipment/release" => {
            door_api::pmdg_external_equipment_release(State(state), method, request).await
        }
        "/efbx/doors/fenix/state" => door_api::fenix_door_states(State(state), method).await,
        "/efbx/ground-equipment/gpu" => {
            door_api::profile_gpu_set(State(state), method, request).await
        }
        "/efbx/gsx/v2/state" => gsx::api::gsx_state(State(state)).await,
        "/efbx/gsx/v2/departure-equipment" => gsx::api::gsx_departure_equipment(State(state)).await,
        "/efbx/gsx/v2/command" => gsx::api::gsx_command(State(state), method, request).await,
        "/efbx/gsx/v2/menu" => gsx::api::gsx_menu(State(state), method, request).await,
        "/efbx/gsx/v2/menu/pick" => gsx::api::gsx_menu_pick(State(state), method, request).await,
        "/efbx/gsx/v2/refuel" => gsx::api::gsx_refuel(State(state), method).await,
        "/efbx/gsx/setmessageverbosity" => {
            gsx::api::gsx_set_message_verbosity(State(state), method, request.uri().clone()).await
        }
        "/efbx/gsx/fuel/order" => gsx::api::gsx_fuel_order(State(state), method, request).await,
        "/efbx/gsx/fuel/status" => gsx::api::gsx_fuel_status(State(state)).await,
        "/efbx/gsx/fuel/abort" => gsx::api::gsx_fuel_abort(State(state), method, request).await,
        "/efbx/gsx/order/cancel" => gsx::api::gsx_order_cancel(State(state), method, request).await,
        "/efbx/gsx/timeout-health" => gsx::api::gsx_timeout_health(State(state)).await,
        "/efbx/gsx/timeout-health/keep-waiting" => {
            gsx::api::gsx_timeout_health_keep_waiting(State(state), method, request).await
        }
        "/efbx/gsx/restart-couatl" => {
            gsx::api::gsx_restart_couatl(State(state), method, headers, connect_info).await
        }
        "/efbx/gsx/restart-couatl/" => {
            gsx::api::gsx_restart_couatl(State(state), method, headers, connect_info).await
        }
        "/efbx/gsx/stands" => gsx::api::gsx_stands(State(state)).await,
        "/efbx/gsx/stand-route-manual-offer" => {
            gsx::api::gsx_stand_route_manual_offer(State(state), method).await
        }
        "/efbx/gsx/fuel/operator-logo" => {
            gsx::api::gsx_fuel_operator_logo(State(state), method, request.uri().query()).await
        }
        "/efbx/gsx/v2/msfs-departure-handover" => {
            gsx::api::gsx_msfs_departure_handover(State(state), method).await
        }
        "/efbx/gsx/v2/self-manoeuvring-departure" => {
            gsx::api::gsx_self_manoeuvring_departure(State(state), method).await
        }
        "/gsx/setpax" => gsx::api::gsx_set_pax(State(state), method, request).await,
        "/aircraft/installed" => {
            installed_aircraft::installed(State(state), method, request.uri().query(), false).await
        }
        "/aircraft/installed/rescan" => {
            installed_aircraft::installed(State(state), method, request.uri().query(), true).await
        }
        "/scenery/installed" => scenery::installed(State(state), method, false).await,
        "/scenery/installed/rescan" => scenery::installed(State(state), method, true).await,
        _ if method == Method::POST => {
            if endpoint_policy::is_registered("POST", &path) {
                frontend_api::not_implemented_post_endpoint(&path)
            } else {
                frontend_api::unknown_post_endpoint(&path)
            }
        }
        "/efbx/navigation/search" => nav_api::navigation_search().await,
        _ if path.starts_with("/efbx/airspaces/") => {
            // The original serves the pack of the airspaces by its
            // identifier, so the name of the pack is the rest of the path.
            let pack_id = path.trim_start_matches("/efbx/airspaces/").to_owned();
            airspaces::pack(State(state), method, request, pack_id).await
        }
        _ if path.starts_with("/efbx/navdata/") => nav_api::nav_asset(State(state), request).await,
        _ if path.starts_with("/efbx/tiles/") => {
            origin_proxy::tiles(State(state), method, request).await
        }
        _ if path.starts_with("/efbx/sigwx/") => {
            origin_proxy::sigwx(State(state), method, request).await
        }
        _ if path.starts_with("/efbx/weather/precipitation/") => {
            origin_proxy::precipitation(State(state), method, request).await
        }
        _ if path.starts_with("/efbx/wf2024/data/") => {
            wf2024::data_resource(State(state), method, request).await
        }
        _ if path.starts_with("/efbx/premium-required/") => {
            // The original keeps the pictures of the page of the subscription
            // inside its assembly, and it answers an empty body when they are
            // not there.
            premium_required::missing_asset()
        }
        _ => static_files::serve_frontend(State(state), request).await,
    }
}

#[derive(Clone)]
struct AppState {
    app_name: &'static str,
    app_version: &'static str,
    local_origin: String,
    frontend_root: Option<std::path::PathBuf>,
    archives: Arc<app_archive::AppArchiveStore>,
    api_access: Arc<connector_api::ConnectorApiAccess>,
    app_catalogue: Arc<app_catalogue::AppCatalogue>,
    /// The repository of the packages of the application store.
    app_repository: Arc<app_repository::AppRepository>,
    /// The order of the applications and the journal of the onboarding.
    app_store: Arc<app_store::AppStore>,
    oauth: Arc<oauth::OAuthService>,
    app_data: frontend_api::AppDataPaths,
    device_identity: Arc<std::sync::RwLock<Option<String>>>,
    session_authenticated: Arc<AtomicBool>,
    sim_data: Arc<frontend_api::SimDataStore>,
    sim_state: Arc<sim_state::SimStateStore>,
    account_status: Arc<std::sync::RwLock<sim_state::AccountStatus>>,
    nav_packs: Arc<nav_pack::NavPackStore>,
    simulator_control: Arc<std::sync::RwLock<Option<sim_bridge::SimulatorControl>>>,
    aircraft_ops: aircraft_ops::AircraftOpsSlot,
    aircraft_profiles: Arc<std::sync::RwLock<Option<Arc<AircraftProfileCatalogue>>>>,
    installed_aircraft: Arc<installed_aircraft::InstalledAircraftStore>,
    verified_session: Arc<verified_session::VerifiedSessionStore>,
    airports: Arc<airports::AirportStore>,
    /// The runway dataset of the connector.
    runways: Arc<runways::RunwayStore>,
    /// The airspaces of the map of efbX.
    airspaces: Arc<airspaces::AirspaceService>,
    /// The service of the intersections of the runways.
    intersections: Arc<runway_intersections::IntersectionService>,
    /// The store of the credentials of the connection of Navigraph.
    navigraph: Arc<navigraph::NavigraphStore>,
    loaded_shell_stream: Arc<std::sync::RwLock<Option<String>>>,
    installed_version: Arc<std::sync::RwLock<Option<String>>>,
    session: Arc<std::sync::RwLock<Option<AuthenticatedSession>>>,
    session_service: Arc<std::sync::RwLock<Option<Arc<AccountSessionService>>>>,
    /// The client of the GraphQL service of the Fenix aircraft.
    fenix: Option<Arc<fenix::FenixClient>>,
    /// The hidden electronic flight bag of the Fenix aircraft.
    fenix_efb: fenix_efb::FenixEfbSlot,
    /// The gate that owns the import of the plan of SimBrief.
    fenix_simbrief_gate: Arc<tokio::sync::Mutex<()>>,
    /// The client of the service that writes the fuel of the FS Labs
    /// aircraft.
    fslabs: Option<Arc<fslabs::FslabsClient>>,
    /// The session with GSX.
    gsx: Arc<gsx::GsxService>,
    /// The job of the refuelling that GSX runs.
    gsx_fuel_job: Arc<gsx::FuelJobStore>,
    /// The watch of the operation of GSX when it stalls.
    gsx_timeout_health: Arc<gsx::TimeoutHealth>,
    /// The gate that owns the restart of Couatl.
    gsx_restart_gate: Arc<tokio::sync::Mutex<()>>,
    /// The state of the turnaround of the aircraft.
    gsx_turnaround: Arc<gsx::Turnaround>,
    /// The state of the turnaround that the electronic briefing publishes.
    ebrief_turnaround: Arc<ebrief::TurnaroundStatus>,
    /// The offer of the disembarkation of an arrival.
    disembarkation: Arc<disembarkation::Disembarkation>,
    /// The client and the endpoints of the efbX backend.
    cloud: Arc<cloud_api::CloudService>,
    /// The client and the endpoints of the services of the weather.
    weather: Arc<weather::WeatherService>,
    /// The coordinator of the background of the home screen.
    backgrounds: Arc<backgrounds::BackgroundSync>,
    /// The broadcast of the settings events.
    settings_events: settings_events::SettingsEvents,
    /// The callsign of the flight plan of the operator.
    simbrief_callsign: Arc<std::sync::RwLock<String>>,
    /// The identifier of the plan of SimBrief that the connector holds.
    ///
    /// The original keeps the plan of SimBrief in a static field and fills
    /// it when it imports the plan into the electronic flight bag of the
    /// Fenix aircraft.
    simbrief_request_id: Arc<std::sync::RwLock<String>>,
    /// The plan of SimBrief that the connector holds.
    simbrief_cache: Arc<simbrief::SimBriefCache>,
    /// The client of the service of SimBrief.
    simbrief_client: Arc<simbrief::SimBriefClient>,
    /// The bridge of the vPilot plugin.
    vpilot: Arc<vpilot::VpilotBridge>,
    /// The logbook of the account.
    logbook: Arc<logbook::LogbookStore>,
    /// The tracker of the flight of the pilot.
    flight_tracker: Arc<flight_tracker::FlightTracker>,
    /// The countries that the flights of the logbook visited.
    visited_countries: Arc<visited_countries::VisitedCountriesStore>,
    /// The progress of the import of the logbook of another application.
    import_progress: Arc<volanta_import::ImportProgressStore>,
    /// The state of the installation of an application.
    install_state: installer::SharedInstallState,
    /// Whether the fuel of the aircraft runs in the background.
    fueling_active: Arc<AtomicBool>,
    /// The state of the refuelling and of the final loadsheet.
    fueling_status: Arc<simdata::FuelingStatusStore>,
    /// The doors that a command is still operating.
    busy_doors: Arc<std::sync::Mutex<std::collections::HashSet<i64>>>,
    /// The external equipment that a request is still releasing.
    pending_equipment: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    /// Whether the CDU of the PMDG 737 is busy.
    pmdg_cdu_busy: Arc<std::sync::Mutex<bool>>,
    /// The state of the broadcast of the data of the PMDG aircraft.
    pmdg_broadcast: Arc<pmdg_broadcast::PmdgBroadcastStore>,
    /// The sequence of the commands of the doors.
    manual_door_commands: Arc<AtomicI64>,
    /// The local data of the WF2024 application.
    wf2024: Arc<wf2024::Wf2024Store>,
    /// The cache of the history of VATSIM.
    vatsim_history: Arc<vatsim_history::VatsimHistoryCache>,
    /// The seams of the routes of the local preferences.
    local_preferences: local_preferences::LocalPreferences,
    /// The relays of the services of efbX and of its partners.
    origin_proxy: Arc<origin_proxy::OriginProxy>,
    /// The commands that the connector sends to the window of efbX.
    gui: Arc<gui_control::GuiControl>,
    /// The counters of the usage of the applications of the pilot.
    usage: Arc<analytics::Usage>,
    /// The service of the logos of the airlines.
    airline_logo: Arc<airline_logo::AirlineLogoService>,
    /// The capture of the transmissions of vPilot.
    vpilot_capture: Arc<vpilot_capture::VpilotCapture>,
    /// The service of the code of the application of the mobile phone.
    mobile_qr: Arc<mobile_app::MobileQrService>,
    /// The lookup of the flight information regions.
    fir_lookup: Arc<fir_lookup::FirLookup>,
    /// The identifier of the session of the connector.
    ///
    /// The original keeps the same identifier for the whole run of the
    /// connector.
    session_id: String,
    /// The signal that asks the client of the presence to publish the state.
    ///
    /// The original asks for an immediate update of the presence when the
    /// plan of SimBrief changes.
    presence_signal: presence::PresenceSignal,
    /// The service of the link of Discord.
    discord: Arc<discord::DiscordService>,
    /// The service of the link of Raven.
    raven: Arc<raven::RavenService>,
    /// The service of the pictures of the aircraft.
    aircraft_images: Arc<images::AircraftImageService>,
    /// The service of the account of the pilot.
    user_profile: Arc<identity::UserProfileService>,
    /// The service of the game of the bird that flies.
    flappybird: Arc<flappybird::FlappybirdService>,
    /// The cache of the scenery that is installed.
    installed_scenery: Arc<scenery::InstalledSceneryStore>,
    /// The cache of the cells of the minimum usable altitudes.
    grid_mora: Arc<grid_mora::GridMoraStore>,
    /// The service of the forecast of the wind.
    winds: Arc<winds::WindForecastService>,
    /// The service of the picker of the files that the frontend uploads.
    file_picker: Arc<file_picker::FilePickerService>,
    /// The registration of the live activity of the flight.
    live_activity: Arc<live_activity::LiveActivityService>,
    /// The service of the map of the wind of efbX.
    windy: Arc<windy::WindyService>,
    /// The service of the connections of the flights of efbX.
    flight_connections: Arc<flight_connections::FlightConnectionsService>,
}

impl AppState {
    /// The identifier of the session of the connector.
    fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Forgets the caches that hold the files of an application.
    ///
    /// The original forgets the cells of the minimum usable altitudes when
    /// the route manual is installed or when it is removed, because the cells
    /// come from the archive of the route manual.
    pub(crate) fn forget_app_caches(&self, folder_name: &str) {
        self.archives.invalidate(folder_name);
        if folder_name.eq_ignore_ascii_case("routemanual") {
            self.grid_mora.invalidate();
        }
    }

    /// The path of the logbook of the account.
    fn logbook_path(&self) -> Option<std::path::PathBuf> {
        self.app_data
            .flights_folder()
            .as_deref()
            .map(logbook::path_in)
    }

    /// Writes the flight of the pilot into the logbook of the account.
    ///
    /// The original writes the flight of the pilot into the logbook when the
    /// flight ends and it never writes the same flight twice. The answer tells
    /// whether the flight was written or whether it was already in the
    /// logbook.
    pub(crate) fn append_tracked_flight(
        &self,
        flight: &flight_tracker::TrackedFlight,
    ) -> tracked_logbook::AppendOutcome {
        tracked_logbook::append_flight_of_the_account(
            &self.logbook,
            &self.app_data,
            &self.airports,
            flight,
        )
    }

    /// Whether a verified efbX account session is available.
    fn session_is_authenticated(&self) -> bool {
        self.session_authenticated.load(Ordering::Acquire)
    }

    /// Writes the change of the flight that the presence keeps into its file.
    ///
    /// The original writes the file of the presence when the flight that ended
    /// is kept and it removes the file when a new flight starts.
    pub(crate) fn apply_presence_change(&self) {
        apply_presence_change(&self.flight_tracker, &self.app_data);
    }

    /// The snapshot of the presence of the pilot.
    ///
    /// The original builds the snapshot of the presence from the flight that
    /// it follows, from the state of the simulator, from the account of the
    /// pilot and from the plan of SimBrief.
    pub(crate) fn presence_snapshot(&self) -> serde_json::Value {
        let flight = self.flight_tracker.flight_state_for_presence();
        let simulator = self.sim_state.snapshot();
        let account = self.account_status();
        let simbrief = self
            .simbrief_cache
            .get()
            .map(|plan| presence::SimBriefPresence::from_plan(&plan.plan));
        presence::build_snapshot(&presence::PresenceInputs {
            flight,
            simulator: &simulator,
            is_premium: account.is_premium,
            is_founder: account.is_founder,
            streak_days: self.logbook_streak_days(),
            simbrief,
            vatsim_cid: None,
            sent_at: crate::utc::format_utc(Some(std::time::SystemTime::now())).unwrap_or_default(),
        })
    }

    /// The number of days of the streak of the logbook.
    ///
    /// The original counts the days of the logbook that follow each other and
    /// that end today or yesterday.
    fn logbook_streak_days(&self) -> i64 {
        let Some(path) = self.logbook_path() else {
            return 0;
        };
        let Ok(entries) = self.logbook.entries(&path) else {
            return 0;
        };
        let dates = presence::logbook_dates(&entries);
        presence::streak_days(&dates, presence::chrono_stub::Date::today())
    }

    /// The verified account session.
    fn verified_account_session(&self) -> Option<AuthenticatedSession> {
        self.session.read().ok().and_then(|session| session.clone())
    }

    /// The service that restores and refreshes the account session.
    fn account_session_service(&self) -> Option<Arc<AccountSessionService>> {
        self.session_service
            .read()
            .ok()
            .and_then(|service| service.clone())
    }

    /// Refreshes the application catalogue from the backend.
    ///
    /// The original refreshes the catalogue when the frontend asks the
    /// connector to synchronise the applications of the account.
    async fn refresh_app_catalogue(&self) -> Result<(), SessionError> {
        let Some(service) = self.account_session_service() else {
            return Err(SessionError::AuthenticationUnavailable);
        };
        let Some(session) = self.verified_account_session() else {
            return Err(SessionError::SignInRequired);
        };
        let (catalogue, revision) = service.load_catalogue_with_revision(&session).await?;
        self.app_catalogue.replace(&catalogue);
        self.app_store.set_revision(revision);
        self.apply_pending_app_order();
        self.refresh_local_app_catalogue().await;
        Ok(())
    }

    /// Applies the draft of the order of the applications.
    ///
    /// The original reads the draft of the order when it loads the catalogue
    /// of the account, rebases it on the order of the backend and applies it
    /// to the programs of the frontend.
    fn apply_pending_app_order(&self) {
        let Some(draft) = self.app_store.read_draft() else {
            return;
        };
        let cloud_order: Vec<String> = self
            .app_catalogue
            .ids()
            .as_array()
            .map(|ids| {
                ids.iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        let old_ids: std::collections::HashSet<&String> = draft.base_order.iter().collect();
        let current_ids: std::collections::HashSet<&String> = cloud_order.iter().collect();
        let changed = !draft
            .base_order
            .iter()
            .filter(|id| current_ids.contains(id))
            .eq(cloud_order.iter().filter(|id| old_ids.contains(id)));

        let mut rebased: Vec<String> = draft
            .order
            .iter()
            .filter(|id| current_ids.contains(id))
            .cloned()
            .collect();
        for id in &cloud_order {
            if !rebased.iter().any(|known| known == id) {
                rebased.push(id.clone());
            }
        }

        // The original drops the draft when the order of the backend changed
        // or when the rebased order is the order of the backend.
        let keep = !changed && rebased != cloud_order;
        let kept = keep.then(|| app_store::AppOrderDraft {
            base_revision: self.app_store.revision(),
            base_order: cloud_order.clone(),
            order: rebased.clone(),
        });
        if let Err(error) = self.app_store.persist_draft(kept.as_ref()) {
            tracing::warn!(%error, "the draft of the order of the applications could not be written");
            return;
        }
        if keep {
            self.app_store.apply_order(&rebased);
        }
    }

    /// Refreshes the catalogue of locally installed applications.
    ///
    /// Local applications are stored separately from the account catalogue so
    /// an account refresh cannot remove them. Unencrypted `app.bin` archives
    /// and loose disk folders are discovered without a key; encrypted archives
    /// require the session archive key to read their opt-in metadata.
    async fn refresh_local_app_catalogue(&self) {
        let excluded_folders = self.app_catalogue.account_folders();
        match self.archives.discover_local_apps(&excluded_folders).await {
            Ok(entries) => self.app_catalogue.set_local(&entries),
            Err(error) => {
                tracing::warn!(%error, "the local application catalogue could not be refreshed");
            }
        }
    }

    /// The account facts that the simulator status reports.
    fn account_status(&self) -> sim_state::AccountStatus {
        self.account_status
            .read()
            .map(|status| *status)
            .unwrap_or_default()
    }

    /// Applies the user group that the version check reported.
    fn set_user_group(&self, user_group: i64) {
        if let Ok(mut configured) = self.account_status.write() {
            configured.user_group = user_group;
        }
    }

    /// The stream that the loaded shell was built for.
    ///
    /// The original names the stream when it downloads the startup page of
    /// the account and publishes it in `/efbx/version`.
    fn loaded_shell_stream(&self) -> Option<String> {
        self.loaded_shell_stream
            .read()
            .ok()
            .and_then(|stream| stream.clone())
    }

    /// The version of the installed efbX application.
    ///
    /// The original reports the version of its own executable. The port
    /// serves the frontend of the installed application and reports the
    /// version of that application.
    fn installed_version(&self) -> String {
        self.installed_version
            .read()
            .ok()
            .and_then(|version| version.clone())
            .unwrap_or_else(|| self.app_version.to_owned())
    }

    /// The shared control of the SimConnect session, if the connector runs.
    fn simulator_control(&self) -> Option<sim_bridge::SimulatorControl> {
        self.simulator_control
            .read()
            .ok()
            .and_then(|control| control.clone())
    }

    /// The cache of the installed aircraft.
    fn installed_aircraft(&self) -> Arc<installed_aircraft::InstalledAircraftStore> {
        Arc::clone(&self.installed_aircraft)
    }

    /// The operations on the aircraft that the fuel and payload routes use.
    fn aircraft_ops(&self) -> Option<Arc<dyn aircraft_ops::AircraftOps>> {
        self.aircraft_ops.get()
    }

    /// The session with GSX.
    fn gsx(&self) -> Arc<gsx::GsxService> {
        Arc::clone(&self.gsx)
    }

    /// The job of the refuelling that GSX runs.
    ///
    /// The original keeps the job of the refuelling in a static field.
    fn gsx_fuel_job(&self) -> Arc<gsx::FuelJobStore> {
        Arc::clone(&self.gsx_fuel_job)
    }

    /// The watch of the operation of GSX when it stalls.
    ///
    /// The original keeps the watch in a static field.
    fn gsx_timeout_health(&self) -> Arc<gsx::TimeoutHealth> {
        Arc::clone(&self.gsx_timeout_health)
    }

    /// The gate that owns the restart of Couatl.
    ///
    /// The original refuses a second restart while the first one runs.
    fn gsx_restart_gate(&self) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(&self.gsx_restart_gate)
    }

    /// The state of the turnaround of the aircraft.
    ///
    /// The original keeps the state of the turnaround in a static field.
    fn gsx_turnaround(&self) -> Arc<gsx::Turnaround> {
        Arc::clone(&self.gsx_turnaround)
    }

    /// The state of the turnaround that the electronic briefing publishes.
    ///
    /// The original keeps the signature of the state of the turnaround and the
    /// number of its changes in static fields.
    fn turnaround_status(&self) -> Arc<ebrief::TurnaroundStatus> {
        Arc::clone(&self.ebrief_turnaround)
    }

    /// The offer of the disembarkation of an arrival.
    ///
    /// The original keeps the offer in a static field and guards it with a
    /// lock.
    fn disembarkation(&self) -> Arc<disembarkation::Disembarkation> {
        Arc::clone(&self.disembarkation)
    }

    /// The relays of the services of efbX and of its partners.
    ///
    /// The original names the addresses of the services in the fields of the
    /// configuration, and the port keeps them in the state of the server.
    fn origin_proxy(&self) -> Arc<origin_proxy::OriginProxy> {
        Arc::clone(&self.origin_proxy)
    }

    /// The answer of the routes of the departure of GSX.
    ///
    /// The original names the state of the turnaround `status`.
    fn turnaround_payload(&self) -> serde_json::Value {
        let sim = self.sim_state.snapshot();
        let job_active = self
            .gsx_fuel_job()
            .job()
            .map(|job| job.active)
            .unwrap_or(false);
        self.gsx_turnaround()
            .payload(sim.connected, sim.location.on_ground, job_active)
    }

    /// The path of the settings document of the original.
    ///
    /// The original reads the preference of the operator for the stall of GSX
    /// from this document.
    fn settings_path(&self) -> Option<std::path::PathBuf> {
        self.app_data.settings_path()
    }

    /// Whether the fuel of the aircraft runs in the background.
    ///
    /// The original remembers that the fuel of the aircraft runs, so that the
    /// route of GSX refuses an order that would fight with it.
    fn fueling_active(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.fueling_active)
    }

    /// The state of the refuelling and of the final loadsheet.
    ///
    /// The original keeps the meter of the fuel and the state of the final
    /// loadsheet in static fields of the connector.
    fn fueling_status(&self) -> Arc<simdata::FuelingStatusStore> {
        Arc::clone(&self.fueling_status)
    }

    /// The state of the broadcast of the data of the PMDG aircraft.
    ///
    /// The original keeps the state of the broadcast of the two aircraft in
    /// static fields of the program, and it publishes the state in the answer
    /// of the order of the fuel and in the answer of the state of the fuel.
    fn pmdg_broadcast(&self) -> Arc<pmdg_broadcast::PmdgBroadcastStore> {
        Arc::clone(&self.pmdg_broadcast)
    }

    /// The catalogue of the aircraft profiles.
    fn aircraft_profiles(&self) -> Option<Arc<AircraftProfileCatalogue>> {
        self.aircraft_profiles
            .read()
            .ok()
            .and_then(|profiles| profiles.clone())
    }

    /// The number of the next command of a door.
    ///
    /// The original counts the commands of the doors with an atomic
    /// counter that it never resets.
    fn next_manual_door_command_id(&self) -> i64 {
        self.manual_door_commands.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// The identity of the device of the installation.
    ///
    /// The original names the machine entropy of the installation in every
    /// request that it sends to the backend of efbX.
    fn device_identity_string(&self) -> String {
        self.device_identity
            .read()
            .ok()
            .and_then(|identity| identity.clone())
            .unwrap_or_default()
    }

    /// The access code of the account, as the original reads it.
    ///
    /// The original reads the access code from the root of the settings
    /// document of the account.
    fn root_access_code(&self) -> Option<String> {
        let path = self.app_data.settings_path()?;
        let document = settings_file::SettingsFile::read(&path).ok()?;
        let root = document.get("root")?.as_object()?;
        let code = json_text(root.get("accessCode"));
        let code = code.trim();
        if code.is_empty() {
            None
        } else {
            Some(code.to_owned())
        }
    }

    /// The access token of the social routes of the original.
    ///
    /// The original prefers the access code of the running session and falls
    /// back to the access code of the settings document.
    fn social_access_token(&self) -> Option<String> {
        self.verified_account_session()
            .map(|session| session.access_token)
            .filter(|token| !token.trim().is_empty())
            .or_else(|| self.root_access_code())
    }

    /// The address of the service that drives the payments of the account.
    ///
    /// The original names the whole address of every route of the billing, so
    /// that the port may replace the service that drives the payments.
    fn billing_api_origin(&self) -> Option<String> {
        self.cloud.billing_api_url()
    }

    /// The address of the service of the developers of efbX.
    fn developer_origin(&self) -> Option<String> {
        self.cloud.developer_url()
    }

    /// The address of the service of the data of the developers of efbX.
    fn dev_data_origin(&self) -> Option<String> {
        self.cloud.dev_data_url()
    }

    /// The stream of the application repository of the account.
    ///
    /// The original resolves the stream once and keeps it until the device
    /// identity of the installation changes.
    async fn app_stream(&self) -> Option<String> {
        if let Some(stream) = self.app_store.stream() {
            return Some(stream);
        }
        let service = self.account_session_service()?;
        if let Some(stream) = service.app_stream() {
            self.app_store.set_stream(Some(stream.clone()));
            return Some(stream);
        }
        let session = self.verified_account_session()?;
        let stream = service.resolve_app_stream(&session).await.ok()?;
        self.app_store.set_stream(Some(stream.clone()));
        Some(stream)
    }

    /// The stream that the catalogue of the account uses.
    ///
    /// The original names the stream when it loads the catalogue of the
    /// account and refuses the onboarding of the applications when the stream
    /// is not one that the account may use.
    fn app_store_stream(&self) -> Option<String> {
        self.app_store.stream()
    }

    /// The settings of the account that the frontend may read.
    fn client_safe_settings(&self) -> Option<serde_json::Value> {
        let account = self.api_access.signed_in_account();
        let vatsim = account
            .as_deref()
            .and_then(|account| self.oauth.connection_for(account));
        let navigraph = self.navigraph.connection_for(account.as_deref());
        frontend_api::client_safe_settings(&self.app_data, vatsim.as_ref(), navigraph.as_ref()).ok()
    }

    /// Caches the summary of the billing account in the settings.
    ///
    /// The original writes the answer of the backend into the root of the
    /// settings document of the account.
    fn cache_billing(&self, billing: &serde_json::Value) {
        let Some(path) = self.app_data.settings_path() else {
            return;
        };
        let Ok(mut document) = settings_file::SettingsFile::read(&path) else {
            return;
        };
        let root = document
            .entry("root".to_owned())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
        if !root.is_object() {
            *root = serde_json::Value::Object(serde_json::Map::new());
        }
        root.as_object_mut()
            .expect("an object")
            .insert("billing".to_owned(), billing.clone());
        if let Err(error) =
            settings_file::SettingsFile::write(&path, &serde_json::Value::Object(document))
        {
            tracing::warn!(error = ?error, "failed to save the billing cache");
        }
        self.broadcast_settings_changed();
    }

    /// Publishes the settings of the account to the connected clients.
    ///
    /// The original watches the settings file, refreshes the selection of the
    /// background and then publishes the changed settings.
    fn broadcast_settings_changed(&self) {
        self.refresh_background_selection();
        if let Some(settings) = self.client_safe_settings() {
            self.settings_events
                .publish(&settings_events::settings_changed_payload(settings));
        }
    }

    /// The selection of the background of the home screen.
    ///
    /// The original reads the background of the account from the settings
    /// document and names the preset of the airline of the operator.
    fn background_selection(&self) -> Option<backgrounds::BackgroundSelection> {
        let path = self.app_data.settings_path()?;
        let document = settings_file::SettingsFile::read(&path).ok()?;
        let root = document.get("root")?.as_object()?;
        let user = json_text(root.get("loggedInUserID"));
        let user = user.trim().to_owned();
        if user.is_empty() {
            return None;
        }
        // The original keeps the default background when the account has no
        // index of its own.
        let index = document.get(&user).and_then(|section| section.get("index"));
        let manual = index
            .and_then(|index| index.get("backgroundImg"))
            .map(|value| json_text(Some(value)))
            .unwrap_or_else(|| "/img/bgpatt.jpg".to_owned());
        let manual = backgrounds::normalise_manual(&manual);
        let enabled = index
            .and_then(|index| index.get("backgroundSyncAirline"))
            .map(|value| json_text(Some(value)))
            .unwrap_or_default();
        let sync = enabled == "1" || enabled.eq_ignore_ascii_case("true");
        let premium = self
            .verified_account_session()
            .map(|session| session.premium)
            .unwrap_or(false);
        let callsign = self
            .simbrief_callsign
            .read()
            .map(|callsign| callsign.clone())
            .unwrap_or_default();
        let preset = backgrounds::resolve_preset(&callsign, sync, premium, &manual);
        Some(backgrounds::BackgroundSelection {
            user_id: user,
            manual,
            sync_airline: sync,
            premium,
            preset,
        })
    }

    /// The state of the background of the home screen.
    fn background_state_payload(&self) -> serde_json::Value {
        backgrounds::background_state_payload(self.backgrounds.current().as_ref())
    }

    /// Refreshes the background of the home screen.
    ///
    /// The original prepares the preset of the airline in the background and
    /// publishes the state of the selection when it is ready.
    pub(crate) fn refresh_background_selection(&self) {
        let Some(selection) = self.background_selection() else {
            return;
        };
        // The original prepares the preset of the pending selection, even
        // when a newer selection replaces it while the preparation runs.
        let preset = selection.preset.clone();
        let Some(revision) = self.backgrounds.begin(selection) else {
            return;
        };
        // The original publishes the pending selection before it prepares the
        // preset, so the clients see the new revision at once.
        let payload = self.background_state_payload();
        self.settings_events.publish(&payload);
        // The original does not wait for the preparation of the preset, so
        // the first answer reports that the background is not ready yet.
        let state = self.clone();
        tokio::spawn(async move {
            let prepared = state
                .prepare_background_preset(preset.as_deref())
                .await
                .is_ok();
            if !state.backgrounds.finish(revision, prepared) || !prepared {
                // The original only publishes the ready state. A failed
                // preparation keeps the pending state of the selection.
                return;
            }
            let payload = state.background_state_payload();
            state.settings_events.publish(&payload);
        });
    }

    /// Prepares the preset of the background of the airline.
    ///
    /// The original reads the image from the package of the images or from
    /// the frontend and checks that it is a valid JPEG.
    async fn prepare_background_preset(&self, preset: Option<&str>) -> Result<(), String> {
        let Some(preset) = preset else {
            return Ok(());
        };
        if !backgrounds::is_preset(preset) {
            return Err("Unknown background preset.".to_owned());
        }
        let entry = format!("bgs/{preset}.jpg");
        match self.archives.lookup("img", &entry).await {
            Ok(app_archive::ArchiveLookup::Found(bytes)) => {
                if bytes.len() > 1024 * 1024 {
                    return Err("Background image is too large.".to_owned());
                }
                validate_jpeg(&bytes)
            }
            Ok(app_archive::ArchiveLookup::Missing) => {
                let Some(frontend_root) = self.frontend_root.as_ref() else {
                    return Err(
                        "Publish the updated img app package containing the background presets."
                            .to_owned(),
                    );
                };
                let path = frontend_root
                    .join("img")
                    .join("bgs")
                    .join(format!("{preset}.jpg"));
                let Ok(metadata) = std::fs::metadata(&path) else {
                    return Err(
                        "Publish the updated img app package containing the background presets."
                            .to_owned(),
                    );
                };
                if metadata.len() > 1024 * 1024 {
                    return Err("Background image is too large.".to_owned());
                }
                let bytes = std::fs::read(&path)
                    .map_err(|error| format!("Background image is not readable: {error}"))?;
                validate_jpeg(&bytes)
            }
            Err(error) => Err(error.to_string()),
        }
    }
}

/// The text of a JSON value.
///
/// Newtonsoft returns the raw text of a string and the JSON text of every
/// other value.
pub(crate) fn json_text(value: Option<&serde_json::Value>) -> String {
    match value {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(serde_json::Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Escapes a value the way `Uri.EscapeDataString` does.
///
/// Everything but the unreserved characters of RFC 3986 is percent encoded.
pub(crate) fn escape_data_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                escaped.push(*byte as char);
            }
            _ => escaped.push_str(&format!("%{byte:02X}")),
        }
    }
    escaped
}

/// Decodes the percent escapes of a query parameter.
///
/// The original decodes the escapes of a query with `Uri.UnescapeDataString`.
pub(crate) fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let escape = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
            if let Some(byte) = escape.and_then(|escape| u8::from_str_radix(escape, 16).ok()) {
                decoded.push(byte);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// Checks that the bytes are a JPEG image.
///
/// The original only accepts the three bytes that start every JPEG file.
fn validate_jpeg(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 3 || bytes[0] != 0xFF || bytes[1] != 0xD8 || bytes[2] != 0xFF {
        return Err("Local airline background is not a valid JPEG preset.".to_owned());
    }
    Ok(())
}

/// The response of `GET /efbx/backgrounds/state`.
///
/// The original refreshes the selection of the background and publishes the
/// state of the coordinator.
async fn background_state(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return frontend_api::unknown_post_endpoint("/efbx/backgrounds/state");
    }
    state.refresh_background_selection();
    let mut response = Response::new(axum::body::Body::from(
        serde_json::to_vec(&state.background_state_payload()).unwrap_or_else(|_| b"{}".to_vec()),
    ));
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({
        "status": "ok",
        "version": openefb_core::APP_VERSION,
    }))
}

/// Loads the airport lookup of the original connector.
///
/// The original reads the cached dataset when it belongs to the current
/// AIRAC cycle and downloads it otherwise.
fn load_airport_lookup(
    cache: &airports::AirportCache,
) -> Result<Vec<airports::AirportLookupItem>, String> {
    let cycle = airports::current_airac_cycle(std::time::SystemTime::now());
    let cached_cycle = airports::read_airac_cycle_state(&cache.cycle_state)
        .as_ref()
        .and_then(|state| state.get("airports"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();

    if cached_cycle == cycle && cache.dataset.is_file() {
        let bytes = std::fs::read(&cache.dataset).map_err(|error| error.to_string())?;
        // The original reads the dataset as UTF-8 and replaces the malformed
        // sequences instead of refusing the document.
        let text = String::from_utf8_lossy(&bytes);
        return Ok(airports::build_airport_lookup_from_csv(&text));
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let text = runtime.block_on(async {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .map_err(|error| error.to_string())?;
        let response = client
            .get(airports::AIRPORTS_DATA_URL)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            return Err(format!(
                "the airport dataset answered HTTP {}",
                response.status().as_u16()
            ));
        }
        response.text().await.map_err(|error| error.to_string())
    })?;

    if let Some(parent) = cache.dataset.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    std::fs::write(&cache.dataset, text.as_bytes()).map_err(|error| error.to_string())?;
    airports::record_airport_cycle(&cache.cycle_state, &cycle)
        .map_err(|error| error.to_string())?;

    Ok(airports::build_airport_lookup_from_csv(&text))
}

/// Loads the runway dataset of the original connector.
///
/// The original reads the cached dataset when it belongs to the current
/// AIRAC cycle and downloads it otherwise. It applies the overrides of the
/// assembly to the dataset, whether it read it or downloaded it.
fn load_runway_dataset(cache: &runways::RunwayCache) -> Result<runways::RunwayDataset, String> {
    let cycle = airports::current_airac_cycle(std::time::SystemTime::now());
    let cached_cycle = airports::read_airac_cycle_state(&cache.cycle_state)
        .as_ref()
        .and_then(|state| state.get("runways"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();

    let cached_json = if cached_cycle == cycle && cache.dataset.is_file() {
        let bytes = std::fs::read(&cache.dataset).map_err(|error| error.to_string())?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    } else {
        None
    };

    let json = match cached_json {
        Some(json) => json,
        None => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| error.to_string())?;
            let text = runtime.block_on(async {
                let client = reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(120))
                    .build()
                    .map_err(|error| error.to_string())?;
                let response = client
                    .get(runways::RUNWAYS_DATA_URL)
                    .send()
                    .await
                    .map_err(|error| error.to_string())?;
                if !response.status().is_success() {
                    return Err(format!(
                        "the runway dataset answered HTTP {}",
                        response.status().as_u16()
                    ));
                }
                response.text().await.map_err(|error| error.to_string())
            })?;

            let rows = runways::build_runways_from_csv(&text);
            if rows.is_empty() {
                return Err("the runway dataset is empty".to_owned());
            }
            // The original keeps the dataset of the download without the
            // overrides of the assembly.
            let json = runways::write_runway_json(&rows, true);
            if let Some(parent) = cache.dataset.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            std::fs::write(&cache.dataset, json.as_bytes()).map_err(|error| error.to_string())?;
            airports::record_runway_cycle(&cache.cycle_state, &cycle)
                .map_err(|error| error.to_string())?;
            json
        }
    };

    // The original reads the rows of the dataset again when it applies the
    // overrides of the assembly.
    let mut rows: Vec<runways::Runway> = serde_json::from_str(&json).unwrap_or_default();
    let changed = runways::apply_runway_overrides(&mut rows);
    let json = if changed {
        runways::write_runway_json(&rows, false)
    } else {
        json
    };

    Ok(runways::RunwayDataset { rows, json })
}

async fn status(State(state): State<AppState>) -> Json<serde_json::Value> {
    let snapshot = state.sim_state.snapshot();
    Json(json!({
        "app": state.app_name,
        "version": state.app_version,
        "localOrigin": state.local_origin,
        "connectorPort": CONNECTOR_PORT,
        "loopbackOrigin": CONNECTOR_LOOPBACK_ORIGIN,
        "archiveKeyConfigured": state.archives.has_key(),
        "accountBound": state.api_access.signed_in_account().is_some(),
        "sessionAuthenticated": state.session_is_authenticated(),
        "appDataRoot": state.app_data.root().map(|root| root.display().to_string()),
        "simulatorConnected": snapshot.connected,
        "simulatorRunning": snapshot.running,
    }))
}
