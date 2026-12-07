//! Auto-update from the GitHub release's latest.json. The plugin checks the download's signature
//! against the public key in tauri.conf.json before it installs anything.

use serde::Serialize;
use tauri::AppHandle;
use tauri::ipc::Channel;
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::error::{AppError, Result};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    /// The running version.
    pub current: String,
    /// A newer release's version, if there is one.
    pub available: Option<String>,
}

async fn newer(app: &AppHandle) -> Result<Option<Update>> {
    app.updater()
        .map_err(AppError::internal)?
        .check()
        .await
        .map_err(AppError::connection)
}

/// Release builds look once, a moment after start, so the check does not compete with startup.
/// Failing (offline, GitHub down) is not worth a notice: the user can check from the menu.
#[cfg(not(debug_assertions))]
pub async fn check_on_start(app: AppHandle) {
    use tauri::Emitter;
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    if let Ok(Some(update)) = newer(&app).await {
        let _ = app.emit("update", update.version);
    }
}

#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<UpdateCheck> {
    Ok(UpdateCheck {
        current: app.package_info().version.to_string(),
        available: newer(&app).await?.map(|u| u.version),
    })
}

/// Downloads, verifies and installs the newest release, then restarts into it. `on_progress` gets
/// the download in percent, once per step. On Windows the installer takes over and the app exits.
#[tauri::command]
pub async fn update_install(app: AppHandle, on_progress: Channel<u8>) -> Result<()> {
    let update = newer(&app)
        .await?
        .ok_or_else(|| AppError::NotFound("No newer version is available".into()))?;
    let mut downloaded = 0u64;
    let mut last = None;
    update
        .download_and_install(
            |chunk, total| {
                downloaded += chunk as u64;
                if let Some(percent) = percent(downloaded, total)
                    && last != Some(percent)
                {
                    last = Some(percent);
                    let _ = on_progress.send(percent);
                }
            },
            || {},
        )
        .await
        .map_err(AppError::internal)?;
    app.restart()
}

/// None while the server has not said how big the download is.
fn percent(downloaded: u64, total: Option<u64>) -> Option<u8> {
    let total = total.filter(|&t| t > 0)?;
    Some((downloaded.saturating_mul(100) / total).min(100) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_steps_and_caps() {
        assert_eq!(percent(0, Some(200)), Some(0));
        assert_eq!(percent(99, Some(200)), Some(49));
        assert_eq!(percent(250, Some(200)), Some(100));
        assert_eq!(percent(10, Some(0)), None);
        assert_eq!(percent(10, None), None);
    }
}
