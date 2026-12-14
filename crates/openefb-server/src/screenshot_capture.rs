//! The capture of the window of the simulator.
//!
//! The original connector captures the window of Microsoft Flight Simulator
//! with the Windows Graphics Capture API and writes the picture in the folder
//! of the screenshots of the account.
//!
//! The port draws the window with the `PrintWindow` function of the graphical
//! interface of Windows, which needs no additional runtime. The picture of a
//! window that hides itself stays black, exactly like the picture of the
//! original connector when the simulator refuses the capture.

use image::RgbImage;

/// The text of the title of the window of the simulator.
const SIMULATOR_TITLE: &str = "Microsoft Flight Simulator";

/// The flag that asks Windows to draw the whole window.
const RENDER_FULL_CONTENT: u32 = 0x0000_0002;

/// Captures the window of the simulator.
///
/// The answer holds the picture of the window. An answer of `None` means that
/// the connector did not find a visible window of the simulator or that the
/// capture failed.
pub(crate) fn capture_simulator_window() -> Option<RgbImage> {
    capture_simulator_window_impl()
}

/// Captures the window of the simulator on a platform that cannot draw it.
#[cfg(not(windows))]
fn capture_simulator_window_impl() -> Option<RgbImage> {
    None
}

/// Captures the window of the simulator with the graphical interface of
/// Windows.
#[cfg(windows)]
fn capture_simulator_window_impl() -> Option<RgbImage> {
    use std::ffi::c_void;

    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowTextW, IsWindowVisible,
    };

    unsafe extern "system" fn callback(window: HWND, parameter: LPARAM) -> BOOL {
        let found = &mut *(parameter.0 as *mut Option<HWND>);

        if !IsWindowVisible(window).as_bool() {
            return BOOL(1);
        }

        let mut title = [0_u16; 512];
        let length = GetWindowTextW(window, &mut title);
        if length <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&title[..length as usize]);
        if !title
            .to_lowercase()
            .contains(&SIMULATOR_TITLE.to_lowercase())
        {
            return BOOL(1);
        }

        *found = Some(window);
        BOOL(0)
    }

    let mut found: Option<HWND> = None;
    unsafe {
        let _ = EnumWindows(
            Some(callback),
            LPARAM(&mut found as *mut Option<HWND> as isize),
        );
    }
    let window = found?;

    let mut bounds = RECT::default();
    unsafe {
        if GetWindowRect(window, &mut bounds).is_err() {
            return None;
        }
    }
    let width = bounds.right - bounds.left;
    let height = bounds.bottom - bounds.top;
    if width <= 0 || height <= 0 {
        return None;
    }

    unsafe {
        let screen = CreateCompatibleDC(None);

        let mut information = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // The negative height asks for an image that begins at the
                // top left corner of the picture.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(
            Some(screen),
            &mut information as *mut BITMAPINFO,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        ) else {
            let _ = DeleteDC(screen);
            return None;
        };
        let previous = SelectObject(screen, bitmap.into());

        let drawn = PrintWindow(window, screen, PRINT_WINDOW_FLAGS(RENDER_FULL_CONTENT)).as_bool();

        SelectObject(screen, previous);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(screen);

        if !drawn || bits.is_null() {
            return None;
        }

        let length = width as usize * height as usize * 4;
        let pixels = std::slice::from_raw_parts(bits as *const u8, length);
        let mut picture = RgbImage::new(width as u32, height as u32);
        for (index, pixel) in picture.pixels_mut().enumerate() {
            let offset = index * 4;
            // The bits of a DIB of 32 bits hold the blue, the green and the
            // red channel in this order.
            pixel.0 = [pixels[offset + 2], pixels[offset + 1], pixels[offset]];
        }
        Some(picture)
    }
}

#[cfg(test)]
mod tests {
    use super::capture_simulator_window;

    #[test]
    fn survives_a_missing_simulator() {
        // The test runs without the simulator, so the capture reports that it
        // did not find a window instead of failing.
        let _ = capture_simulator_window();
    }
}
