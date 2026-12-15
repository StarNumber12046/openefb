//! The hidden electronic flight bag of the Fenix aircraft on Windows.
//!
//! The original connector opens the electronic flight bag of the Fenix
//! aircraft in a hidden window of WebView2 and clicks the control that
//! imports the plan of SimBrief. The window lives on its own thread with
//! its own message loop, because the window of WebView2 belongs to the
//! thread that created it.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW, RegisterClassW,
    TranslateMessage, MSG, PM_REMOVE, WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPED,
};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{
    NewWindowResponse, PageLoadEvent, PermissionResponse, Rect, WebContext, WebView,
    WebViewBuilder, WebViewExtWindows,
};

use super::{FenixEfbError, FenixEfbImporter};

/// The address of the electronic flight bag of the Fenix aircraft.
const FENIX_EFB_URL: &str = "http://127.0.0.1:8083/#/efb/fenix";

/// The pause between two attempts of the control of the import.
const CLICK_INTERVAL: Duration = Duration::from_millis(250);

/// The time that the script of the control of the import may take.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(10);

/// The driver of the hidden electronic flight bag of the Fenix aircraft.
pub(crate) struct WindowsFenixEfbDriver {
    session: Arc<Mutex<Option<Session>>>,
}

/// The window of the electronic flight bag and the thread that owns it.
struct Session {
    commands: Sender<Command>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// A command of the thread of the hidden electronic flight bag.
enum Command {
    /// Open the window and click the control of the import.
    Start {
        aircraft_type: String,
        deadline: Duration,
        reply: Sender<Result<(), FenixEfbError>>,
    },
    /// Click the control of the import again.
    Retry {
        reply: Sender<Result<(), FenixEfbError>>,
    },
    /// Close the window.
    Stop,
}

impl WindowsFenixEfbDriver {
    /// Builds a driver.
    pub(crate) fn new() -> Self {
        Self {
            session: Arc::new(Mutex::new(None)),
        }
    }

    /// Closes the hidden electronic flight bag and waits for its thread.
    fn finish_session(session: &Arc<Mutex<Option<Session>>>) {
        let taken = session.lock().ok().and_then(|mut guard| guard.take());
        let Some(mut session) = taken else {
            return;
        };
        let _ = session.commands.send(Command::Stop);
        if let Some(thread) = session.thread.take() {
            let _ = thread.join();
        }
    }
}

impl FenixEfbImporter for WindowsFenixEfbDriver {
    fn start_import<'a>(
        &'a self,
        expected_aircraft_type: &'a str,
        deadline: Duration,
    ) -> super::FenixEfbFuture<'a, Result<(), FenixEfbError>> {
        let aircraft_type = expected_aircraft_type.to_owned();
        let session = Arc::clone(&self.session);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                // The original opens a new window for every import, so the
                // port closes the window of the previous import first.
                Self::finish_session(&session);
                let (commands, answers) = mpsc::channel();
                let thread = std::thread::Builder::new()
                    .name("Fenix native EFB import".to_owned())
                    .spawn(move || run(answers))
                    .map_err(|error| {
                        FenixEfbError::failed(format!(
                            "the thread of the hidden Fenix EFB could not be started: {error}"
                        ))
                    })?;
                if let Ok(mut guard) = session.lock() {
                    *guard = Some(Session {
                        commands: commands.clone(),
                        thread: Some(thread),
                    });
                }
                let (reply, results) = mpsc::channel();
                commands
                    .send(Command::Start {
                        aircraft_type,
                        deadline,
                        reply,
                    })
                    .map_err(|_| {
                        FenixEfbError::failed("the hidden Fenix EFB ended unexpectedly.")
                    })?;
                results.recv().map_err(|_| {
                    FenixEfbError::failed("the hidden Fenix EFB ended unexpectedly.")
                })?
            })
            .await
            .map_err(|error| {
                FenixEfbError::failed(format!(
                    "the import of the hidden Fenix EFB failed: {error}"
                ))
            })?
        })
    }

    fn retry_import<'a>(&'a self) -> super::FenixEfbFuture<'a, Result<(), FenixEfbError>> {
        let session = Arc::clone(&self.session);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let (reply, answers) = mpsc::channel();
                let command = Command::Retry { reply };
                let sender = {
                    let mut guard = session
                        .lock()
                        .map_err(|_| FenixEfbError::failed("the hidden Fenix EFB is locked."))?;
                    let Some(session) = guard.as_mut() else {
                        return Err(FenixEfbError::failed("the hidden Fenix EFB is not open."));
                    };
                    session.commands.clone()
                };
                sender.send(command).map_err(|_| {
                    FenixEfbError::failed("the hidden Fenix EFB ended unexpectedly.")
                })?;
                answers.recv().map_err(|_| {
                    FenixEfbError::failed("the hidden Fenix EFB ended unexpectedly.")
                })?
            })
            .await
            .map_err(|error| {
                FenixEfbError::failed(format!(
                    "the import of the hidden Fenix EFB failed: {error}"
                ))
            })?
        })
    }

    fn finish(&self) {
        Self::finish_session(&self.session);
    }
}

