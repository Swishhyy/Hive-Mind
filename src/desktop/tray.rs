//! Staying in the notification area, and keeping one window per workspace. Windows only.
//!
//! The window is hidden and shown with the system calls directly. A hidden window gets no
//! frames, so a command queued inside the app would never run to bring it back.

use anyhow::Result;
use eframe::egui;
use std::{
    path::Path,
    sync::atomic::{AtomicBool, AtomicIsize, Ordering},
};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND},
    System::Threading::{CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE},
    UI::WindowsAndMessaging::{AllowSetForegroundWindow, IsIconic, SetForegroundWindow, ShowWindow, ASFW_ANY, SW_HIDE, SW_RESTORE, SW_SHOW},
};

static QUIT: AtomicBool = AtomicBool::new(false);
/// The event another start signals to ask for this window.
static SHOW_EVENT: AtomicIsize = AtomicIsize::new(0);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// A name shared by every start of the app on one workspace.
fn name(workspace: &Path, client_only: bool) -> String {
    use sha2::{Digest, Sha256};
    let path = workspace.canonicalize().unwrap_or_else(|_| workspace.to_owned());
    let hash = Sha256::digest(path.to_string_lossy().to_lowercase().as_bytes());
    let short: String = hash.iter().take(8).map(|byte| format!("{byte:02x}")).collect();
    format!("Local\\HiveMind-{short}{}", if client_only { "-client" } else { "" })
}

/// True if this is the first window for the workspace. Otherwise the one already open has
/// been asked to show itself, and this start should end.
pub fn claim(workspace: &Path, client_only: bool) -> bool {
    let base = name(workspace, client_only);
    let (mutex, event) = (wide(&base), wide(&format!("{base}-show")));
    // The handles are kept until the process ends, which is what releases the name.
    unsafe {
        let held = CreateMutexW(std::ptr::null(), 0, mutex.as_ptr());
        if !held.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            let asked = OpenEventW(EVENT_MODIFY_STATE, 0, event.as_ptr());
            if !asked.is_null() {
                AllowSetForegroundWindow(ASFW_ANY);
                SetEvent(asked);
                return false;
            }
            return true;
        }
        SHOW_EVENT.store(CreateEventW(std::ptr::null(), 0, 0, event.as_ptr()) as isize, Ordering::SeqCst);
    }
    true
}

pub fn show(window: isize) {
    let window = window as HWND;
    unsafe {
        ShowWindow(window, if IsIconic(window) != 0 { SW_RESTORE } else { SW_SHOW });
        SetForegroundWindow(window);
    }
}

pub fn hide(window: isize) {
    unsafe { ShowWindow(window as HWND, SW_HIDE) };
}

/// Whether "Quit" was picked from the icon's menu.
pub fn quit_asked() -> bool {
    QUIT.load(Ordering::SeqCst)
}

/// Called once, as the window is created.
pub fn connect(window: isize, ctx: egui::Context) {
    let wake = ctx.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if event.id.0 == "quit" { QUIT.store(true, Ordering::SeqCst); }
        // Quitting shows the window too: it needs a frame to close properly.
        show(window);
        wake.request_repaint();
    }));
    let wake = ctx.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if matches!(event, TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }) {
            show(window);
            wake.request_repaint();
        }
    }));
    let event = SHOW_EVENT.load(Ordering::SeqCst);
    if event != 0 {
        std::thread::spawn(move || {
            while unsafe { WaitForSingleObject(event as _, INFINITE) } == 0 {
                show(window);
                ctx.request_repaint();
            }
        });
    }
}

/// The icon beside the clock. Dropping it removes it.
pub fn icon(image: egui::IconData) -> Result<TrayIcon> {
    let menu = Menu::new();
    menu.append(&MenuItem::with_id("open", "Open Hive Mind", true, None))?;
    menu.append(&MenuItem::with_id("quit", "Quit", true, None))?;
    Ok(TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("Hive Mind")
        .with_icon(Icon::from_rgba(image.rgba, image.width, image.height)?)
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_start_on_the_same_workspace_hands_over() {
        let workspace = std::env::temp_dir().join(format!("hive-instance-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&workspace).unwrap();
        assert!(claim(&workspace, false));
        let event = SHOW_EVENT.load(Ordering::SeqCst);
        assert!(!claim(&workspace, false), "the second one must give way");
        assert_eq!(unsafe { WaitForSingleObject(event as _, 1000) }, 0, "and ask the first to show");
        assert!(claim(&workspace, true), "a client-only window is its own thing");
        assert_ne!(name(&workspace, false), name(&workspace.join("other"), false));
        std::fs::remove_dir_all(workspace).unwrap();
    }
}
