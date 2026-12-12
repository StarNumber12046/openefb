use std::error::Error;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{div, prelude::*, px, rgb, size, Bounds, Context, Window, WindowBounds, WindowOptions};
use gpui_platform::application;
use tracing::info;

use openefb_core::{SingleInstanceGuard, APP_NAME, APP_VERSION, SINGLE_INSTANCE_NAME};
use openefb_server::{spawn_server, ServerConfig};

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
    let server = spawn_server(ServerConfig {
        bind_addr,
        app_name: APP_NAME,
        app_version: APP_VERSION,
        frontend_root,
    })?;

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
