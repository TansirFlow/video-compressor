use crate::error::AppError;
use crate::ffmpeg::hide_window;
use crate::ffmpeg::locator::{app_bin_ffmpeg_path, inspect_ffmpeg};
use crate::jobs::model::{DownloadEvent, FfmpegInfo, MirrorChoice};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

const NPMMIRROR_URL: &str =
    "https://cdn.npmmirror.com/binaries/ffmpeg-static/b6.1.1/ffmpeg-win32-x64";
const GITHUB_URL: &str =
    "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-win32-x64";
const EXPECTED_SHA256: &str = "04E1307997530F9CF2FE35CBA2CA7E8875CA91DA02F89D6C7243DF819C94AD00";
const EXPECTED_TOTAL_BYTES: u64 = 82_795_520;

fn mirror_url(mirror: &MirrorChoice) -> &'static str {
    match mirror {
        MirrorChoice::Npmmirror => NPMMIRROR_URL,
        MirrorChoice::Github => GITHUB_URL,
    }
}

async fn compute_sha256(path: &Path) -> Result<String, AppError> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02X}");
    }
    Ok(hex)
}

pub async fn download_ffmpeg_binary<F>(
    app_data_dir: &Path,
    mirror: MirrorChoice,
    mut on_progress: F,
) -> Result<FfmpegInfo, AppError>
where
    F: FnMut(DownloadEvent),
{
    #[cfg(not(windows))]
    {
        let _ = (app_data_dir, mirror);
        on_progress(DownloadEvent {
            stage: "error".into(),
            downloaded_bytes: 0,
            total_bytes: None,
            percent: 0.0,
            message: "当前自动下载仅配置了 Windows 二进制，请手动安装 FFmpeg 并在设置中指定路径"
                .into(),
        });
        return Err(AppError::DownloadFailed(
            "当前平台暂不支持一键下载，请使用系统包管理器安装 FFmpeg".into(),
        ));
    }

    #[cfg(windows)]
    {
        let target_path = app_bin_ffmpeg_path(app_data_dir);
        let bin_dir = target_path
            .parent()
            .ok_or_else(|| AppError::Io("无效的下载目录".into()))?;
        tokio::fs::create_dir_all(bin_dir).await?;
        let part_path = bin_dir.join("ffmpeg.exe.part");
        let _ = tokio::fs::remove_file(&part_path).await;

        let url = mirror_url(&mirror);
        on_progress(DownloadEvent {
            stage: "downloading".into(),
            downloaded_bytes: 0,
            total_bytes: Some(EXPECTED_TOTAL_BYTES),
            percent: 0.0,
            message: "正在连接镜像源...".into(),
        });

        let mut cmd = Command::new("curl.exe");
        cmd.args([
            "-fL",
            "--retry",
            "2",
            "--connect-timeout",
            "15",
            "-sS",
            "-o",
        ])
        .arg(&part_path)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
        hide_window(&mut cmd);

        let mut child = cmd
            .spawn()
            .map_err(|e| AppError::DownloadFailed(format!("无法启动 curl.exe：{e}")))?;

        let status = loop {
            if let Some(st) = child.try_wait()? {
                break st;
            }
            let size = tokio::fs::metadata(&part_path)
                .await
                .map(|m| m.len())
                .unwrap_or(0);
            let percent = ((size as f64 / EXPECTED_TOTAL_BYTES as f64) * 100.0).min(99.0);
            on_progress(DownloadEvent {
                stage: "downloading".into(),
                downloaded_bytes: size,
                total_bytes: Some(EXPECTED_TOTAL_BYTES),
                percent,
                message: format!(
                    "已下载 {:.1} / {:.1} MB",
                    size as f64 / (1024.0 * 1024.0),
                    EXPECTED_TOTAL_BYTES as f64 / (1024.0 * 1024.0)
                ),
            });
            tokio::time::sleep(Duration::from_millis(250)).await;
        };

        if !status.success() {
            let mut stderr_msg = String::new();
            if let Some(mut se) = child.stderr.take() {
                let _ = se.read_to_string(&mut stderr_msg).await;
            }
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(AppError::DownloadFailed(format!(
                "curl 退出码 {:?}: {}",
                status.code(),
                stderr_msg.trim()
            )));
        }

        on_progress(DownloadEvent {
            stage: "verifying".into(),
            downloaded_bytes: EXPECTED_TOTAL_BYTES,
            total_bytes: Some(EXPECTED_TOTAL_BYTES),
            percent: 99.0,
            message: "正在校验 SHA256 完整性...".into(),
        });

        let actual_hash = compute_sha256(&part_path).await?;
        if actual_hash != EXPECTED_SHA256 {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(AppError::DownloadFailed(format!(
                "SHA256 校验失败（期望 {EXPECTED_SHA256}，实际 {actual_hash}）"
            )));
        }

        // 先对下载的二进制做替换前的版本冒烟检查
        if target_path.exists() {
            let _ = tokio::fs::remove_file(&target_path).await;
        }
        tokio::fs::rename(&part_path, &target_path).await?;

        let info = inspect_ffmpeg(&target_path, "app_data").await?;
        on_progress(DownloadEvent {
            stage: "completed".into(),
            downloaded_bytes: EXPECTED_TOTAL_BYTES,
            total_bytes: Some(EXPECTED_TOTAL_BYTES),
            percent: 100.0,
            message: format!("FFmpeg {} 安装完成", info.version),
        });
        Ok(info)
    }
}
