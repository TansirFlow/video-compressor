use crate::error::AppError;
use crate::ffmpeg::hide_window;
use crate::jobs::model::JobProgress;
use std::collections::VecDeque;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

#[cfg(windows)]
pub fn available_disk_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    extern "system" {
        fn GetDiskFreeSpaceExW(
            lp_directory_name: *const u16,
            lp_free_bytes_available_to_caller: *mut u64,
            lp_total_number_of_bytes: *mut u64,
            lp_total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }
    let wide: Vec<u16> = dir
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_avail = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_avail, &mut total, &mut total_free)
    };
    if ok != 0 {
        Some(free_avail)
    } else {
        None
    }
}

#[cfg(not(windows))]
pub fn available_disk_bytes(_dir: &Path) -> Option<u64> {
    None
}

#[derive(Default)]
struct ProgressState {
    frame: u64,
    fps: f64,
    speed: String,
    out_time_us: i64,
    total_size: u64,
}

impl ProgressState {
    fn apply_kv(&mut self, key: &str, value: &str) {
        match key {
            "frame" => {
                if let Ok(v) = value.parse::<u64>() {
                    self.frame = v;
                }
            }
            "fps" => {
                if let Ok(v) = value.parse::<f64>() {
                    self.fps = v;
                }
            }
            "speed" => {
                self.speed = value.to_string();
            }
            "out_time_us" | "out_time_ms" => {
                if let Ok(v) = value.parse::<i64>() {
                    // ffmpeg 的 out_time_ms 历史原因实际也是微秒，仅在未收到 out_time_us 时使用
                    if key == "out_time_us" || self.out_time_us == 0 {
                        self.out_time_us = v.max(0);
                    }
                }
            }
            "total_size" => {
                if let Ok(v) = value.parse::<u64>() {
                    self.total_size = v;
                }
            }
            _ => {}
        }
    }

    fn to_job_progress(&self, duration_sec: f64, elapsed_sec: f64, finished: bool) -> JobProgress {
        let out_time_sec = (self.out_time_us as f64) / 1_000_000.0;
        let percent = if finished {
            100.0
        } else if duration_sec > 0.0 {
            ((out_time_sec / duration_sec) * 100.0).clamp(0.0, 99.5)
        } else {
            0.0
        };

        let estimated_total_bytes = if out_time_sec > 2.0 && duration_sec > 0.0 && self.total_size > 0 {
            Some(((self.total_size as f64) * (duration_sec / out_time_sec)).round() as u64)
        } else {
            None
        };

        let eta_sec = if finished {
            Some(0.0)
        } else if percent > 1.0 && elapsed_sec > 0.5 {
            let remaining = elapsed_sec * ((100.0 - percent) / percent);
            Some(remaining.max(0.0))
        } else {
            None
        };

        JobProgress {
            percent,
            frame: self.frame,
            fps: self.fps,
            speed: if self.speed.is_empty() {
                "-".into()
            } else {
                self.speed.clone()
            },
            out_time_sec,
            encoded_bytes: self.total_size,
            estimated_total_bytes,
            eta_sec,
        }
    }
}

pub async fn run_ffmpeg_encode<F>(
    ffmpeg_path: &Path,
    args: &[String],
    output_part: &Path,
    final_output: &Path,
    duration_sec: f64,
    mut cancel_rx: watch::Receiver<bool>,
    mut on_progress: F,
) -> Result<(u64, f64), AppError>
where
    F: FnMut(JobProgress) + Send,
{
    if let Some(parent) = final_output.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let _ = tokio::fs::remove_file(output_part).await;

    let started = Instant::now();
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_window(&mut cmd);

    let mut child = cmd.spawn().map_err(|e| AppError::EncodeFailed {
        message: format!("无法启动 FFmpeg：{e}"),
        stderr_tail: String::new(),
    })?;

    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take().ok_or_else(|| AppError::EncodeFailed {
        message: "无法接管 FFmpeg stdout".into(),
        stderr_tail: String::new(),
    })?;
    let stderr = child.stderr.take().ok_or_else(|| AppError::EncodeFailed {
        message: "无法接管 FFmpeg stderr".into(),
        stderr_tail: String::new(),
    })?;

    let stderr_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        let mut tail: VecDeque<String> = VecDeque::with_capacity(40);
        while let Ok(Some(line)) = reader.next_line().await {
            if tail.len() >= 40 {
                tail.pop_front();
            }
            tail.push_back(line);
        }
        tail.into_iter().collect::<Vec<_>>().join("\n")
    });

    let mut reader = BufReader::new(stdout).lines();
    let mut state = ProgressState::default();
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    let mut cancelled = false;

    loop {
        tokio::select! {
            biased;
            changed = cancel_rx.changed() => {
                if changed.is_ok() && *cancel_rx.borrow() {
                    cancelled = true;
                    // 先发 q 让 ffmpeg 正常收尾，2 秒内不退再强制 kill
                    if let Some(ref mut si) = stdin {
                        let _ = si.write_all(b"q\n").await;
                        let _ = si.flush().await;
                    }
                    let wait_res = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                    if wait_res.is_err() {
                        let _ = child.kill().await;
                    }
                    break;
                }
            }
            line_res = reader.next_line() => {
                match line_res {
                    Ok(Some(line)) => {
                        if let Some((k, v)) = line.trim().split_once('=') {
                            state.apply_kv(k, v);
                            if k == "progress" {
                                let finished = v == "end";
                                if finished || last_emit.elapsed() >= Duration::from_millis(100) {
                                    last_emit = Instant::now();
                                    on_progress(state.to_job_progress(
                                        duration_sec,
                                        started.elapsed().as_secs_f64(),
                                        finished,
                                    ));
                                }
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
        }
    }

    if cancelled {
        let _ = stderr_task.await;
        let _ = tokio::fs::remove_file(output_part).await;
        return Err(AppError::Cancelled);
    }

    let status = child.wait().await?;
    let stderr_tail = stderr_task.await.unwrap_or_default();

    if !status.success() {
        let _ = tokio::fs::remove_file(output_part).await;
        return Err(AppError::EncodeFailed {
            message: format!("FFmpeg 异常退出（exit code {:?}）", status.code()),
            stderr_tail,
        });
    }

    let part_meta = tokio::fs::metadata(output_part)
        .await
        .map_err(|_| AppError::EncodeFailed {
            message: "未生成输出文件".into(),
            stderr_tail: stderr_tail.clone(),
        })?;
    if part_meta.len() == 0 {
        let _ = tokio::fs::remove_file(output_part).await;
        return Err(AppError::EncodeFailed {
            message: "输出文件为空".into(),
            stderr_tail,
        });
    }

    tokio::fs::rename(output_part, final_output).await?;
    let final_size = tokio::fs::metadata(final_output).await?.len();
    let elapsed_sec = started.elapsed().as_secs_f64();
    Ok((final_size, elapsed_sec))
}
