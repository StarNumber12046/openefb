use std::error::Error;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{div, prelude::*, px, rgb, size, Bounds, Context, Window, WindowBounds, WindowOptions};
use gpui_platform::application;
use tracing::{info, warn};

use openefb_core::{SingleInstanceGuard, APP_NAME, APP_VERSION, SINGLE_INSTANCE_NAME};
use openefb_server::{
    spawn_server, AccountSessionConfig, AccountSessionService, AppCatalogueEntry,
    AuthenticatedSession, ServerConfig, UpdateReport,
};

#[cfg(windows)]
mod file_picker;
#[cfg(windows)]
mod webview;

mod update;

#[cfg(windows)]
use file_picker::ShellPathPicker;
#[cfg(windows)]
use webview::{HostState, WebViewHostHandle};

struct ShellView {
    #[cfg(windows)]
    webview_error: Option<String>,
    server_addr: String,
    /// The report of the update check of the coordinator.
    update: Option<UpdateReport>,
}

#[cfg(windows)]
impl ShellView {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        server_addr: String,
        update: Option<UpdateReport>,
        picker: Arc<ShellPathPicker>,
    ) -> Self {
        // The original opens the dialogs of the file system in the window of
        // efbX. The port opens them in the window of the shell, because the
        // connector has no window of its own.
        match webview::window_hwnd(window) {
            Ok(owner) => picker.set_owner(owner),
            Err(error) => warn!(
                %error,
                "The window of the dialogs of the file system could not be named"
            ),
        }

        let weak_view = cx.weak_entity();
        let async_app = cx.to_async();
        let on_status: Rc<dyn Fn(webview::HostStatus)> = Rc::new(move |status| {
            let mut async_app = async_app.clone();
            weak_view
                .update(&mut async_app, |view, cx| {
                    match status.state {
                        HostState::Starting => {}
                        HostState::Ready => {
                            view.webview_error = None;
                        }
                        HostState::Failed => {
                            view.webview_error = Some(status.error.unwrap_or_else(|| {
                                "The efbX WebView could not be started.".to_owned()
                            }));
                        }
                    }
                    cx.notify();
                })
                .ok();
        });

        // Installing the native subclass and posting the attach message do not
        // pump Windows messages. WebView2 itself is created later from the
        // window procedure, outside GPUI's mutable App borrow.
        let (webview, webview_error) =
            match WebViewHostHandle::attach(window, "http://localhost:35810", on_status) {
                Ok(webview) => (Some(webview), None),
                Err(error) => (None, Some(error.to_string())),
            };

        let resize_webview = webview;
        cx.observe_window_bounds(window, move |_, window, _| {
            if let Some(webview) = resize_webview.as_ref() {
                webview.resize(window.viewport_size(), window.scale_factor());
            }
        })
        .detach();

        Self {
            webview_error,
            server_addr,
            update,
        }
    }
}

impl Render for ShellView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .size_full()
            .bg(rgb(0x12151D))
            .text_color(rgb(0xE5FFF6))
            .text_xl()
            .gap_3();

        #[cfg(windows)]
        {
            if let Some(error) = &self.webview_error {
                content = content.child("The efbX WebView could not be started.");
                content = content.child(error.clone());
            } else {
                content = content.child(APP_NAME).child("Loading efbX…");
            }
        }

        #[cfg(not(windows))]
        {
            content = content
                .child(APP_NAME)
                .child("Windows is required for the WebView2 host.");
        }

        // The original launcher installs the update before it starts the
        // connector. The port reports the update instead, because the
        // installer of efbX replaces the installed application of the vendor.
        if let Some(update) = self.update.as_ref() {
            if update.update_required {
                content = content.child(format!(
                    "An update of efbX is available: {} → {}.",
                    update.installed_version,
                    update.latest_version.clone().unwrap_or_default()
                ));
            } else if update.requires_device_sign_in {
                content = content.child("Sign in to efbX to check for an update.");
            }
        }

        content.child(format!("Local API: http://{}", self.server_addr))
    }
}

fn user_data_root() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|path| PathBuf::from(path).join("efbX").join("Users"))
}

