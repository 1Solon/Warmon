//! Platform-specific GPUI overlay presentation hooks (`M4.3`, `05-overlays-ocr-and-capture.md`):
//! - Windows (`#[cfg(windows)]`): salvaged Win32 `HWND` `SetWindowLongPtrW` hooks preserving
//!   `WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED`, toggling `WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`
//!   (never calling `UpdateLayeredWindow` / `SetLayeredWindowAttributes`).
//! - Linux (`#[cfg(target_os = "linux")]`): 3-tier presentation selector (`WaylandLayerShell`,
//!   `X11ManagedOverlay` with `XShape` click-through, GNOME `DegradedCompanion` Companion HUD).

#![cfg_attr(windows, allow(unsafe_code))]

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PresentationTier {
    Win32Topmost,
    WaylandLayerShell,
    X11ManagedOverlay,
    DegradedCompanion,
}

impl PresentationTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Win32Topmost => "Win32Topmost",
            Self::WaylandLayerShell => "WaylandLayerShell",
            Self::X11ManagedOverlay => "X11ManagedOverlay",
            Self::DegradedCompanion => "DegradedCompanion",
        }
    }

    pub fn supports_click_through(self) -> bool {
        !matches!(self, Self::DegradedCompanion)
    }

    pub fn supports_always_on_top_pin(self) -> bool {
        matches!(self, Self::Win32Topmost | Self::X11ManagedOverlay)
    }
}

/// Detect the active OS overlay presentation tier honestly (no faked pin/overlay claims on GNOME).
pub fn detect_presentation_tier() -> PresentationTier {
    if cfg!(windows) {
        return PresentationTier::Win32Topmost;
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if desktop.contains("gnome") {
            return PresentationTier::DegradedCompanion;
        }
        return PresentationTier::WaylandLayerShell;
    }
    if std::env::var_os("DISPLAY").is_some() {
        return PresentationTier::X11ManagedOverlay;
    }
    PresentationTier::DegradedCompanion
}

#[cfg(windows)]
pub mod win32 {
    use std::ffi::c_void;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, HTCAPTION, HWND_TOPMOST, SW_HIDE, SW_SHOWNA,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_NCLBUTTONDOWN, WS_EX_APPWINDOW,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };

    #[inline]
    fn to_hwnd(raw: isize) -> HWND {
        HWND(raw as *mut c_void)
    }

    pub fn read_ex_style(raw_hwnd: isize) -> u32 {
        // SAFETY: Querying extended style bits on a valid Win32 HWND.
        unsafe { GetWindowLongPtrW(to_hwnd(raw_hwnd), GWL_EXSTYLE) as u32 }
    }

    /// Initialize Win32 overlay styles while preserving `WS_EX_NOREDIRECTIONBITMAP` for DirectComposition.
    pub fn init_overlay_styles(raw_hwnd: isize, start_click_through: bool) -> u32 {
        let hwnd = to_hwnd(raw_hwnd);
        let mut next = read_ex_style(raw_hwnd)
            | WS_EX_LAYERED.0
            | WS_EX_TOPMOST.0
            | WS_EX_TOOLWINDOW.0
            | WS_EX_NOACTIVATE.0;
        next &= !WS_EX_APPWINDOW.0;
        if start_click_through {
            next |= WS_EX_TRANSPARENT.0;
        } else {
            next &= !WS_EX_TRANSPARENT.0;
        }
        // SAFETY: Applying non-activating topmost extended window style without changing DComp bitmap flags.
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next as isize);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        read_ex_style(raw_hwnd)
    }

    /// Toggle click-through dynamically keeping `WS_EX_LAYERED` intact so DWM never flashes.
    pub fn set_click_through(raw_hwnd: isize, click_through: bool) -> u32 {
        let hwnd = to_hwnd(raw_hwnd);
        let mut next =
            read_ex_style(raw_hwnd) | WS_EX_LAYERED.0 | WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0;
        if click_through {
            next |= WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0;
        } else {
            next &= !(WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0);
        }
        // SAFETY: Updating click-through bits on an owned GPUI overlay HWND.
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next as isize);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_NOZORDER,
            );
        }
        read_ex_style(raw_hwnd)
    }

    pub fn set_visible_no_activate(raw_hwnd: isize, visible: bool) {
        let hwnd = to_hwnd(raw_hwnd);
        // SAFETY: Showing/hiding owned GPUI overlay HWND without stealing focus.
        unsafe {
            if visible {
                let _ = ShowWindow(hwnd, SW_SHOWNA);
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            } else {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn begin_drag_move(raw_hwnd: isize) {
        let hwnd = to_hwnd(raw_hwnd);
        // SAFETY: Standard Win32 native drag-move initiation during interactive unlock.
        unsafe {
            let _ = ReleaseCapture();
            let _ = SendMessageW(
                hwnd,
                WM_NCLBUTTONDOWN,
                Some(WPARAM(HTCAPTION as usize)),
                Some(LPARAM(0)),
            );
        }
    }
}
