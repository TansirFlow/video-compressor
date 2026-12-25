use crate::error::AppError;
use crate::ffmpeg::hide_window;
use crate::jobs::model::{FfmpegInfo, MediaInfo};
use serde_json::Value;
use std::path::Path;
use std::process::Stdio;
use tokio::process::Command;

pub async fn probe_media(ffmpeg: &FfmpegInfo, path: &Path) -> Result<MediaInfo, AppError> {
    if !path.is_file() {
        return Err(AppError::SourceNotFound(path.to_string_lossy().to_string()));
    }
    let size_bytes = tokio::fs::metadata(path).await?.len();

    if let Some(ref probe_path) = ffmpeg.ffprobe_path {
        if let Ok(info) = probe_with_ffprobe(Path::new(probe_path), path, size_bytes).await {
            return Ok(info);
        }
    }
    probe_with_ffmpeg(Path::new(&ffmpeg.path), path, size_bytes).await
}

async fn probe_with_ffprobe(
    ffprobe_path: &Path,
    path: &Path,
    size_bytes: u64,
) -> Result<MediaInfo, AppError> {
    let mut cmd = Command::new(ffprobe_path);
    cmd.args([
        "-v",
        "quiet",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
    ])
    .arg(path)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    hide_window(&mut cmd);

    let out = cmd.output().await?;
    if !out.status.success() {
        return Err(AppError::InvalidMedia("ffprobe 返回非零退出码".into()));
    }
    let json = String::from_utf8_lossy(&out.stdout);
    parse_ffprobe_json(path, size_bytes, &json)
}