fn frontend_root() -> Option<PathBuf> {
    if let Some(configured) = std::env::var_os("OPENEFB_FRONTEND_ROOT") {
        return Some(PathBuf::from(configured));
    }

    if let Ok(executable) = std::env::current_exe() {
        if let Some(directory) = executable.parent() {
            let sibling = directory.join("efbFiles");
            if sibling.is_dir() {
                return Some(sibling);
            }
        }
    }

    let local_app_data = std::env::var_os("LOCALAPPDATA")?;
    let installed = PathBuf::from(local_app_data)
        .join("OpenEFB")
        .join("efbFiles");
    if installed.is_dir() {
        return Some(installed);
    }

    // Fall back to the classic machine-wide efbX installation, so the shell
    // works without moving the frontend tree out of Program Files.
    for variable in ["ProgramFiles", "ProgramW6432"] {
        let Some(program_files) = std::env::var_os(variable) else {
            continue;
        };
        let installed = PathBuf::from(program_files).join("efbX").join("efbFiles");
        if installed.is_dir() {
            return Some(installed);
        }
    }

    None
}

/// Restores the efbX account session and the authenticated app catalogue.
///
/// The original connector validates the stored access token before it starts
/// the standard server, so the restored session is applied before the
/// WebView is attached.
struct RestoredSession {
    /// The service that restores and refreshes the session.
    service: Arc<AccountSessionService>,
    /// The verified session, when the account could be restored.
    session: Option<AuthenticatedSession>,
    /// The catalogue of the installed applications.
    catalogue: Vec<AppCatalogueEntry>,
    /// The user group that the version check reported.
    user_group: i64,
    /// The reason the session is not available.
    failure: Option<&'static str>,
    /// The report of the update check of the coordinator.
    update: Option<UpdateReport>,
    /// The installer of the update that was downloaded and verified.
    installer: Option<std::path::PathBuf>,
}

fn restore_session(
    installed_version: Option<&str>,
    privacy_consent_path: Option<&Path>,
) -> Option<RestoredSession> {
    let service = match AccountSessionService::new(AccountSessionConfig::default()) {
        Ok(service) => Arc::new(service),
        Err(error) => {
            tracing::warn!(%error, "The efbX session service could not be created");
            return None;
        }
    };

    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            tracing::warn!(%error, "The efbX session runtime could not be created");
            return None;
        }
    };

    let service_for_restore = Arc::clone(&service);
    runtime.block_on(async move {
        let session = match service_for_restore.restore().await {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!(%error, "The efbX account session could not be restored");
                let user_group = service.user_group();
                return Some(RestoredSession {
                    service,
                    session: None,
                    catalogue: Vec::new(),
                    user_group,
                    failure: Some(error.failure_reason()),
                    update: None,
                    installer: None,
                });
            }
        };

        let catalogue = match service.load_catalogue(&session).await {
            Ok(catalogue) => catalogue,
            Err(error) => {
                tracing::warn!(%error, "The efbX application catalogue could not be loaded");
                Vec::new()
            }
        };

        // The original launcher checks the version of the connector before it
        // starts it and installs the update when the backend publishes a
        // newer version. The port reports the update instead, because the
        // installer of efbX replaces the installed application of the vendor.
        let update = openefb_server::check_update(
            &service,
            &session,
            installed_version,
            privacy_consent_path,
        )
        .await;
        if update.update_required {
            warn!(
                installed = %update.installed_version,
                latest = %update.latest_version.clone().unwrap_or_default(),
                "An update of efbX is available"
            );
        } else {
            info!(
                source = update.source,
                detail = %update.detail,
                "The update check of efbX finished"
            );
        }

        // The original launcher downloads the installer of the update and
        // verifies it against the manifest of the release before it starts
        // the installer. The port downloads and verifies the installer and
        // waits for the packaging of the launcher before it runs it.
        let installer = download_update_installer(&update).await;

        let user_group = service.user_group();
        Some(RestoredSession {
            service,
            session: Some(session),
            catalogue,
            user_group,
            failure: None,
            update: Some(update),
            installer,
        })
    })
}

