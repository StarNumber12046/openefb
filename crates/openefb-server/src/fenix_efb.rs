//! The hidden electronic flight bag of the Fenix aircraft.
//!
//! The original connector opens the electronic flight bag of the Fenix
//! aircraft in a hidden window of WebView2 and clicks the control that
//! imports the plan of SimBrief. The window belongs to the connector,
//! because the connector drives the aircraft and not the frontend.
//!
//! The port keeps the same contract behind the seam of this module, so
//! that the route of the import stays independent of the window itself.
//! The tests replace the driver with a double.

use std::sync::Arc;
use std::time::Duration;

#[cfg(windows)]
mod windows_driver;

#[cfg(windows)]
pub(crate) use windows_driver::WindowsFenixEfbDriver;

/// The failure of the hidden electronic flight bag.
#[derive(Debug)]
pub struct FenixEfbError {
    /// The text of the failure.
    pub detail: String,
    /// Whether the window did not become ready before the deadline.
    pub timed_out: bool,
}

impl FenixEfbError {
    /// A failure of the window.
    pub fn failed(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            timed_out: false,
        }
    }

    /// A window that did not become ready before the deadline.
    pub fn timeout(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            timed_out: true,
        }
    }
}

impl std::fmt::Display for FenixEfbError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.detail)
    }
}

impl std::error::Error for FenixEfbError {}

/// The future of an operation of the hidden electronic flight bag.
///
/// The trait of the importer is a trait object, so its operations return a
/// boxed future.
pub type FenixEfbFuture<'a, T> =
    std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The driver of the hidden electronic flight bag of the Fenix aircraft.
///
/// The original opens the electronic flight bag in a window of its own
/// thread, clicks the control of the import and clicks it again when the
/// aircraft did not apply the plan of SimBrief in time. The port keeps the
/// same three steps behind the seam of this trait.
pub trait FenixEfbImporter: Send + Sync {
    /// Opens the hidden electronic flight bag and clicks the control that
    /// imports the plan of SimBrief.
    ///
    /// The driver waits until the control was clicked or until the deadline
    /// of the import expired.
    fn start_import<'a>(
        &'a self,
        expected_aircraft_type: &'a str,
        deadline: Duration,
    ) -> FenixEfbFuture<'a, Result<(), FenixEfbError>>;

    /// Clicks the control of the import again.
    ///
    /// The original clicks the control again when the aircraft did not apply
    /// the plan of SimBrief within the first seconds of the import.
    fn retry_import<'a>(&'a self) -> FenixEfbFuture<'a, Result<(), FenixEfbError>>;

    /// Closes the hidden electronic flight bag.
    fn finish(&self);
}

/// The slot of the driver of the hidden electronic flight bag.
///
/// The slot lets the tests replace the window of the platform with a
/// double, and it lets the connector run without one.
#[derive(Clone, Default)]
pub struct FenixEfbSlot {
    driver: Arc<std::sync::RwLock<Option<Arc<dyn FenixEfbImporter>>>>,
}

impl FenixEfbSlot {
    /// Publishes the driver of the hidden electronic flight bag.
    pub fn set(&self, importer: Option<Arc<dyn FenixEfbImporter>>) {
        if let Ok(mut configured) = self.driver.write() {
            *configured = importer;
        }
    }

    /// The driver of the hidden electronic flight bag.
    pub fn importer(&self) -> Option<Arc<dyn FenixEfbImporter>> {
        self.driver.read().ok().and_then(|driver| driver.clone())
    }
}

/// The driver of the hidden electronic flight bag of the platform.
///
/// The original connector runs on Windows, so the port only opens the
/// hidden window there.
pub fn platform_importer() -> Option<Arc<dyn FenixEfbImporter>> {
    #[cfg(windows)]
    {
        Some(Arc::new(WindowsFenixEfbDriver::new()))
    }
    #[cfg(not(windows))]
    {
        None
    }
}
