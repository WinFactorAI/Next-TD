//! Start-with-the-computer, on the OS's own mechanism (Settings → Window).
//! Thin by design: the plugin owns registration, these only carry the verdict
//! across IPC — the switch reads the OS, never a remembered copy, so an entry
//! changed outside the app still shows the truth.

use crate::error::CommandError;
use tauri_plugin_autostart::ManagerExt;

fn err(e: impl std::fmt::Display) -> CommandError {
    CommandError {
        message: e.to_string(),
    }
}

/// Whether the OS currently starts Next-TD at login.
#[tauri::command]
#[specta::specta]
pub fn autostart_is_enabled(app: tauri::AppHandle) -> Result<bool, CommandError> {
    app.autolaunch().is_enabled().map_err(err)
}

/// Registers the login item.
#[tauri::command]
#[specta::specta]
pub fn autostart_enable(app: tauri::AppHandle) -> Result<(), CommandError> {
    app.autolaunch().enable().map_err(err)
}

/// Unregisters the login item.
#[tauri::command]
#[specta::specta]
pub fn autostart_disable(app: tauri::AppHandle) -> Result<(), CommandError> {
    app.autolaunch().disable().map_err(err)
}
