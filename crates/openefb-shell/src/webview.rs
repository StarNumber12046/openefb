use std::cell::RefCell;
use std::collections::HashMap;
use std::num::NonZeroIsize;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use gpui::{Size, Window};
use raw_window_handle::{
    HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
};
use tracing::warn;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings2;
use windows::core::{Interface, HSTRING, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, GetWindowLongPtrW, PostMessageW, SetWindowLongPtrW,
    GWLP_WNDPROC, WM_APP, WM_NCDESTROY, WNDPROC,
};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{
    PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows,
    WebViewExtWindows,
};

const WEBVIEW_USER_AGENT_MARKER: &str = "efbX-WebView";
const ORIGINAL_BROWSER_ARGUMENTS: &str =
    "--allow-running-insecure-content --autoplay-policy=no-user-gesture-required";

// These private window messages are handled by our HWND subclass. The attach
// message is deliberately processed from the Win32 message loop instead of a
// GPUI effect: creating WebView2 can synchronously deliver messages to the
// parent HWND, and GPUI cannot service those while it owns its App borrow.
const WM_OPENEFB_ATTACH: u32 = WM_APP + 0x50;
const WM_OPENEFB_RESIZE: u32 = WM_APP + 0x51;

#[derive(Debug)]
pub struct WebViewHostError(String);

impl WebViewHostError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for WebViewHostError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for WebViewHostError {}

type Result<T> = std::result::Result<T, WebViewHostError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostState {
    Starting,
    Ready,
    Failed,
}

#[derive(Debug, Clone)]
pub struct HostStatus {
    pub state: HostState,
    pub error: Option<String>,
}

pub type StatusCallback = Rc<dyn Fn(HostStatus)>;

struct LoadState {
    finished: bool,
    host: Option<Weak<WebViewHost>>,
    on_status: StatusCallback,
}

struct WindowHostState {
    original_wnd_proc: WNDPROC,
    target_url: String,
    pending_bounds: Option<(i32, i32)>,
    host: Option<Rc<WebViewHost>>,
    on_status: StatusCallback,
}

thread_local! {
    // Win32 window procedures are process-global functions, so keep the
    // per-window state in the UI thread's local storage. WebView2 and GPUI are
    // both used from this same thread.
    static WINDOW_HOSTS: RefCell<HashMap<isize, WindowHostState>> =
        RefCell::new(HashMap::new());
}

/// Controls the WebView2 child owned by a GPUI window.
///
/// The actual WebView is retained by the native window subclass and is
/// destroyed from `WM_NCDESTROY`, before the GPUI parent HWND is destroyed.
#[derive(Clone, Copy)]
pub struct WebViewHostHandle {
    hwnd: HWND,
}

impl WebViewHostHandle {
    pub fn attach(window: &Window, target_url: &str, on_status: StatusCallback) -> Result<Self> {
        let hwnd = window_hwnd(window)?;
        let bounds = physical_size(window.viewport_size(), window.scale_factor());
        install_subclass(hwnd, target_url, bounds, on_status)?;
        post_message(hwnd, WM_OPENEFB_ATTACH)?;

        Ok(Self { hwnd })
    }

    pub fn resize(&self, viewport_size: Size<gpui::Pixels>, scale_factor: f32) {
        let (width, height) = physical_size(viewport_size, scale_factor);
        let result = unsafe {
            PostMessageW(
                Some(self.hwnd),
                WM_OPENEFB_RESIZE,
                WPARAM(width as usize),
                LPARAM(height as isize),
            )
        };
        if let Err(error) = result {
            warn!(%error, "failed to schedule a WebView2 resize");
        }
    }
}

/// Owns the WebView2 child window and the persistent WebView2 profile used by
/// the desktop shell.
struct WebViewHost {
    webview: WebView,
    // Keep the context alive for as long as the WebView. On Windows the data
    // directory is read while the environment is created, but retaining it
    // keeps this adapter correct if Wry starts sharing more state through it.
    _context: WebContext,
    _load_state: Rc<RefCell<LoadState>>,
}