/// Downloads the installer of the update and verifies it.
///
/// The original launcher downloads the installer of the update into the
/// temporary folder of efbX and checks it against the manifest of the
/// release. The port performs the same steps.
async fn download_update_installer(update: &UpdateReport) -> Option<std::path::PathBuf> {
    if !update.update_required {
        return None;
    }
    let url = update.auto_download.as_deref()?;
    match openefb_server::download_installer(
        url,
        update.latest_version.as_deref().unwrap_or_default(),
        update.updater_sha256.as_deref(),
        update.updater_size_bytes,
    )
    .await
    {
        Ok(path) => {
            info!(
                path = %path.display(),
                "The installer of the update was downloaded and verified"
            );
            Some(path)
        }
        Err(error) => {
            warn!(%error, "The installer of the update could not be downloaded");
            None
        }
    }
}

/// The way that Windows started efbX.
///
/// The original registers two commands in the start of Windows: one opens the
/// window of efbX and the other keeps the connector in the tray of Windows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StartupMode {
    /// The pilot started efbX himself.
    Interactive,
    /// Windows started efbX with the argument of the window.
    Windowed,
    /// Windows started efbX with the argument of the host.
    Host,
}

impl StartupMode {
    /// Reads the mode from the arguments of the process.
    fn from_arguments<I>(arguments: I) -> Self
    where
        I: IntoIterator<Item = String>,
    {
        let mut mode = Self::Interactive;
        for argument in arguments {
            match argument.as_str() {
                "--efbx-windows-startup-host" => mode = Self::Host,
                "--efbx-windows-startup-windowed" => mode = Self::Windowed,
                _ => {}
            }
        }
        mode
    }

