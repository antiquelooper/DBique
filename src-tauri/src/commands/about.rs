//! Settings > About: what is running, links to the project, and the data folder.

use std::ffi::OsStr;
use std::process::Command;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::AppState;
use crate::error::{AppError, Result};

const REPO: &str = "https://github.com/antiquelooper/DBique";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    /// OS and CPU architecture, e.g. `windows x86_64`.
    pub os: String,
    /// WebView2, WKWebView or WebKitGTK version; None when it cannot be read.
    pub webview: Option<String>,
    /// Where connections, settings and query history live.
    pub data_dir: String,
}

#[tauri::command]
pub fn app_info(app: AppHandle, state: State<'_, AppState>) -> AppInfo {
    AppInfo {
        version: app.package_info().version.to_string(),
        os: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        webview: tauri::webview_version().ok(),
        data_dir: state.config_dir.display().to_string(),
    }
}

/// The pages About links to. The frontend names one; the URL is built here, so no other
/// address can be opened.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Link {
    Repo,
    ReleaseNotes,
    NewIssue,
    Manual,
    ManualEn,
}

#[tauri::command]
pub fn open_link(app: AppHandle, link: Link) -> Result<()> {
    let url = match link {
        Link::Repo => REPO.to_string(),
        Link::ReleaseNotes => format!("{REPO}/releases/tag/v{}", app.package_info().version),
        Link::NewIssue => format!("{REPO}/issues/new"),
        Link::Manual => format!("{REPO}/tree/main/docs/manual"),
        Link::ManualEn => format!("{REPO}/tree/main/docs/manual/en"),
    };
    open(OsStr::new(&url))
}

#[tauri::command]
pub fn open_data_dir(state: State<'_, AppState>) -> Result<()> {
    open(state.config_dir.as_os_str())
}

/// Opens a URL in the default browser, or a folder in the file manager.
fn open(target: &OsStr) -> Result<()> {
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let program = "xdg-open";
    // Not waited for: explorer exits with 1 even when it opened the target.
    Command::new(program)
        .arg(target)
        .spawn()
        .map(drop)
        .map_err(|e| AppError::Internal(format!("Could not open it: {e}")))
}
