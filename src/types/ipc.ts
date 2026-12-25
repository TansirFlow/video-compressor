export type PresetId =
  | "share720p"
  | "balancedH265"
  | "compat1080p"
  | "hwFast"
  | "targetSize";

export type VideoCodec = "h264" | "h265" | "autoHw";

export type ResolutionCap = "original" | "p1080" | "p720" | "p480";

export type OutputMode = "sameDir" | "customDir";

export type MirrorChoice = "npmmirror" | "github";

export type JobStatus =
  | "queued"
  | "probing"
  | "encoding"
  | "completed"
  | "failed"
  | "cancelled";

export interface CompressOptions {
  preset: PresetId;
  codec: VideoCodec;
  crf: number;
  resolution: ResolutionCap;
  targetSizeMb: number | null;
  removeAudio: boolean;
  audioCopy: boolean;
  audioBitrateKbps: number;
  setsarOne: boolean;
  outputMode: OutputMode;
  customOutputDir: string | null;
  filenameSuffix: string;
}

export interface MediaInfo {
  path: string;
  fileName: string;
  sizeBytes: number;
  durationSec: number;
  width: number;
  height: number;
  fps: number;
  videoCodec: string;
  videoBitrateKbps: number | null;
  hasAudio: boolean;
  audioCodec: string | null;
  audioBitrateKbps: number | null;
  audioChannels: number | null;
  audioSampleRate: number | null;
  rotation: number;
}

export interface FfmpegInfo {
  path: string;
  source: string;
  version: string;
  ffprobePath: string | null;
  hasLibx264: boolean;
  hasLibx265: boolean;
  hwEncoders: string[];
}

export interface EnvReport {
  ffmpeg: FfmpegInfo | null;
  issues: string[];
}

export interface DownloadEvent {
  stage: string;
  downloadedBytes: number;
  totalBytes: number | null;
  percent: number;
  message: string;
}

export interface JobProgress {
  percent: number;
  frame: number;
  fps: number;
  speed: string;
  outTimeSec: number;
  encodedBytes: number;
  estimatedTotalBytes: number | null;
  etaSec: number | null;
}

export type ProbeEvent =
  | {
      event: "started";
      total: number;
    }
  | {
      event: "itemDone";
      index: number;
      total: number;
      path: string;
      media: MediaInfo | null;
      error: string | null;
    }
  | {
      event: "finished";
      total: number;
      succeeded: number;
    };

export type JobEvent =
  | {
      event: "statusChanged";
      jobId: string;
      status: JobStatus;
      outputPath: string | null;
    }
  | {
      event: "probed";
      jobId: string;
      media: MediaInfo;
      outputPath: string;
    }
  | {
      event: "progress";
      jobId: string;
      progress: JobProgress;
    }
  | {
      event: "completed";
      jobId: string;
      outputPath: string;
      inputSizeBytes: number;
      outputSizeBytes: number;
      elapsedSec: number;
      encoderUsed: string;
    }
  | {
      event: "failed";
      jobId: string;
      code: string;
      message: string;
      stderrTail: string | null;
    }
  | {
      event: "cancelled";
      jobId: string;
    };

export interface EnqueueItem {
  jobId: string;
  inputPath: string;
  options: CompressOptions;
}

export interface HistoryItem {
  id: string;
  inputPath: string;
  outputPath: string;
  preset: PresetId;
  encoderUsed: string;
  inputSizeBytes: number;
  outputSizeBytes: number;
  durationSec: number;
  elapsedSec: number;
  finishedAt: string;
}

export interface AppSettings {
  ffmpegPath: string | null;
  defaultOutputMode: OutputMode;
  defaultOutputDir: string | null;
  maxConcurrency: number;
  defaultPreset: PresetId;
  history: HistoryItem[];
}

export type LanAddressKind = "lan" | "tailscale" | "other";

export interface LanAddress {
  id: string;
  kind: LanAddressKind;
  groupLabel: string;
  interfaceName: string;
  ip: string;
}

export interface LanServerInfo {
  running: boolean;
  port: number;
  accessKey: string | null;
  addresses: LanAddress[];
  inboxDir: string;
  sharedDir: string;
}

export interface LanInboxFile {
  name: string;
  size: number;
  mtimeMs: number;
  path: string;
}

export interface LanSharedFile {
  name: string;
  size: number;
  mtimeMs: number;
}

export interface LanFilesInfo {
  inbox: LanInboxFile[];
  shared: LanSharedFile[];
}

export interface LanUploadEvent {
  path: string;
  name: string;
  size: number;
}

export interface QueueJob {
  id: string;
  inputPath: string;
  fileName: string;
  status: JobStatus | "ready";
  media: MediaInfo | null;
  outputPath: string | null;
  progress: JobProgress | null;
  outputSizeBytes: number | null;
  elapsedSec: number | null;
  encoderUsed: string | null;
  errorMessage: string | null;
  stderrTail: string | null;
}

export interface AppErrorPayload {
  code: string;
  message: string;
  stderrTail?: string;
}
