use crate::error::AppError;
use crate::ffmpeg::hide_window;
use crate::jobs::model::FfmpegInfo;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Mutex;

/// 缓存 FFmpeg 与硬件编码器探针结果，避免每次导入/压制都重复跑 6 次空编码探针
pub struct FfmpegCache {
    inner: Mutex<Option<(Option<String>, FfmpegInfo)>>,
}

impl FfmpegCache {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(None),
        }
    }

    pub async fn get_or_locate(
        &self,
        manual_path: Option<&str>,
        app_data_dir: &Path,
    ) -> Option<FfmpegInfo> {
        let key = manual_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        {
            let guard = self.inner.lock().await;
            if let Some((cached_key, info)) = guard.as_ref() {
                if *cached_key == key && Path::new(&info.path).is_file() {
                    return Some(info.clone());
                }
            }
        }
        let info = locate_ffmpeg(manual_path, app_data_dir).await;
        if let Some(ref found) = info {
            *self.inner.lock().await = Some((key, found.clone()));
        }
        info
    }

    pub async fn refresh(
        &self,
        manual_path: Option<&str>,
        app_data_dir: &Path,
    ) -> Option<FfmpegInfo> {
        let key = manual_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let info = locate_ffmpeg(manual_path, app_data_dir).await;
        *self.inner.lock().await = info.clone().map(|f| (key, f));
        info
    }

    pub async fn set(&self, manual_path: Option<&str>, info: FfmpegInfo) {
        let key = manual_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        *self.inner.lock().await = Some((key, info));
    }

    pub async fn invalidate(&self) {
        *self.inner.lock().await = None;
    }
}

impl Default for FfmpegCache {
    fn default() -> Self {
        Self::new()
    }
}

const CANDIDATE_HW_ENCODERS: &[&str] = &[
    "hevc_nvenc",
    "h264_nvenc",
    "hevc_qsv",
    "h264_qsv",
    "hevc_amf",
    "h264_amf",
];

pub fn app_bin_ffmpeg_path(app_data_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        app_data_dir.join("bin").join("ffmpeg.exe")
    } else {
        app_data_dir.join("bin").join("ffmpeg")
    }
}

pub fn candidate_paths(
    manual_path: Option<&str>,
    app_data_dir: &Path,
) -> Vec<(PathBuf, &'static str)> {
    let exe_name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    let mut list = Vec::new();

    if let Some(m) = manual_path {
        let trimmed = m.trim();
        if !trimmed.is_empty() {
            list.push((PathBuf::from(trimmed), "manual"));
        }
    }

    if let Ok(curr) = std::env::current_exe() {
        if let Some(dir) = curr.parent() {
            list.push((dir.join(exe_name), "sidecar"));
        }
    }

    list.push((app_bin_ffmpeg_path(app_data_dir), "app_data"));

    #[cfg(windows)]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            list.push((
                PathBuf::from(local_app_data)
                    .join("Programs")
                    .join("ffmpeg")
                    .join("ffmpeg.exe"),
                "local_programs",
            ));
        }
    }

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            list.push((dir.join(exe_name), "system_path"));
        }
    }

    list
}

fn find_companion_ffprobe(ffmpeg_path: &Path) -> Option<String> {
    let probe_name = if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    };
    if let Some(dir) = ffmpeg_path.parent() {
        let sibling = dir.join(probe_name);
        if sibling.is_file() {
            return Some(sibling.to_string_lossy().to_string());
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(probe_name);
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().to_string());
            }
        }
    }
    None
}

pub fn parse_ffmpeg_version(output: &str) -> String {
    let first = output.lines().next().unwrap_or("").trim();
    if let Some(rest) = first.strip_prefix("ffmpeg version ") {
        rest.split_whitespace()
            .next()
            .unwrap_or("unknown")
            .to_string()
    } else if first.is_empty() {
        "unknown".to_string()
    } else {
        first.to_string()
    }
}

async fn run_capture(path: &Path, args: &[&str], timeout_secs: u64) -> Option<(bool, String)> {
    let mut cmd = Command::new(path);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_window(&mut cmd);

    let fut = cmd.output();
    let out = tokio::time::timeout(Duration::from_secs(timeout_secs), fut)
        .await
        .ok()?
        .ok()?;
    let mut text = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.stderr.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&String::from_utf8_lossy(&out.stderr));
    }
    Some((out.status.success(), text))
}

async fn test_hw_encoder(ffmpeg_path: &Path, encoder: &str) -> bool {
    let args = [
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "nullsrc=s=256x256:d=0.1",
        "-frames:v",
        "1",
        "-c:v",
        encoder,
        "-f",
        "null",
        "-",
    ];
    matches!(run_capture(ffmpeg_path, &args, 5).await, Some((true, _)))
}

pub async fn inspect_ffmpeg(path: &Path, source: &str) -> Result<FfmpegInfo, AppError> {
    if !path.is_file() {
        return Err(AppError::FfmpegMissing);
    }

    let (ok, ver_text) = run_capture(path, &["-version"], 5)
        .await
        .ok_or(AppError::FfmpegMissing)?;
    if !ok {
        return Err(AppError::FfmpegMissing);
    }
    let version = parse_ffmpeg_version(&ver_text);

    let enc_text = run_capture(path, &["-hide_banner", "-encoders"], 5)
        .await
        .map(|(_, t)| t)
        .unwrap_or_default();

    let has_libx264 = enc_text.contains(" libx264 ");
    let has_libx265 = enc_text.contains(" libx265 ");

    let mut hw_encoders = Vec::new();
    for enc in CANDIDATE_HW_ENCODERS {
        let needle = format!(" {enc} ");
        if enc_text.contains(&needle) && test_hw_encoder(path, enc).await {
            hw_encoders.push((*enc).to_string());
        }
    }

    Ok(FfmpegInfo {
        path: path.to_string_lossy().to_string(),
        source: source.to_string(),
        version,
        ffprobe_path: find_companion_ffprobe(path),
        has_libx264,
        has_libx265,
        hw_encoders,
    })
}

pub async fn locate_ffmpeg(manual_path: Option<&str>, app_data_dir: &Path) -> Option<FfmpegInfo> {
    for (path, source) in candidate_paths(manual_path, app_data_dir) {
        if path.is_file() {
            if let Ok(info) = inspect_ffmpeg(&path, source).await {
                return Some(info);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::parse_ffmpeg_version;

    #[test]
    fn parses_gyan_version_string() {
        let raw = "ffmpeg version 6.1.1-essentials_build-www.gyan.dev Copyright (c) 2000-2023\nbuilt with gcc";
        assert_eq!(parse_ffmpeg_version(raw), "6.1.1-essentials_build-www.gyan.dev");
    }
}