impl WebViewHost {
    fn create(
        parent: &impl HasWindowHandle,
        target_url: &str,
        bounds: (i32, i32),
        on_status: StatusCallback,
    ) -> Result<Rc<Self>> {
        let data_directory = webview_data_directory()?;
        std::fs::create_dir_all(&data_directory).map_err(|error| {
            WebViewHostError::new(format!(
                "failed to create WebView2 data directory {}: {error}",
                data_directory.display()
            ))
        })?;

        let mut context = WebContext::new(Some(data_directory));
        let load_state = Rc::new(RefCell::new(LoadState {
            finished: false,
            host: None,
            on_status,
        }));
        let callback_state = load_state.clone();

        let (width, height) = bounds;
        let builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_bounds(Rect {
                position: PhysicalPosition::new(0, 0).into(),
                size: PhysicalSize::new(width, height).into(),
            })
            .with_visible(false)
            .with_focused(false)
            .with_devtools(true)
            .with_additional_browser_args(ORIGINAL_BROWSER_ARGUMENTS)
            .with_on_page_load_handler(move |event, _url| {
                if !matches!(event, PageLoadEvent::Finished) {
                    return;
                }

                let (host, on_status) = {
                    let mut state = callback_state.borrow_mut();
                    state.finished = true;
                    (
                        state.host.as_ref().and_then(Weak::upgrade),
                        state.on_status.clone(),
                    )
                };

                if let Some(host) = host {
                    host.show();
                }
                notify_status(
                    &on_status,
                    HostStatus {
                        state: HostState::Ready,
                        error: None,
                    },
                );
            });

        // The original application changes the user agent before assigning the
        // initial Source. Build without a URL, update the actual WebView2 user
        // agent, and only then start navigation so the first request also
        // carries the marker.
        let webview = builder.build_as_child(parent).map_err(|error| {
            WebViewHostError::new(format!("failed to create WebView2: {error}"))
        })?;

        append_user_agent_marker(&webview)?;
        webview.load_url(target_url).map_err(|error| {
            WebViewHostError::new(format!("failed to load {target_url}: {error}"))
        })?;

        let host = Rc::new(Self {
            webview,
            _context: context,
            _load_state: load_state.clone(),
        });

        let finished = {
            let mut state = load_state.borrow_mut();
            state.host = Some(Rc::downgrade(&host));
            state.finished
        };
        if finished {
            host.show();
        }

        Ok(host)
    }

    fn resize(&self, width: i32, height: i32) {
        let bounds = Rect {
            position: PhysicalPosition::new(0, 0).into(),
            size: PhysicalSize::new(width, height).into(),
        };
        if let Err(error) = self.webview.set_bounds(bounds) {
            warn!(%error, "failed to resize the WebView2 child window");
        }
    }

    fn show(&self) {
        if let Err(error) = self.webview.set_visible(true) {
            warn!(%error, "failed to show the WebView2 child window");
            return;
        }

        if let Err(error) = self.webview.focus() {
            warn!(%error, "failed to focus the WebView2 child window");
        }
    }
}

