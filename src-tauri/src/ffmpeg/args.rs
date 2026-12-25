use crate::error::AppError;
use crate::jobs::model::{CompressOptions, MediaInfo, OutputMode, PresetId, VideoCodec};
use std::path::{Path, PathBuf};

fn sanitize_suffix(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "_compressed".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn resolve_output_path(input: &Path, opts: &CompressOptions) -> Result<PathBuf, AppError> {
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::InvalidInput("无效的源文件名".into()))?;

    let parent_dir = match opts.output_mode {
        OutputMode::SameDir => input
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| AppError::InvalidInput("无法确定源文件所在目录".into()))?,
        OutputMode::CustomDir => {
            let dir = opts
                .custom_output_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::InvalidInput("请先选择自定义输出目录".into()))?;
            PathBuf::from(dir)
        }
    };

    let suffix = sanitize_suffix(&opts.filename_suffix);
    let mut candidate = parent_dir.join(format!("{stem}{suffix}.mp4"));

    // 永远避免覆盖原文件
    if candidate == input {
        candidate = parent_dir.join(format!("{stem}{suffix}_out.mp4"));
    }

    let mut idx = 1u32;
    while candidate.exists() || candidate == input {
        candidate = parent_dir.join(format!("{stem}{suffix} ({idx}).mp4"));
        idx += 1;
        if idx > 999 {
            return Err(AppError::InvalidInput("同名输出文件过多，请更换输出目录".into()));
        }
    }

    Ok(candidate)
}

pub fn pick_hw_encoder(hw_encoders: &[String]) -> Option<&'static str> {
    let priority = [
        "hevc_nvenc",
        "h264_nvenc",
        "hevc_qsv",
        "h264_qsv",
        "hevc_amf",
        "h264_amf",
    ];
    priority
        .into_iter()
        .find(|cand| hw_encoders.iter().any(|h| h == cand))
}

pub fn calculate_target_video_kbps(
    target_mb: f64,
    duration_sec: f64,
    audio_kbps: u32,
) -> Result<u32, AppError> {
    if target_mb <= 0.5 || duration_sec <= 0.5 {
        return Err(AppError::InvalidInput(
            "目标体积须大于 0.5 MB 且视频时长须大于 0.5 秒".into(),
        ));
    }
    // 预留 5% 给 MP4 容器封装与码率波动
    let total_kbps = (target_mb * 8192.0 * 0.95) / duration_sec;
    let video_kbps = total_kbps - audio_kbps as f64;
    if video_kbps < 120.0 {
        return Ok(120);
    }
    Ok(video_kbps.round() as u32)
}

fn effective_audio_kbps(media: &MediaInfo, opts: &CompressOptions) -> (bool, u32) {
    if !media.has_audio || opts.remove_audio {
        return (false, 0);
    }
    let can_copy = opts.audio_copy
        && media.audio_codec.as_deref() == Some("aac")
        && media.audio_bitrate_kbps.unwrap_or(192) <= 192;
    if can_copy {
        (true, media.audio_bitrate_kbps.unwrap_or(192))
    } else {
        (false, opts.audio_bitrate_kbps.clamp(64, 256))
    }
}

