//! Auto-update from the GitHub release's latest.json. The plugin checks the download's signature
//! against the public key in tauri.conf.json before it installs anything.
//!
//! Release builds look a moment after start and then every hour, and only announce a newer
//! release: the user chooses to download it (in the background, verified), then to restart into
//! it. The installer shows no window (`installMode: quiet` in tauri.conf.json).

use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::error::{AppError, Result};

/// Update state, managed by the app.
#[derive(Default)]
pub struct Updates {
    /// One check at a time: the hourly one and the Settings button can meet.
    busy: tokio::sync::Mutex<()>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// A newer release found by a check, not downloaded yet.
    available: Option<Update>,
    /// A newer release, downloaded and verified.
    ready: Option<(Update, Vec<u8>)>,
    /// When a check last reached the server, in Unix milliseconds.
    checked_at: Option<u64>,
}

impl Updates {
    fn state(&self) -> MutexGuard<'_, State> {
        // The state stays valid whatever panicked while holding it.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    /// The running version.
    pub current: String,
    /// A newer release that is not downloaded yet.
    pub available: Option<String>,
    /// A newer release that is downloaded and ready to install.
    pub ready: Option<String>,
    /// When a check last reached the server, in Unix milliseconds.
    pub checked_at: Option<u64>,
}

fn status(app: &AppHandle) -> UpdateStatus {
    let state = app.state::<Updates>();
    let state = state.state();
    UpdateStatus {
        current: app.package_info().version.to_string(),
        available: state.available.as_ref().map(|u| u.version.clone()),
        ready: state.ready.as_ref().map(|(u, _)| u.version.clone()),
        checked_at: state.checked_at,
    }
}

/// Asks for a newer release, announcing one not seen before as an `update` event.
async fn refresh(app: &AppHandle) -> Result<UpdateStatus> {
    let updates = app.state::<Updates>();
    let _one = updates.busy.lock().await;
    let found = app
        .updater()
        .map_err(AppError::internal)?
        .check()
        .await
        .map_err(AppError::connection)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let new = {
        let mut state = updates.state();
        state.checked_at = Some(now);
        // The hourly check announces a version once, not every hour.
        found
            .filter(|u| {
                !state
                    .ready
                    .as_ref()
                    .is_some_and(|(r, _)| r.version == u.version)
                    && !state
                        .available
                        .as_ref()
                        .is_some_and(|a| a.version == u.version)
            })
            .map(|u| {
                let version = u.version.clone();
                state.available = Some(u);
                version
            })
    };
    if let Some(version) = new {
        let _ = app.emit("update", version);
    }
    Ok(status(app))
}

/// Release builds check a moment after start, so the check does not compete with startup, then
/// hourly until a release is downloaded. Failing (offline, GitHub down) is not worth a notice: the
/// next hour tries again, and Settings > About can check now.
#[cfg(not(debug_assertions))]
pub async fn watch(app: AppHandle) {
    use std::time::Duration;
    tokio::time::sleep(Duration::from_secs(5)).await;
    loop {
        if let Ok(UpdateStatus { ready: Some(_), .. }) = refresh(&app).await {
            return;
        }
        tokio::time::sleep(Duration::from_secs(60 * 60)).await;
    }
}

#[tauri::command]
pub fn update_status(app: AppHandle) -> UpdateStatus {
    status(&app)
}

/// Checks now; downloading is `update_download`.
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<UpdateStatus> {
    refresh(&app).await
}

/// Downloads and verifies the release the last check found.
#[tauri::command]
pub async fn update_download(app: AppHandle) -> Result<UpdateStatus> {
    let updates = app.state::<Updates>();
    let _one = updates.busy.lock().await;
    let update = updates
        .state()
        .available
        .clone()
        .ok_or_else(|| AppError::NotFound("No update is available".into()))?;
    let bytes = update
        .download(|_, _| {}, || {})
        .await
        .map_err(AppError::connection)?;
    {
        let mut state = updates.state();
        state.available = None;
        state.ready = Some((update, bytes));
    }
    Ok(status(&app))
}

/// Installs the downloaded release and restarts into it. On Windows the installer takes over
/// and the app exits.
#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<()> {
    let updates = app.state::<Updates>();
    let (update, bytes) = updates
        .state()
        .ready
        .take()
        .ok_or_else(|| AppError::NotFound("No update has been downloaded".into()))?;
    if let Err(e) = update.install(&bytes) {
        // Still downloaded: the user can try again.
        updates.state().ready = Some((update, bytes));
        return Err(AppError::internal(e));
    }
    app.restart()
}