fn install_subclass(
    hwnd: HWND,
    target_url: &str,
    bounds: (i32, i32),
    on_status: StatusCallback,
) -> Result<()> {
    let previous = unsafe { GetWindowLongPtrW(hwnd, GWLP_WNDPROC) };
    if previous == 0 {
        return Err(WebViewHostError::new(
            "failed to read the GPUI window procedure",
        ));
    }

    // SAFETY: GWLP_WNDPROC always contains a valid WNDPROC for a live HWND.
    let original_wnd_proc = unsafe { std::mem::transmute::<isize, WNDPROC>(previous) };
    let key = hwnd.0 as isize;

    WINDOW_HOSTS.with(|hosts| {
        let mut hosts = hosts.borrow_mut();
        if hosts.contains_key(&key) {
            return Err(WebViewHostError::new(
                "the GPUI window is already hosting a WebView2 child",
            ));
        }

        hosts.insert(
            key,
            WindowHostState {
                original_wnd_proc,
                target_url: target_url.to_owned(),
                pending_bounds: Some(bounds),
                host: None,
                on_status,
            },
        );
        Ok(())
    })?;

    let subclass = subclass_wnd_proc as *const () as isize;
    let replaced = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, subclass) };
    if replaced == 0 {
        WINDOW_HOSTS.with(|hosts| {
            hosts.borrow_mut().remove(&key);
        });
        return Err(WebViewHostError::new(
            "failed to install the WebView2 window procedure",
        ));
    }

    Ok(())
}

unsafe extern "system" fn subclass_wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let key = hwnd.0 as isize;
    let original_wnd_proc = WINDOW_HOSTS.with(|hosts| {
        hosts
            .borrow()
            .get(&key)
            .map(|state| state.original_wnd_proc)
    });

    let Some(original_wnd_proc) = original_wnd_proc else {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    };

    if message == WM_NCDESTROY {
        // Take the WebView out of the map but leave the state entry in place
        // while it is dropped. Dropping WebView2 may deliver nested messages
        // to this HWND, and those must still be forwarded to GPUI.
        let host = WINDOW_HOSTS.with(|hosts| {
            hosts
                .borrow_mut()
                .get_mut(&key)
                .and_then(|state| state.host.take())
        });
        drop(host);
        WINDOW_HOSTS.with(|hosts| {
            hosts.borrow_mut().remove(&key);
        });

        return unsafe { CallWindowProcW(original_wnd_proc, hwnd, message, wparam, lparam) };
    }

    match message {
        WM_OPENEFB_ATTACH => {
            handle_attach(hwnd);
            LRESULT(0)
        }
        WM_OPENEFB_RESIZE => {
            handle_resize(hwnd, wparam.0 as i32, lparam.0 as i32);
            LRESULT(0)
        }
        _ => unsafe { CallWindowProcW(original_wnd_proc, hwnd, message, wparam, lparam) },
    }
}

fn handle_attach(hwnd: HWND) {
    let key = hwnd.0 as isize;
    let Some((target_url, bounds, on_status)) = WINDOW_HOSTS.with(|hosts| {
        let hosts = hosts.borrow();
        let state = hosts.get(&key)?;
        Some((
            state.target_url.clone(),
            state.pending_bounds.unwrap_or((0, 0)),
            state.on_status.clone(),
        ))
    }) else {
        return;
    };

    notify_status(
        &on_status,
        HostStatus {
            state: HostState::Starting,
            error: None,
        },
    );

    let parent = HwndHandle(hwnd);
    match WebViewHost::create(&parent, &target_url, bounds, on_status.clone()) {
        Ok(host) => {
            let inserted = WINDOW_HOSTS.with(|hosts| {
                let mut hosts = hosts.borrow_mut();
                let Some(state) = hosts.get_mut(&key) else {
                    return false;
                };
                state.host = Some(host.clone());
                true
            });
            if !inserted {
                drop(host);
                notify_status(
                    &on_status,
                    HostStatus {
                        state: HostState::Failed,
                        error: Some("the GPUI window was destroyed during WebView2 startup".into()),
                    },
                );
            }
        }
        Err(error) => {
            notify_status(
                &on_status,
                HostStatus {
                    state: HostState::Failed,
                    error: Some(error.to_string()),
                },
            );
        }
    }
}

fn handle_resize(hwnd: HWND, width: i32, height: i32) {
    let key = hwnd.0 as isize;
    let host = WINDOW_HOSTS.with(|hosts| {
        hosts
            .borrow()
            .get(&key)
            .and_then(|state| state.host.clone())
    });

    if let Some(host) = host {
        host.resize(width, height);
    } else {
        WINDOW_HOSTS.with(|hosts| {
            if let Some(state) = hosts.borrow_mut().get_mut(&key) {
                state.pending_bounds = Some((width, height));
            }
        });
    }
}