pub fn build_encode_args(
    input: &Path,
    output_part: &Path,
    media: &MediaInfo,
    opts: &CompressOptions,
    hw_encoders: &[String],
) -> Result<(Vec<String>, String), AppError> {
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostats".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-i".into(),
        input.to_string_lossy().to_string(),
    ];

    // 只取第一路视频与可选的第一路音频，避免异常字幕/数据流干扰 MP4 封装
    args.extend(["-map".into(), "0:v:0".into()]);
    if media.has_audio && !opts.remove_audio {
        args.extend(["-map".into(), "0:a:0?".into()]);
    }
    if opts.remove_audio {
        args.push("-an".into());
    }

    // 视频滤镜：仅在原显示高度大于上限时缩小，绝不放大
    let (_, display_h) = media.display_dimensions();
    let mut vf_parts: Vec<String> = Vec::new();
    if let Some(max_h) = opts.resolution.max_height() {
        if display_h > max_h {
            vf_parts.push(format!("scale=-2:{max_h}:flags=lanczos"));
        }
    }
    if opts.setsar_one {
        vf_parts.push("setsar=1".into());
    }
    if !vf_parts.is_empty() {
        args.extend(["-vf".into(), vf_parts.join(",")]);
    }

    let (audio_copy, est_audio_kbps) = effective_audio_kbps(media, opts);
    let crf = opts.crf.clamp(16, 35);

    let encoder_used: String = match opts.preset {
        PresetId::TargetSize => {
            let target_mb = opts.target_size_mb.unwrap_or(50.0);
            let video_kbps =
                calculate_target_video_kbps(target_mb, media.duration_sec, est_audio_kbps)?;
            let maxrate = ((video_kbps as f64) * 1.15).round() as u32;
            let bufsize = maxrate * 2;
            let enc = match opts.codec {
                VideoCodec::H265 => "libx265",
                _ => "libx264",
            };
            args.extend([
                "-c:v".into(),
                enc.into(),
                "-preset".into(),
                "medium".into(),
                "-b:v".into(),
                format!("{video_kbps}k"),
                "-maxrate".into(),
                format!("{maxrate}k"),
                "-bufsize".into(),
                format!("{bufsize}k"),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]);
            if enc == "libx265" {
                args.extend(["-tag:v".into(), "hvc1".into()]);
            } else {
                args.extend(["-profile:v".into(), "high".into(), "-level:v".into(), "4.1".into()]);
            }
            enc.into()
        }
        PresetId::HwFast => {
            if let Some(hw) = pick_hw_encoder(hw_encoders) {
                args.extend(["-c:v".into(), hw.into()]);
                if hw.ends_with("_nvenc") {
                    args.extend([
                        "-preset".into(),
                        "p5".into(),
                        "-rc".into(),
                        "vbr".into(),
                        "-cq".into(),
                        crf.saturating_add(2).to_string(),
                        "-b:v".into(),
                        "0".into(),
                    ]);
                } else if hw.ends_with("_qsv") {
                    args.extend([
                        "-preset".into(),
                        "medium".into(),
                        "-global_quality".into(),
                        crf.saturating_add(2).to_string(),
                    ]);
                } else {
                    args.extend([
                        "-quality".into(),
                        "balanced".into(),
                        "-rc".into(),
                        "cqp".into(),
                        "-qp_i".into(),
                        crf.saturating_add(2).to_string(),
                        "-qp_p".into(),
                        crf.saturating_add(2).to_string(),
                    ]);
                }
                args.extend(["-pix_fmt".into(), "yuv420p".into()]);
                if hw.starts_with("hevc_") {
                    args.extend(["-tag:v".into(), "hvc1".into()]);
                }
                hw.into()
            } else {
                // 无可用硬件编码器时自动回退 libx264
                args.extend([
                    "-c:v".into(),
                    "libx264".into(),
                    "-preset".into(),
                    "fast".into(),
                    "-crf".into(),
                    crf.to_string(),
                    "-pix_fmt".into(),
                    "yuv420p".into(),
                ]);
                "libx264".into()
            }
        }
        PresetId::Share720p => {
            let enc = match opts.codec {
                VideoCodec::H265 => "libx265",
                _ => "libx264",
            };
            args.extend([
                "-c:v".into(),
                enc.into(),
                "-preset".into(),
                "slow".into(),
                "-crf".into(),
                crf.to_string(),
                "-maxrate".into(),
                "2200k".into(),
                "-bufsize".into(),
                "4400k".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]);
            if enc == "libx265" {
                args.extend(["-tag:v".into(), "hvc1".into()]);
            } else {
                args.extend(["-profile:v".into(), "high".into(), "-level:v".into(), "4.0".into()]);
            }
            enc.into()
        }
        PresetId::BalancedH265 => {
            let enc = match opts.codec {
                VideoCodec::H264 => "libx264",
                _ => "libx265",
            };
            args.extend([
                "-c:v".into(),
                enc.into(),
                "-preset".into(),
                "medium".into(),
                "-crf".into(),
                crf.to_string(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]);
            if enc == "libx265" {
                args.extend(["-tag:v".into(), "hvc1".into()]);
            } else {
                args.extend(["-profile:v".into(), "high".into(), "-level:v".into(), "4.1".into()]);
            }
            enc.into()
        }
        PresetId::Compat1080p => {
            let enc = match opts.codec {
                VideoCodec::H265 => "libx265",
                _ => "libx264",
            };
            args.extend([
                "-c:v".into(),
                enc.into(),
                "-preset".into(),
                "medium".into(),
                "-crf".into(),
                crf.to_string(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]);
            if enc == "libx265" {
                args.extend(["-tag:v".into(), "hvc1".into()]);
            } else {
                args.extend(["-profile:v".into(), "high".into(), "-level:v".into(), "4.1".into()]);
            }
            enc.into()
        }
    };

    // 音频处理
    if media.has_audio && !opts.remove_audio {
        if audio_copy {
            args.extend(["-c:a".into(), "copy".into()]);
        } else {
            args.extend([
                "-c:a".into(),
                "aac".into(),
                "-b:a".into(),
                format!("{est_audio_kbps}k"),
                "-ac".into(),
                "2".into(),
            ]);
        }
    }

    args.extend([
        "-movflags".into(),
        "+faststart".into(),
        "-map_metadata".into(),
        "0".into(),
        "-f".into(),
        "mp4".into(),
        output_part.to_string_lossy().to_string(),
    ]);

    Ok((args, encoder_used))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::model::ResolutionCap;

    fn sample_media() -> MediaInfo {
        MediaInfo {
            path: r"C:\测试 目录\keeper (1).mp4".into(),
            file_name: "keeper (1).mp4".into(),
            size_bytes: 599_975_984,
            duration_sec: 300.16,
            width: 2560,
            height: 1504,
            fps: 30.0,
            video_codec: "h264".into(),
            video_bitrate_kbps: Some(15796),
            has_audio: true,
            audio_codec: Some("aac".into()),
            audio_bitrate_kbps: Some(192),
            audio_channels: Some(2),
            audio_sample_rate: Some(48000),
            rotation: 0,
        }
    }

    #[test]
    fn share_720p_matches_golden_preset() {
        let opts = CompressOptions::default();
        let (args, enc) = build_encode_args(
            Path::new(r"C:\测试 目录\keeper (1).mp4"),
            Path::new(r"C:\测试 目录\keeper (1)_720p.mp4.part"),
            &sample_media(),
            &opts,
            &[],
        )
        .unwrap();
        assert_eq!(enc, "libx264");
        assert!(args.contains(&"scale=-2:720:flags=lanczos".to_string()));
        assert!(args.contains(&"2200k".to_string()));
        assert!(args.contains(&"+faststart".to_string()));
        assert!(args.contains(&"copy".to_string()));
    }

    #[test]
    fn never_upscales_small_video() {
        let mut m = sample_media();
        m.width = 854;
        m.height = 480;
        let opts = CompressOptions {
            resolution: ResolutionCap::P720,
            ..Default::default()
        };
        let (args, _) =
            build_encode_args(Path::new("a.mp4"), Path::new("b.part"), &m, &opts, &[]).unwrap();
        assert!(!args.contains(&"-vf".to_string()));
    }

    #[test]
    fn transcodes_non_aac_audio_and_skips_when_absent() {
        let mut m = sample_media();
        m.audio_codec = Some("opus".into());
        let opts = CompressOptions::default();
        let (args, _) =
            build_encode_args(Path::new("a.mkv"), Path::new("b.part"), &m, &opts, &[]).unwrap();
        assert!(args.contains(&"aac".to_string()));

        m.has_audio = false;
        let (args_no_audio, _) =
            build_encode_args(Path::new("a.mkv"), Path::new("b.part"), &m, &opts, &[]).unwrap();
        assert!(!args_no_audio.contains(&"-c:a".to_string()));
    }

    #[test]
    fn removes_audio_when_requested_without_using_audio_budget() {
        let media = sample_media();
        let opts = CompressOptions {
            preset: PresetId::TargetSize,
            target_size_mb: Some(50.0),
            remove_audio: true,
            ..Default::default()
        };

        let (args, _) =
            build_encode_args(Path::new("a.mp4"), Path::new("b.part"), &media, &opts, &[]).unwrap();

        assert!(args.contains(&"-an".to_string()));
        assert!(!args.contains(&"0:a:0?".to_string()));
        assert!(!args.contains(&"-c:a".to_string()));
        assert_eq!(effective_audio_kbps(&media, &opts), (false, 0));

        let bitrate_index = args.iter().position(|arg| arg == "-b:v").unwrap();
        let expected =
            calculate_target_video_kbps(50.0, media.duration_sec, 0).unwrap();
        assert_eq!(args[bitrate_index + 1], format!("{expected}k"));
    }

    #[test]
    fn picks_nvenc_when_available() {
        let opts = CompressOptions {
            preset: PresetId::HwFast,
            codec: VideoCodec::AutoHw,
            ..Default::default()
        };
        let (args, enc) = build_encode_args(
            Path::new("a.mp4"),
            Path::new("b.part"),
            &sample_media(),
            &opts,
            &["h264_qsv".into(), "hevc_nvenc".into()],
        )
        .unwrap();
        assert_eq!(enc, "hevc_nvenc");
        assert!(args.contains(&"hvc1".to_string()));
    }

    #[test]
    fn computes_target_size_bitrate() {
        // 50 MB / 300s * 8192 * 0.95 - 192 ≈ 1105 kbps
        let kb = calculate_target_video_kbps(50.0, 300.0, 192).unwrap();
        assert!((1050..=1150).contains(&kb), "got {kb}");
    }

    #[test]
    fn sanitizes_output_suffix() {
        let opts = CompressOptions {
            filename_suffix: "_a/b:*?".into(),
            ..Default::default()
        };
        let out = resolve_output_path(Path::new(r"C:\nonexistent_dir_xyz\demo.mp4"), &opts).unwrap();
        assert_eq!(
            out.file_name().unwrap().to_string_lossy(),
            "demo_ab.mp4"
        );
    }
}