    /// The argument that carries the mode.
    ///
    /// The original coordinator starts the launcher again with the same
    /// argument of the startup, so that Windows starts efbX in the same way
    /// after the update.
    fn argument(self) -> Option<&'static str> {
        match self {
            Self::Interactive => None,
            Self::Windowed => Some("--efbx-windows-startup-windowed"),
            Self::Host => Some("--efbx-windows-startup-host"),
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init()
        .map_err(|error| std::io::Error::other(error.to_string()))?;

    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let startup_mode = StartupMode::from_arguments(arguments.iter().cloned());

    // The coordinator of the update runs in a process of its own. It waits for
    // the application that handed the update over, runs the installer of
    // efbX and starts the application again. The process of the coordinator
    // never takes the mutex of the single instance, because the application
    // still holds it while it leaves.
    if let Some(request) = update::CoordinatorRequest::from_arguments(arguments.iter().cloned())? {
        info!("The coordinator of the update of efbX started");
        update::run_coordinator(&request)?;
        return Ok(());
    }

    // The original connector waits for the process of the previous run before
    // it takes the mutex of the single instance, so that the two processes
    // never write the same files at the same time.
    if let Some(target) = update::restart_wait_target(arguments.iter().cloned()) {
        info!(
            process = target,
            "Waiting for the previous efbX process to leave"
        );
        if let Err(error) = update::wait_for_restart(target) {
            tracing::error!(%error, "efbX could not finish restarting");
            return Err(error.into());
        }
    }

    // The original launcher waits for the installer to release its lock before
    // it starts the application again after an update.
    if arguments
        .iter()
        .any(|argument| argument == update::AFTER_UPDATE_ARGUMENT)
    {
        info!("Waiting for the installer of efbX to release its lock");
        if let Err(error) = update::wait_for_installer_release(std::time::Duration::from_secs(120))
        {
            tracing::error!(%error, "The installer of efbX did not release its lock");
            return Err(error.into());
        }
    }

    let _single_instance = SingleInstanceGuard::acquire(SINGLE_INSTANCE_NAME).map_err(|error| {
        tracing::error!(%error, "OpenEFB could not acquire the single-instance mutex");
        error
    })?;

    let bind_addr = std::net::SocketAddr::from(([0, 0, 0, 0], openefb_server::CONNECTOR_PORT));
    let frontend_root = frontend_root();
    if let Some(frontend_root) = frontend_root.as_ref() {
        info!(path = %frontend_root.display(), "OpenEFB frontend root selected");
    } else {
        info!("OpenEFB frontend root was not found; serving the development placeholder");
    }
    // The original reports the version of its own executable in
    // `/efbx/version`. The port serves the frontend of the installed
    // application and reports the version of that application.
    let installed_version = openefb_server::installed_efbx_version(frontend_root.as_deref());
    let remote_frontend_origin = std::env::var("OPENEFB_ORIGIN_FRONTEND")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let mut server = spawn_server(ServerConfig {
        bind_addr,
        app_name: APP_NAME,
        app_version: APP_VERSION,
        frontend_root: frontend_root.clone(),
        remote_frontend_origin,
    })?;
    server.set_oauth_user_data_root(user_data_root());
    if let Some(version) = installed_version.as_deref() {
        info!(
            version,
            "The version of the installed efbX application was read"
        );
        server.set_installed_version(Some(version));
    }
    let app_data_root = openefb_server::default_app_data_root();
    server.set_app_data_root(Some(app_data_root.clone()));

    // The original connector loads the airport dataset from the cache of the
    // account and downloads it when the cache belongs to an older cycle.
    server.set_airport_cache(openefb_server::AirportCache::in_app_data(&app_data_root));
    server.start_airport_load();

    // The original connector loads the runway dataset from the cache of the
    // account and downloads it when the cache belongs to an older cycle.
    server.set_runway_cache(openefb_server::RunwayCache::in_app_data(&app_data_root));
    server.start_runway_load();

    // The original connector opens the SimConnect session as soon as it
    // starts and reconnects whenever the simulator appears.
    if let Err(error) = server.start_simulator() {
        warn!(%error, "The SimConnect adapter could not be started");
    }

    // The report of the update check of the coordinator. The original
    // launcher installs the update before it starts the connector, so the
    // port keeps the report and shows it in the window of the shell.
    let mut update_report: Option<UpdateReport> = None;
    let mut update_installer: Option<PathBuf> = None;
    // The bootstrap of the installed frontend tree. The original refetches
    // missing base application folders and downloads the startup page before
    // it starts serving.
    let bootstrap_root: Option<PathBuf>;
    let mut bootstrap_stream: Option<String> = None;
    let mut bootstrap_valid = false;
    let privacy_consent_path = app_data_root.join("PrivacyConsent.json");
    match restore_session(installed_version.as_deref(), Some(&privacy_consent_path)) {
        Some(restored) => {
            let service = Arc::clone(&restored.service);
            bootstrap_stream = service.app_stream();
            bootstrap_valid = restored.session.is_some();
            bootstrap_root = frontend_root.clone();
            // The frontend asks the connector to refresh the catalogue of the
            // installed applications.
            server.set_session_service(Arc::clone(&restored.service));
            if let Some(session) = restored.session.as_ref() {
                info!(user_id = %session.user_id, "The efbX account session was restored");
                server.apply_session(session, &restored.catalogue)?;
                // The original reports the user group of the version check in
                // the simulator status.
                server.set_user_group(restored.user_group);
                // The original names the stream of the startup page that it
                // downloaded for the account.
                server.set_loaded_shell_stream(service.app_stream().as_deref());
            } else if let Some(failure) = restored.failure {
                info!(failure, "The efbX account session is not available");
                server.set_session_failure(failure);
            }
            update_report = restored.update.clone();
            if let Some(installer) = restored.installer.as_ref() {
                info!(
                    path = %installer.display(),
                    "The verified installer of the update is ready"
                );
                update_installer = Some(installer.clone());
            }
        }
        None => {
            server.set_session_failure("sign_in_required");
            bootstrap_root = frontend_root.clone();
        }
    }

    // Bootstrap the installed frontend tree before the WebView opens. Every
    // step is best effort: a missing service or a failed download leaves the
    // tree as it is instead of aborting the startup.
    if let Some(root) = bootstrap_root.as_deref() {
        if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            runtime.block_on(async {
                server.ensure_login_page(root).await;
                server
                    .download_index_page(root, bootstrap_stream.as_deref(), bootstrap_valid)
                    .await;
                if let Some(stream) = bootstrap_stream.as_deref() {
                    server.ensure_base_apps(root, stream).await;
                }
            });
        } else {
            tracing::warn!("The frontend bootstrap runtime could not be created");
        }
    }

    // The original launcher hands the update over to the coordinator and
    // leaves the application. The coordinator runs the installer of efbX and
    // starts the application again. The port keeps the same steps.
    if let Some(installer) = update_installer.as_ref() {
        match update::hand_over(installer, startup_mode.argument()) {
            Ok(()) => {
                info!("The update of efbX was handed over to the coordinator");
                return Ok(());
            }
            Err(error) => {
                warn!(
                    %error,
                    "The update of efbX could not be handed over to the coordinator"
                );
            }
        }
    }