impl Drop for WindowsFenixEfbDriver {
    fn drop(&mut self) {
        Self::finish_session(&self.session);
    }
}

/// The thread of the hidden electronic flight bag.
fn run(commands: Receiver<Command>) {
    // The window of WebView2 belongs to the thread that created it, so the
    // thread initializes the apartment of COM before it opens the window.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let mut window = None;
    let mut webview = None;

    loop {
        match commands.recv_timeout(Duration::from_millis(20)) {
            Ok(Command::Start {
                aircraft_type,
                deadline,
                reply,
            }) => {
                let result = match open_window(&mut window, &mut webview) {
                    Ok(()) => match webview.as_ref() {
                        Some(webview) => click_import(webview, &aircraft_type, deadline),
                        None => Err(FenixEfbError::failed("the hidden Fenix EFB is not open.")),
                    },
                    Err(error) => Err(error),
                };
                let _ = reply.send(result);
            }
            Ok(Command::Retry { reply }) => {
                let result = match webview.as_ref() {
                    Some(webview) => retry_import(webview),
                    None => Err(FenixEfbError::failed("the hidden Fenix EFB is not open.")),
                };
                let _ = reply.send(result);
            }
            Ok(Command::Stop) => break,
            Err(RecvTimeoutError::Timeout) => pump_messages(),
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    // The window of WebView2 has to be destroyed on the thread that created
    // it, so the window is dropped before the thread ends.
    drop(webview);
    if let Some(window) = window {
        unsafe {
            let _ = DestroyWindow(window);
        }
    }
    if com {
        unsafe { CoUninitialize() };
    }
}

/// Opens the hidden window of the electronic flight bag.
fn open_window(
    window: &mut Option<HWND>,
    webview: &mut Option<WebView>,
) -> Result<(), FenixEfbError> {
    if webview.is_some() {
        return Ok(());
    }

    let parent = match window {
        Some(parent) => *parent,
        None => {
            let parent = create_hidden_window()?;
            *window = Some(parent);
            parent
        }
    };

    // The original keeps the profile of the hidden window in the folder of
    // the application, so the session of the electronic flight bag survives
    // the import.
    let mut context = WebContext::new(Some(profile_folder()));
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_bounds(Rect {
            position: PhysicalPosition::new(0, 0).into(),
            size: PhysicalSize::new(1280, 900).into(),
        })
        .with_visible(false)
        .with_focused(false)
        .with_navigation_handler(|url| is_fenix_efb_url(&url))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_permission_handler(|_| PermissionResponse::Deny)
        .with_on_page_load_handler(|event, _url| {
            if matches!(event, PageLoadEvent::Finished) {
                tracing::info!("The hidden Fenix EFB finished loading");
            }
        });

    let view = builder
        .build_as_child(&ParentHandle(parent))
        .map_err(|error| {
            FenixEfbError::failed(format!(
                "the hidden Fenix EFB could not be created: {error}"
            ))
        })?;
    disable_script_dialogs(&view)?;
    view.load_url(FENIX_EFB_URL).map_err(|error| {
        FenixEfbError::failed(format!("the hidden Fenix EFB could not be opened: {error}"))
    })?;
    *webview = Some(view);
    Ok(())
}

/// Refuses the dialogs of the scripts of the page.
///
/// The original disables the dialogs of the scripts, because the scripts of
/// the electronic flight bag of the aircraft would block the import.
fn disable_script_dialogs(webview: &WebView) -> Result<(), FenixEfbError> {
    let core = webview.webview();
    let settings = unsafe { core.Settings() }.map_err(|error| {
        FenixEfbError::failed(format!(
            "the settings of the hidden Fenix EFB are unknown: {error}"
        ))
    })?;
    unsafe { settings.SetAreDefaultScriptDialogsEnabled(false) }.map_err(|error| {
        FenixEfbError::failed(format!(
            "the dialogs of the scripts of the hidden Fenix EFB could not be disabled: {error}"
        ))
    })
}

/// Clicks the control of the import of the plan of SimBrief.
///
/// The original waits for the electronic flight bag to name the aircraft,
/// dismisses the announcement of the aircraft and clicks the control that
/// imports the plan of SimBrief.
fn click_import(
    webview: &WebView,
    aircraft_type: &str,
    deadline: Duration,
) -> Result<(), FenixEfbError> {
    let script = click_script(aircraft_type);
    let expires = Instant::now() + deadline;
    let mut last_state = String::new();
    loop {
        if Instant::now() >= expires {
            return Err(FenixEfbError::timeout(
                "The hidden Fenix EFB did not become ready for import within 90 seconds. Import in the native Fenix EFB, then retry ORDER.",
            ));
        }
        let state = execute_script(webview, &script)?;
        if state != last_state {
            tracing::info!(
                state = %state,
                aircraft = %aircraft_type,
                "The hidden Fenix EFB reported the state of the import"
            );
            last_state = state.clone();
        }
        match state.as_str() {
            "clicked" => return Ok(()),
            "wrong-origin" => return Err(FenixEfbError::failed("Fenix EFB changed origin.")),
            _ => {}
        }
        std::thread::sleep(CLICK_INTERVAL);
    }
}

/// Clicks the control of the import of the plan of SimBrief again.
fn retry_import(webview: &WebView) -> Result<(), FenixEfbError> {
    let script = retry_script();
    loop {
        let state = execute_script(webview, &script)?;
        match state.as_str() {
            "dismissed-popup" => {
                std::thread::sleep(Duration::from_millis(500));
            }
            "wrong-origin" => return Err(FenixEfbError::failed("Fenix EFB changed origin.")),
            _ => return Ok(()),
        }
    }
}

/// Runs a script in the hidden electronic flight bag and reads its answer.
fn execute_script(webview: &WebView, script: &str) -> Result<String, FenixEfbError> {
    let (sender, answers) = mpsc::channel();
    webview
        .evaluate_script_with_callback(script, move |answer| {
            let _ = sender.send(answer);
        })
        .map_err(|error| {
            FenixEfbError::failed(format!("the hidden Fenix EFB refused the script: {error}"))
        })?;

    let expires = Instant::now() + SCRIPT_TIMEOUT;
    loop {
        match answers.try_recv() {
            Ok(answer) => {
                return serde_json::from_str::<String>(&answer).map_err(|_| {
                    FenixEfbError::failed("the hidden Fenix EFB returned an unexpected answer.")
                })
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err(FenixEfbError::failed(
                    "the hidden Fenix EFB ended the script.",
                ))
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
        if Instant::now() >= expires {
            return Err(FenixEfbError::timeout(
                "the hidden Fenix EFB did not answer the script.",
            ));
        }
        pump_messages();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The script that clicks the control of the import of the plan of
/// SimBrief.
///
/// The original dismisses the announcement of the aircraft, waits for the
/// page of the electronic flight bag to name the aircraft and clicks the
/// control that imports the plan of SimBrief.
fn click_script(aircraft_type: &str) -> String {
    let expected = serde_json::to_string(aircraft_type).unwrap_or_else(|_| "\"\"".to_owned());
    format!(
        r#"(() => {{
  if (location.origin !== 'http://127.0.0.1:8083') return 'wrong-origin';
  if (window.__efbxNativeImportClicked) return 'clicked';
  const expectedType = {expected};
  const visibleLeafAction = labels => {{
    const candidates = [...document.querySelectorAll('button, [role="button"], div')].filter(el => {{
      const style = getComputedStyle(el);
      return labels.has((el.textContent || '').trim().replace(/\s+/g, ' ').toLowerCase()) &&
        !el.disabled && el.getAttribute('aria-disabled') !== 'true' &&
        el.getClientRects().length && style.visibility !== 'hidden' && style.display !== 'none';
    }});
    return candidates.find(el => !candidates.some(other => other !== el && el.contains(other)));
  }};
  // Fenix can cover My Flights with a full-screen announcement.
  // Clear it before inspecting or invoking any import controls.
  const dismiss = visibleLeafAction(new Set(['dismiss']));
  if (dismiss) {{
    window.__efbxAircraftReadySince = 0;
    dismiss.click();
    return 'dismissed-popup';
  }}
  // Fenix's My Flights header binds to aircraftState.aircraftType.title.
  // Wait for that page-local configuration, not only the import button.
  const aircraftLabel = document.querySelector('app-my-flight-tab .slide-title .col');
  const displayedType = (aircraftLabel?.textContent || '').trim().toUpperCase();
  if (displayedType !== expectedType) {{
    window.__efbxAircraftReadySince = 0;
    return 'waiting-aircraft:' + (displayedType || 'unknown') + '/' + expectedType;
  }}
  if (!window.__efbxAircraftReadySince) window.__efbxAircraftReadySince = performance.now();
  if (performance.now() - window.__efbxAircraftReadySince < 1000) return 'settling-aircraft:' + displayedType;
  const labels = new Set(['tap to import from simbrief', 'reimport from simbrief']);
  const el = visibleLeafAction(labels);
  if (!el) return 'waiting';
  window.__efbxNativeImportClicked = true;
  el.click();
  return 'clicked';
}})()"#
    )
}

/// The script that clicks the control of the import of the plan of SimBrief
/// again.
fn retry_script() -> String {
    r#"(() => {
  if (location.origin !== 'http://127.0.0.1:8083') return 'wrong-origin';
  const visibleLeafAction = labels => {
    const candidates = [...document.querySelectorAll('button, [role="button"], div')].filter(el => {
      const style = getComputedStyle(el);
      return labels.has((el.textContent || '').trim().replace(/\s+/g, ' ').toLowerCase()) &&
        !el.disabled && el.getAttribute('aria-disabled') !== 'true' &&
        el.getClientRects().length && style.visibility !== 'hidden' && style.display !== 'none';
    });
    return candidates.find(el => !candidates.some(other => other !== el && el.contains(other)));
  };
  const dismiss = visibleLeafAction(new Set(['dismiss']));
  if (dismiss) {
    dismiss.click();
    return 'dismissed-popup';
  }
  const labels = new Set(['tap to import from simbrief', 'reimport from simbrief']);
  const el = visibleLeafAction(labels);
  if (!el) return 'waiting';
  el.click();
  return 'clicked';
})()"#
        .to_owned()
}

/// Whether the address belongs to the electronic flight bag of the Fenix
/// aircraft.
fn is_fenix_efb_url(url: &str) -> bool {
    let Ok(url) = url::Url::parse(url) else {
        return false;
    };
    url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port_or_known_default() == Some(8083)
}

/// The folder of the profile of the hidden electronic flight bag.
fn profile_folder() -> std::path::PathBuf {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    root.join("efbX").join("FenixNativeImportWebView")
}

/// Creates the hidden window that owns the electronic flight bag.
fn create_hidden_window() -> Result<HWND, FenixEfbError> {
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|error| {
            FenixEfbError::failed(format!("the module of the process is unknown: {error}"))
        })?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(hidden_window_procedure),
            hInstance: HINSTANCE(instance.0),
            lpszClassName: w!("OpenEFBFenixEfb"),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            // The class of the window stays registered for the lifetime of
            // the process, so a second import finds it already there.
            let error = windows::Win32::Foundation::GetLastError();
            if error != windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS {
                return Err(FenixEfbError::failed(format!(
                    "the class of the hidden window could not be registered: {error:?}"
                )));
            }
        }
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("OpenEFBFenixEfb"),
            w!("efbX Fenix EFB"),
            WS_OVERLAPPED,
            0,
            0,
            1280,
            900,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|error| {
            FenixEfbError::failed(format!("the hidden window could not be created: {error}"))
        })
    }
}

