use std::error::Error;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{div, prelude::*, px, rgb, size, Bounds, Context, Window, WindowBounds, WindowOptions};
use gpui_platform::application;
use tracing::{info, warn};

use openefb_core::{SingleInstanceGuard, APP_NAME, APP_VERSION, SINGLE_INSTANCE_NAME};
use openefb_server::{
    spawn_server, AccountSessionConfig, AccountSessionService, AppCatalogueEntry,
    AuthenticatedSession, ServerConfig,
};

#[cfg(windows)]
mod webview;

#[cfg(windows)]
use webview::{HostState, WebViewHostHandle};

struct ShellView {
    #[cfg(windows)]
    webview_error: Option<String>,
    server_addr: String,
}

#[cfg(windows)]
impl ShellView {
    fn new(window: &mut Window, cx: &mut Context<Self>, server_addr: String) -> Self {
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
}

fn restore_session() -> Option<RestoredSession> {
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

        let user_group = service.user_group();
        Some(RestoredSession {
            service,
            session: Some(session),
            catalogue,
            user_group,
            failure: None,
        })
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init()
        .map_err(|error| std::io::Error::other(error.to_string()))?;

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
    let mut server = spawn_server(ServerConfig {
        bind_addr,
        app_name: APP_NAME,
        app_version: APP_VERSION,
        frontend_root: frontend_root.clone(),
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

    match restore_session() {
        Some(restored) => {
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
                server.set_loaded_shell_stream(restored.service.app_stream().as_deref());
            } else if let Some(failure) = restored.failure {
                info!(failure, "The efbX account session is not available");
                server.set_session_failure(failure);
            }
        }
        None => {
            server.set_session_failure("sign_in_required");
        }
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

    application().run(move |cx| {
        let bounds = Bounds::centered(None, size(px(1100.0), px(720.0)), cx);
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
                cx.new(move |cx| {
                    #[cfg(windows)]
                    {
                        ShellView::new(window, cx, (*server_addr).clone())
                    }

                    #[cfg(not(windows))]
                    {
                        let _ = window;
                        ShellView {
                            server_addr: (*server_addr).clone(),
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