    let update_report = Rc::new(update_report);

    // The original starts without a window when Windows starts efbX in the
    // host mode. The port keeps the connector alive and serves the frontend
    // of the pilot without opening a window of its own.
    if startup_mode == StartupMode::Host {
        info!("OpenEFB started in the host mode; no window was opened");
    }

    // The original connector loads the aircraft profiles when it starts.
    // The catalogue decides which route the fuel and the payload adapters
    // use for the loaded aircraft.
    server.load_aircraft_profiles(frontend_root.as_deref());

    // The original scans the package folders of the simulators when it
    // starts, so the frontend can ask for the installed aircraft.
    server.start_installed_aircraft_scan();

    info!(address = %server.local_addr, "OpenEFB server listening");
    let server_addr = Rc::new(server.local_addr.to_string());
    // The connector and the window of efbX live in different threads, so the
    // commands of the window travel through a shared control that the shell
    // of the port polls.
    let gui = server.gui_control();

    // The original connector opens the dialogs of the file system in the
    // window of efbX. The port opens them in the window of the shell, because
    // the connector has no window of its own.
    #[cfg(windows)]
    let picker = {
        let picker = ShellPathPicker::new();
        server.set_path_picker(Arc::clone(&picker) as Arc<dyn openefb_server::PathPicker>);
        picker
    };

    application().run(move |cx| {
        poll_gui_commands(cx, gui.clone());

        if startup_mode == StartupMode::Host {
            // The host mode of the original keeps the connector running in
            // the tray of Windows without opening the window of efbX.
            return;
        }
        let bounds = Bounds::centered(None, size(px(1100.0), px(720.0)), cx);
        let update_report = Rc::clone(&update_report);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("efbX".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                let server_addr = server_addr.clone();
                let update_report = Rc::clone(&update_report);
                #[cfg(windows)]
                let picker = Arc::clone(&picker);
                cx.new(move |cx| {
                    #[cfg(windows)]
                    {
                        ShellView::new(
                            window,
                            cx,
                            (*server_addr).clone(),
                            update_report.as_ref().clone(),
                            picker,
                        )
                    }

                    #[cfg(not(windows))]
                    {
                        let _ = window;
                        ShellView {
                            server_addr: (*server_addr).clone(),
                            update: update_report.as_ref().clone(),
                        }
                    }
                })
            },
        )
        .detach_and_log_err(cx);

        cx.activate(true);
    });

    Ok(())
}

/// The time that the shell waits between two polls of the commands of the
/// connector.
const GUI_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

/// Polls the commands that the connector of efbX sends to the window.
///
/// The original connector owns the window of efbX and closes it itself when
/// the frontend asks for it. The port splits the connector and the window, so
/// the shell carries the commands out:
///
/// - The window closes and the connector keeps running, like the host mode of
///   the original.
/// - The application starts again and this instance leaves, like the restart
///   of the original.
fn poll_gui_commands(cx: &mut gpui::App, gui: openefb_server::GuiControl) {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(GUI_POLL_INTERVAL).await;
            let Some(command) = gui.take() else {
                continue;
            };
            match command {
                openefb_server::GuiCommand::KillGui => {
                    info!("The window of efbX was closed through the API of the connector");
                    cx.update(|app| {
                        // The original keeps the connector in its host mode
                        // after the window closes, so the port keeps the
                        // process alive as well.
                        app.set_quit_mode(gpui::QuitMode::Explicit);
                        for window in app.windows() {
                            let _ = window.update(&mut *app, |_, window, _| window.remove_window());
                        }
                    });
                }
                openefb_server::GuiCommand::Restart => {
                    info!("efbX is starting again after a request of the frontend");
                    if let Err(error) = update::restart_after_request() {
                        tracing::error!(%error, "efbX could not start itself again");
                    }
                    cx.update(|app| app.quit());
                }
                openefb_server::GuiCommand::Shutdown => {
                    info!("efbX is shutting down after a request of the frontend");
                    cx.update(|app| app.quit());
                }
            }
        }
    })
    .detach();
}