/// The window procedure of the hidden window.
///
/// The original uses a form without a border, so the window procedure only
/// has to forward the messages to the default procedure of Windows.
unsafe extern "system" fn hidden_window_procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// The hidden window that owns the electronic flight bag.
struct ParentHandle(HWND);

impl raw_window_handle::HasWindowHandle for ParentHandle {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let handle = std::num::NonZeroIsize::new(self.0 .0 as isize)
            .ok_or(raw_window_handle::HandleError::Unavailable)?;
        let raw = raw_window_handle::Win32WindowHandle::new(handle).into();
        // SAFETY: The raw handle points to the live hidden window.
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(raw) })
    }
}

/// Delivers the messages of the window of WebView2.
fn pump_messages() {
    unsafe {
        let mut message = MSG::default();
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            let _ = DispatchMessageW(&message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{click_script, is_fenix_efb_url, retry_script};

    #[test]
    fn accepts_only_the_electronic_flight_bag_of_the_aircraft() {
        assert!(is_fenix_efb_url("http://127.0.0.1:8083/#/efb/fenix"));
        assert!(is_fenix_efb_url("http://127.0.0.1:8083/"));
        assert!(!is_fenix_efb_url("http://127.0.0.1:8084/"));
        assert!(!is_fenix_efb_url("https://127.0.0.1:8083/"));
        assert!(!is_fenix_efb_url("http://localhost:8083/"));
    }

    #[test]
    fn writes_the_type_of_the_aircraft_into_the_script() {
        let script = click_script("A320");
        assert!(script.contains(r#"const expectedType = "A320";"#));
        assert!(script.contains("tap to import from simbrief"));
        assert!(script.contains("reimport from simbrief"));
    }

    #[test]
    fn clicks_the_control_of_the_import_again() {
        let script = retry_script();
        assert!(script.contains("tap to import from simbrief"));
        assert!(script.contains("dismissed-popup"));
    }
}