fn notify_status(on_status: &StatusCallback, status: HostStatus) {
    on_status(status);
}

fn post_message(hwnd: HWND, message: u32) -> Result<()> {
    unsafe { PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0)) }.map_err(|error| {
        WebViewHostError::new(format!(
            "failed to post WebView2 window message {message}: {error}"
        ))
    })
}

pub(crate) fn window_hwnd(window: &Window) -> Result<HWND> {
    let raw = HasWindowHandle::window_handle(window).map_err(|error| {
        WebViewHostError::new(format!("failed to read the GPUI window handle: {error}"))
    })?;
    match raw.as_raw() {
        RawWindowHandle::Win32(handle) => Ok(HWND(handle.hwnd.get() as *mut core::ffi::c_void)),
        _ => Err(WebViewHostError::new(
            "the GPUI window does not expose a Win32 HWND",
        )),
    }
}

struct HwndHandle(HWND);

impl HasWindowHandle for HwndHandle {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        let hwnd = NonZeroIsize::new(self.0 .0 as isize).ok_or(HandleError::Unavailable)?;
        let raw = Win32WindowHandle::new(hwnd).into();
        // SAFETY: The raw handle points to the live GPUI parent HWND.
        unsafe { Ok(WindowHandle::borrow_raw(raw)) }
    }
}

fn physical_size(viewport_size: Size<gpui::Pixels>, scale_factor: f32) -> (i32, i32) {
    let width = (viewport_size.width.as_f32() * scale_factor)
        .round()
        .max(0.0) as i32;
    let height = (viewport_size.height.as_f32() * scale_factor)
        .round()
        .max(0.0) as i32;
    (width, height)
}

fn append_user_agent_marker(webview: &WebView) -> Result<()> {
    let core_webview = webview.webview();
    let settings = unsafe { core_webview.Settings() }.map_err(|error| {
        WebViewHostError::new(format!("failed to read WebView2 settings: {error}"))
    })?;
    let settings = settings.cast::<ICoreWebView2Settings2>().map_err(|error| {
        WebViewHostError::new(format!("WebView2 settings v2 are unavailable: {error}"))
    })?;

    let mut user_agent = PWSTR::null();
    unsafe { settings.UserAgent(&mut user_agent) }.map_err(|error| {
        WebViewHostError::new(format!("failed to read the WebView2 user agent: {error}"))
    })?;

    let current_user_agent = unsafe { user_agent.to_string() }.unwrap_or_default();
    if !user_agent.is_null() {
        unsafe { CoTaskMemFree(Some(user_agent.0.cast())) };
    }

    let updated_user_agent = format!("{current_user_agent} {WEBVIEW_USER_AGENT_MARKER}");
    unsafe { settings.SetUserAgent(&HSTRING::from(updated_user_agent)) }.map_err(|error| {
        WebViewHostError::new(format!("failed to update the WebView2 user agent: {error}"))
    })?;

    Ok(())
}

fn webview_data_directory() -> Result<PathBuf> {
    let local_app_data = std::env::var_os("LOCALAPPDATA").ok_or_else(|| {
        WebViewHostError::new("LOCALAPPDATA is not set; cannot locate the WebView2 profile")
    })?;

    Ok(PathBuf::from(local_app_data)
        .join("OpenEFB")
        .join("WebView2UserData"))
}

#[cfg(test)]
mod tests {
    use super::physical_size;
    use gpui::{px, size};

    #[test]
    fn converts_logical_viewport_size_to_physical_pixels() {
        let size = physical_size(size(px(800.0), px(600.0)), 1.5);

        assert_eq!(size, (1200, 900));
    }
}
