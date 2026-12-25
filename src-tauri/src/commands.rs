use crate::error::AppError;
use crate::ffmpeg::downloader::download_ffmpeg_binary;
use crate::ffmpeg::locator::FfmpegCache;
use crate::ffmpeg::probe::probe_media;
use crate::jobs::manager::JobManager;
use crate::jobs::model::{
    AppSettings, DownloadEvent, EnqueueItem, EnvReport, FfmpegInfo, JobEvent, MediaInfo,
    MirrorChoice, ProbeEvent,
};
use crate::lan::LanServer;
use crate::store::config::ConfigStore;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

pub struct AppState {
    pub app_data_dir: PathBuf,
    pub store: Arc<ConfigStore>,
    pub ffmpeg_cache: Arc<FfmpegCache>,
    pub jobs: Arc<JobManager>,
    pub lan: Arc<LanServer>,
}

const VIDEO_EXTS: &[&str] = &[
    "mp4", "mov", "mkv", "avi", "webm", "flv", "wmv", "m4v", "ts", "mts", "m2ts", "mpg", "mpeg",
];

fn is_video_file(path: &PathBuf) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| VIDEO_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn expand_paths(raw_paths: Vec<String>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for raw in raw_paths {
        let p = PathBuf::from(raw);
        if p.is_file() {
            out.push(p);
        } else if p.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&p) {
                for entry in entries.flatten() {
                    let ep = entry.path();
                    if ep.is_file() && is_video_file(&ep) {
                        out.push(ep);
                    }
                }
            }
        }
    }
    out
}

#[tauri::command]
pub async fn detect_environment(state: State<'_, AppState>) -> Result<EnvReport, AppError> {
    let settings = state.store.load().await;
    let ffmpeg = state
        .ffmpeg_cache
        .refresh(settings.ffmpeg_path.as_deref(), &state.app_data_dir)
        .await;
    let mut issues = Vec::new();
    if let Some(ref info) = ffmpeg {
        if !info.has_libx264 {
            issues.push("当前 FFmpeg 未包含 libx264 编码器，部分 H.264 预设不可用。".into());
        }
    } else {
        issues.push("未检测到可用的 FFmpeg，可点击「一键下载」或在设置中指定路径。".into());
    }
    Ok(EnvReport { ffmpeg, issues })
}

#[tauri::command]
pub async fn download_ffmpeg(
    state: State<'_, AppState>,
    mirror: MirrorChoice,
    on_progress: Channel<DownloadEvent>,
) -> Result<FfmpegInfo, AppError> {
    let settings = state.store.load().await;
    let info = download_ffmpeg_binary(&state.app_data_dir, mirror, move |ev| {
        let _ = on_progress.send(ev);
    })
    .await?;
    state
        .ffmpeg_cache
        .set(settings.ffmpeg_path.as_deref(), info.clone())
        .await;
    Ok(info)
}

#[tauri::command]
pub async fn probe_paths(
    state: State<'_, AppState>,
    paths: Vec<String>,
    on_progress: Channel<ProbeEvent>,
) -> Result<Vec<MediaInfo>, AppError> {
    let settings = state.store.load().await;
    let ffmpeg = state
        .ffmpeg_cache
        .get_or_locate(settings.ffmpeg_path.as_deref(), &state.app_data_dir)
        .await
        .ok_or(AppError::FfmpegMissing)?;
    let expanded = expand_paths(paths);
    let total = expanded.len();
    let _ = on_progress.send(ProbeEvent::Started { total });

    let mut results = Vec::new();
    for (idx, p) in expanded.into_iter().enumerate() {
        let path_str = p.to_string_lossy().to_string();
        match probe_media(&ffmpeg, &p).await {
            Ok(info) => {
                let _ = on_progress.send(ProbeEvent::ItemDone {
                    index: idx + 1,
                    total,
                    path: path_str,
                    media: Some(info.clone()),
                    error: None,
                });
                results.push(info);
            }
            Err(err) => {
                let _ = on_progress.send(ProbeEvent::ItemDone {
                    index: idx + 1,
                    total,
                    path: path_str,
                    media: None,
                    error: Some(err.to_string()),
                });
            }
        }
    }
    let _ = on_progress.send(ProbeEvent::Finished {
        total,
        succeeded: results.len(),
    });
    Ok(results)
}

#[tauri::command]
pub async fn enqueue_jobs(
    state: State<'_, AppState>,
    items: Vec<EnqueueItem>,
    on_event: Channel<JobEvent>,
) -> Result<Vec<String>, AppError> {
    state.jobs.enqueue(items, on_event).await
}

#[tauri::command]
pub async fn cancel_job(state: State<'_, AppState>, job_id: String) -> Result<bool, AppError> {
    Ok(state.jobs.cancel_job(&job_id).await)
}

#[tauri::command]
pub async fn cancel_all_jobs(state: State<'_, AppState>) -> Result<(), AppError> {
    state.jobs.cancel_all().await;
    Ok(())
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<AppSettings, AppError> {
    Ok(state.store.load().await)
}

#[tauri::command]
pub async fn save_settings(
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<(), AppError> {
    let clamped = AppSettings {
        max_concurrency: settings.max_concurrency.clamp(1, 3),
        ..settings
    };
    state.jobs.set_concurrency(clamped.max_concurrency).await;
    state.ffmpeg_cache.invalidate().await;
    state.store.save(&clamped).await
}

#[tauri::command]
pub async fn clear_history(state: State<'_, AppState>) -> Result<(), AppError> {
    let mut s = state.store.load().await;
    s.history.clear();
    state.store.save(&s).await
}

#[tauri::command]
pub async fn open_in_folder(app: AppHandle, path: String) -> Result<(), AppError> {
    let target = PathBuf::from(&path);
    if !target.exists() {
        return Err(AppError::SourceNotFound(path));
    }
    app.opener()
        .reveal_item_in_dir(&target)
        .map_err(|e| AppError::Io(e.to_string()))
}

#[tauri::command]
pub async fn open_file(app: AppHandle, path: String) -> Result<(), AppError> {
    let target = PathBuf::from(&path);
    if !target.is_file() {
        return Err(AppError::SourceNotFound(path));
    }
    app.opener()
        .open_path(path, None::<&str>)
        .map_err(|e| AppError::Io(e.to_string()))
}
