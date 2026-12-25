use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("未检测到可用的 FFmpeg，请在设置中指定路径或点击一键下载")]
    FfmpegMissing,

    #[error("源文件不存在：{0}")]
    SourceNotFound(String),

    #[error("无法解析视频信息：{0}")]
    InvalidMedia(String),

    #[error("输出路径不能与源文件相同")]
    SameInputOutput,

    #[error("磁盘空间不足（可用 {available_mb} MB，需要约 {required_mb} MB）")]
    InsufficientDiskSpace { available_mb: u64, required_mb: u64 },

    #[error("参数无效：{0}")]
    InvalidInput(String),

    #[error("压制失败：{message}")]
    EncodeFailed {
        message: String,
        stderr_tail: String,
    },

    #[error("下载失败：{0}")]
    DownloadFailed(String),

    #[error("任务已取消")]
    Cancelled,

    #[error("IO 错误：{0}")]
    Io(String),
}

impl AppError {
    pub fn code(&self) -> &'static str {
        match self {
            AppError::FfmpegMissing => "ffmpeg_missing",
            AppError::SourceNotFound(_) => "source_not_found",
            AppError::InvalidMedia(_) => "invalid_media",
            AppError::SameInputOutput => "same_input_output",
            AppError::InsufficientDiskSpace { .. } => "insufficient_disk_space",
            AppError::InvalidInput(_) => "invalid_input",
            AppError::EncodeFailed { .. } => "encode_failed",
            AppError::DownloadFailed(_) => "download_failed",
            AppError::Cancelled => "cancelled",
            AppError::Io(_) => "io_error",
        }
    }
}

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        AppError::Io(err.to_string())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SerializedError<'a> {
    code: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    stderr_tail: Option<&'a str>,
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let stderr_tail = match self {
            AppError::EncodeFailed { stderr_tail, .. } if !stderr_tail.is_empty() => {
                Some(stderr_tail.as_str())
            }
            _ => None,
        };
        SerializedError {
            code: self.code(),
            message: self.to_string(),
            stderr_tail,
        }
        .serialize(serializer)
    }
}
