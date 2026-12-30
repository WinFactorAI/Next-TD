//! Clipboard access for the webview's own context menu (§4.2). The async
//! clipboard API cannot be read from JS in WKWebView/WebView2 without a user
//! paste gesture, so the menu's Paste item asks the backend instead. Write stays
//! on `navigator.clipboard` — writing is permitted everywhere.

use crate::error::CommandError;

/// The system clipboard's text, or `None` when it holds no text (an image, a
/// file list, or nothing at all).
#[tauri::command]
#[specta::specta]
pub fn read_clipboard() -> Result<Option<String>, CommandError> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| CommandError {
        message: e.to_string(),
    })?;
    match clipboard.get_text() {
        Ok(text) => Ok(Some(text)),
        Err(arboard::Error::ContentNotAvailable) => Ok(None),
        Err(e) => Err(CommandError {
            message: e.to_string(),
        }),
    }
}
