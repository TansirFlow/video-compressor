use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PresetId {
    Share720p,
    BalancedH265,
    Compat1080p,
    HwFast,
    TargetSize,
}

impl PresetId {
    pub fn default_suffix(self) -> &'static str {
        match self {
            PresetId::Share720p => "_720p",
            PresetId::BalancedH265 => "_hevc",
            PresetId::Compat1080p => "_1080p",
            PresetId::HwFast => "_hw",
            PresetId::TargetSize => "_target",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VideoCodec {
    H264,
    H265,
    AutoHw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResolutionCap {
    Original,
    P1080,
    P720,
    P480,
}

impl ResolutionCap {
    pub fn max_height(self) -> Option<u32> {
        match self {
            ResolutionCap::Original => None,
            ResolutionCap::P1080 => Some(1080),
            ResolutionCap::P720 => Some(720),
            ResolutionCap::P480 => Some(480),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutputMode {
    SameDir,
    CustomDir,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompressOptions {
    pub preset: PresetId,
    pub codec: VideoCodec,
    pub crf: u8,
    pub resolution: ResolutionCap,
    pub target_size_mb: Option<f64>,
    #[serde(default)]
    pub remove_audio: bool,
    pub audio_copy: bool,
    pub audio_bitrate_kbps: u32,
    pub setsar_one: bool,
    pub output_mode: OutputMode,
    pub custom_output_dir: Option<String>,
    pub filename_suffix: String,
}

impl Default for CompressOptions {
    fn default() -> Self {
        Self {
            preset: PresetId::Share720p,
            codec: VideoCodec::H264,
            crf: 22,
            resolution: ResolutionCap::P720,
            target_size_mb: Some(50.0),
            remove_audio: false,
            audio_copy: true,
            audio_bitrate_kbps: 128,
            setsar_one: false,
            output_mode: OutputMode::SameDir,
            custom_output_dir: None,
            filename_suffix: "_720p".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    pub path: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub duration_sec: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_codec: String,
    pub video_bitrate_kbps: Option<u32>,
    pub has_audio: bool,
    pub audio_codec: Option<String>,
    pub audio_bitrate_kbps: Option<u32>,
    pub audio_channels: Option<u32>,
    pub audio_sample_rate: Option<u32>,
    pub rotation: i32,
}

impl MediaInfo {
    /// 旋转 90/270 度后的显示尺寸
    pub fn display_dimensions(&self) -> (u32, u32) {
        let r = self.rotation.abs() % 180;
        if r == 90 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegInfo {
    pub path: String,
    pub source: String,
    pub version: String,
    pub ffprobe_path: Option<String>,
    pub has_libx264: bool,
    pub has_libx265: bool,
    pub hw_encoders: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvReport {
    pub ffmpeg: Option<FfmpegInfo>,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MirrorChoice {
    Npmmirror,
    Github,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadEvent {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: f64,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobStatus {
    Queued,
    Probing,
    Encoding,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobProgress {
    pub percent: f64,
    pub frame: u64,
    pub fps: f64,
    pub speed: String,
    pub out_time_sec: f64,
    pub encoded_bytes: u64,
    pub estimated_total_bytes: Option<u64>,
    pub eta_sec: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnqueueItem {
    pub job_id: String,
    pub input_path: String,
    pub options: CompressOptions,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum ProbeEvent {
    #[serde(rename_all = "camelCase")]
    Started {
        total: usize,
    },
    #[serde(rename_all = "camelCase")]
    ItemDone {
        index: usize,
        total: usize,
        path: String,
        media: Option<MediaInfo>,
        error: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Finished {
        total: usize,
        succeeded: usize,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum JobEvent {
    #[serde(rename_all = "camelCase")]
    StatusChanged {
        job_id: String,
        status: JobStatus,
        output_path: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Probed {
        job_id: String,
        media: MediaInfo,
        output_path: String,
    },
    #[serde(rename_all = "camelCase")]
    Progress {
        job_id: String,
        progress: JobProgress,
    },
    #[serde(rename_all = "camelCase")]
    Completed {
        job_id: String,
        output_path: String,
        input_size_bytes: u64,
        output_size_bytes: u64,
        elapsed_sec: f64,
        encoder_used: String,
    },
    #[serde(rename_all = "camelCase")]
    Failed {
        job_id: String,
        code: String,
        message: String,
        stderr_tail: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Cancelled {
        job_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub id: String,
    pub input_path: String,
    pub output_path: String,
    pub preset: PresetId,
    pub encoder_used: String,
    pub input_size_bytes: u64,
    pub output_size_bytes: u64,
    pub duration_sec: f64,
    pub elapsed_sec: f64,
    pub finished_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub ffmpeg_path: Option<String>,
    pub default_output_mode: OutputMode,
    pub default_output_dir: Option<String>,
    pub max_concurrency: usize,
    pub default_preset: PresetId,
    pub history: Vec<HistoryItem>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            ffmpeg_path: None,
            default_output_mode: OutputMode::SameDir,
            default_output_dir: None,
            max_concurrency: 1,
            default_preset: PresetId::Share720p,
            history: Vec::new(),
        }
    }
}