async fn probe_with_ffmpeg(
    ffmpeg_path: &Path,
    path: &Path,
    size_bytes: u64,
) -> Result<MediaInfo, AppError> {
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(["-hide_banner", "-i"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_window(&mut cmd);

    let out = cmd.output().await?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    parse_ffmpeg_stderr(path, size_bytes, &stderr)
}

fn parse_ratio(s: &str) -> Option<f64> {
    if let Some((a, b)) = s.split_once('/') {
        let num: f64 = a.trim().parse().ok()?;
        let den: f64 = b.trim().parse().ok()?;
        if den > 0.0 {
            Some(num / den)
        } else {
            None
        }
    } else {
        s.trim().parse().ok()
    }
}

pub fn parse_ffprobe_json(path: &Path, size_bytes: u64, json_str: &str) -> Result<MediaInfo, AppError> {
    let v: Value = serde_json::from_str(json_str)
        .map_err(|e| AppError::InvalidMedia(format!("JSON 解析失败：{e}")))?;

    let streams = v
        .get("streams")
        .and_then(|s| s.as_array())
        .ok_or_else(|| AppError::InvalidMedia("缺少流信息".into()))?;

    let mut video_stream: Option<&Value> = None;
    let mut audio_stream: Option<&Value> = None;
    for st in streams {
        match st.get("codec_type").and_then(|x| x.as_str()) {
            Some("video") if video_stream.is_none() => video_stream = Some(st),
            Some("audio") if audio_stream.is_none() => audio_stream = Some(st),
            _ => {}
        }
    }

    let vs = video_stream.ok_or_else(|| AppError::InvalidMedia("文件中未找到视频流".into()))?;

    let width = vs.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let height = vs.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    if width == 0 || height == 0 {
        return Err(AppError::InvalidMedia("视频分辨率无效".into()));
    }

    let fps = vs
        .get("avg_frame_rate")
        .and_then(|x| x.as_str())
        .and_then(parse_ratio)
        .filter(|&f| f > 0.0)
        .or_else(|| {
            vs.get("r_frame_rate")
                .and_then(|x| x.as_str())
                .and_then(parse_ratio)
        })
        .unwrap_or(30.0);

    let video_codec = vs
        .get("codec_name")
        .and_then(|x| x.as_str())
        .unwrap_or("unknown")
        .to_string();

    let video_bitrate_kbps = vs
        .get("bit_rate")
        .and_then(|x| x.as_str())
        .and_then(|s| s.parse::<u64>().ok())
        .map(|bps| (bps / 1000) as u32);

    let duration_sec = v
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(|x| x.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .or_else(|| {
            vs.get("duration")
                .and_then(|x| x.as_str())
                .and_then(|s| s.parse::<f64>().ok())
        })
        .unwrap_or(0.0);

    let rotation = vs
        .get("side_data_list")
        .and_then(|a| a.as_array())
        .and_then(|arr| {
            arr.iter()
                .find_map(|item| item.get("rotation").and_then(|r| r.as_f64()))
        })
        .map(|r| r.round() as i32)
        .or_else(|| {
            vs.get("tags")
                .and_then(|t| t.get("rotate"))
                .and_then(|r| r.as_str())
                .and_then(|s| s.parse::<i32>().ok())
        })
        .unwrap_or(0);

    let (has_audio, audio_codec, audio_bitrate_kbps, audio_channels, audio_sample_rate) =
        if let Some(aus) = audio_stream {
            (
                true,
                aus.get("codec_name")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
                aus.get("bit_rate")
                    .and_then(|x| x.as_str())
                    .and_then(|s| s.parse::<u64>().ok())
                    .map(|bps| (bps / 1000) as u32),
                aus.get("channels").and_then(|x| x.as_u64()).map(|c| c as u32),
                aus.get("sample_rate")
                    .and_then(|x| x.as_str())
                    .and_then(|s| s.parse::<u32>().ok()),
            )
        } else {
            (false, None, None, None, None)
        };

    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    Ok(MediaInfo {
        path: path.to_string_lossy().to_string(),
        file_name,
        size_bytes,
        duration_sec,
        width,
        height,
        fps,
        video_codec,
        video_bitrate_kbps,
        has_audio,
        audio_codec,
        audio_bitrate_kbps,
        audio_channels,
        audio_sample_rate,
        rotation,
    })
}

fn parse_duration_hms(s: &str) -> Option<f64> {
    let mut parts = s.trim().split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let sec: f64 = parts.next()?.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

fn split_csv_respecting_parens(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in input.char_indices() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(input[start..idx].trim());
                start = idx + 1;
            }
            _ => {}
        }
    }
    if start < input.len() {
        parts.push(input[start..].trim());
    }
    parts
}

fn parse_dimensions(token: &str) -> Option<(u32, u32)> {
    let first_word = token.split_whitespace().next()?;
    let (w_s, h_s) = first_word.split_once('x')?;
    if !w_s.chars().all(|c| c.is_ascii_digit()) || !h_s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let w: u32 = w_s.parse().ok()?;
    let h: u32 = h_s.parse().ok()?;
    if w >= 16 && h >= 16 {
        Some((w, h))
    } else {
        None
    }
}

fn parse_kbps(token: &str) -> Option<u32> {
    let lower = token.to_ascii_lowercase();
    let idx = lower.find("kb/s")?;
    let before = lower[..idx].trim();
    let num_str = before.split_whitespace().last()?;
    num_str.parse::<u32>().ok()
}

pub fn parse_ffmpeg_stderr(
    path: &Path,
    size_bytes: u64,
    stderr: &str,
) -> Result<MediaInfo, AppError> {
    let mut duration_sec = 0.0;
    let mut video_found = false;
    let mut video_codec = String::from("unknown");
    let mut width = 0u32;
    let mut height = 0u32;
    let mut fps = 30.0f64;
    let mut video_bitrate_kbps = None;

    let mut has_audio = false;
    let mut audio_codec = None;
    let mut audio_bitrate_kbps = None;
    let mut audio_channels = None;
    let mut audio_sample_rate = None;

    let mut rotation = 0i32;
    let mut in_video_stream = false;

    for line in stderr.lines() {
        let trimmed = line.trim();

        if let Some(rest) = trimmed.strip_prefix("Duration:") {
            let hms = rest.split(',').next().unwrap_or("").trim();
            if let Some(d) = parse_duration_hms(hms) {
                duration_sec = d;
            }
            continue;
        }

        if trimmed.starts_with("Stream #") {
            if let Some(idx) = trimmed.find("Video:") {
                if !video_found {
                    video_found = true;
                    in_video_stream = true;
                    let after = trimmed[idx + "Video:".len()..].trim();
                    let tokens = split_csv_respecting_parens(after);
                    if let Some(first) = tokens.first() {
                        video_codec = first
                            .split_whitespace()
                            .next()
                            .unwrap_or("unknown")
                            .to_string();
                    }
                    for tok in tokens.iter().skip(1) {
                        if width == 0 {
                            if let Some((w, h)) = parse_dimensions(tok) {
                                width = w;
                                height = h;
                                continue;
                            }
                        }
                        if tok.ends_with("fps") {
                            if let Some(num) = tok.strip_suffix("fps").and_then(|s| s.trim().parse::<f64>().ok()) {
                                if num > 0.0 {
                                    fps = num;
                                }
                            }
                            continue;
                        }
                        if video_bitrate_kbps.is_none() {
                            if let Some(kb) = parse_kbps(tok) {
                                video_bitrate_kbps = Some(kb);
                            }
                        }
                    }
                } else {
                    in_video_stream = false;
                }
            } else if let Some(idx) = trimmed.find("Audio:") {
                in_video_stream = false;
                if !has_audio {
                    has_audio = true;
                    let after = trimmed[idx + "Audio:".len()..].trim();
                    let tokens = split_csv_respecting_parens(after);
                    if let Some(first) = tokens.first() {
                        audio_codec = first
                            .split_whitespace()
                            .next()
                            .map(|s| s.to_string());
                    }
                    for tok in tokens.iter().skip(1) {
                        if let Some(hz_s) = tok.strip_suffix("Hz") {
                            if let Ok(hz) = hz_s.trim().parse::<u32>() {
                                audio_sample_rate = Some(hz);
                                continue;
                            }
                        }
                        if tok.starts_with("stereo") {
                            audio_channels = Some(2);
                            continue;
                        }
                        if tok.starts_with("mono") {
                            audio_channels = Some(1);
                            continue;
                        }
                        if let Some(ch_part) = tok.split_whitespace().next() {
                            if let Some(n) = ch_part.strip_suffix("channels") {
                                if let Ok(c) = n.trim().parse::<u32>() {
                                    audio_channels = Some(c);
                                    continue;
                                }
                            }
                        }
                        if audio_bitrate_kbps.is_none() {
                            if let Some(kb) = parse_kbps(tok) {
                                audio_bitrate_kbps = Some(kb);
                            }
                        }
                    }
                }
            } else {
                in_video_stream = false;
            }
            continue;
        }

        if in_video_stream {
            if let Some(idx) = trimmed.find("rotation of ") {
                let after = &trimmed[idx + "rotation of ".len()..];
                if let Some(deg_s) = after.split_whitespace().next() {
                    if let Ok(deg) = deg_s.parse::<f64>() {
                        rotation = deg.round() as i32;
                    }
                }
            } else if let Some(rest) = trimmed.strip_prefix("rotate") {
                if let Some(val) = rest.trim().strip_prefix(':') {
                    if let Ok(deg) = val.trim().parse::<i32>() {
                        rotation = deg;
                    }
                }
            }
        }
    }

    if !video_found || width == 0 || height == 0 {
        return Err(AppError::InvalidMedia(
            "未在文件中检测到有效视频流".into(),
        ));
    }

    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    Ok(MediaInfo {
        path: path.to_string_lossy().to_string(),
        file_name,
        size_bytes,
        duration_sec,
        width,
        height,
        fps,
        video_codec,
        video_bitrate_kbps,
        has_audio,
        audio_codec,
        audio_bitrate_kbps,
        audio_channels,
        audio_sample_rate,
        rotation,
    })
}

#[cfg(test)]
mod tests {
    use super::parse_ffmpeg_stderr;
    use std::path::Path;

    #[test]
    fn parses_real_keeper_stderr() {
        let sample = r#"
Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'C:\Users\tansor\Desktop\keeper202612251348.mp4':
  Duration: 00:05:00.16, start: 0.000000, bitrate: 15990 kb/s
  Stream #0:0[0x1](und): Video: h264 (Main) (avc1 / 0x31637661), yuv420p(progressive), 2560x1504 [SAR 1:1 DAR 80:47], 15796 kb/s, 30 fps, 30 tbr, 30k tbn (default)
  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 192 kb/s (default)
At least one output file must be specified
"#;
        let info = parse_ffmpeg_stderr(
            Path::new(r"C:\Users\tansor\Desktop\keeper202612251348.mp4"),
            599_975_984,
            sample,
        )
        .expect("should parse");
        assert!((info.duration_sec - 300.16).abs() < 0.01);
        assert_eq!(info.width, 2560);
        assert_eq!(info.height, 1504);
        assert!((info.fps - 30.0).abs() < 0.01);
        assert_eq!(info.video_codec, "h264");
        assert_eq!(info.video_bitrate_kbps, Some(15796));
        assert!(info.has_audio);
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert_eq!(info.audio_sample_rate, Some(48000));
        assert_eq!(info.audio_channels, Some(2));
        assert_eq!(info.audio_bitrate_kbps, Some(192));
    }

    #[test]
    fn parses_rotated_no_audio_video() {
        let sample = r#"
  Duration: 00:00:12.50, start: 0.000000, bitrate: 8000 kb/s
  Stream #0:0(und): Video: hevc (Main), yuv420p(tv), 1920x1080, 7950 kb/s, 59.94 fps, 60 tbr
    Side data:
      displaymatrix: rotation of -90.00 degrees
"#;
        let info = parse_ffmpeg_stderr(Path::new("clip.mov"), 1024, sample).expect("should parse");
        assert!(!info.has_audio);
        assert_eq!(info.rotation, -90);
        assert_eq!(info.display_dimensions(), (1080, 1920));
        assert!((info.fps - 59.94).abs() < 0.01);
    }
}
