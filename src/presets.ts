import {
  CompressOptions,
  PresetId,
  ResolutionCap,
  VideoCodec,
} from "./types/ipc";

export interface PresetMeta {
  id: PresetId;
  name: string;
  tag: string;
  desc: string;
  codec: VideoCodec;
  crf: number;
  resolution: ResolutionCap;
  suffix: string;
}

export const PRESETS: PresetMeta[] = [
  {
    id: "share720p",
    name: "小体积传输",
    tag: "推荐",
    desc: "720p · H.264 CRF 22 · 微信/邮件/上传",
    codec: "h264",
    crf: 22,
    resolution: "p720",
    suffix: "_720p",
  },
  {
    id: "balancedH265",
    name: "均衡画质",
    tag: "H.265",
    desc: "原分辨率 · HEVC CRF 23 · 高效归档",
    codec: "h265",
    crf: 23,
    resolution: "original",
    suffix: "_hevc",
  },
  {
    id: "compat1080p",
    name: "强兼容 1080p",
    tag: "通用",
    desc: "1080p · H.264 CRF 23 · 跨设备直播",
    codec: "h264",
    crf: 23,
    resolution: "p1080",
    suffix: "_1080p",
  },
  {
    id: "hwFast",
    name: "极速硬件压制",
    tag: "GPU",
    desc: "优先 NVENC / QSV / AMF · 长片快压",
    codec: "autoHw",
    crf: 23,
    resolution: "original",
    suffix: "_hw",
  },
  {
    id: "targetSize",
    name: "指定体积上限",
    tag: "限额",
    desc: "按目标 MB 自动计算码率上限",
    codec: "h264",
    crf: 23,
    resolution: "p720",
    suffix: "_target",
  },
];

export function optionsFromPreset(
  presetId: PresetId,
  prev?: Partial<CompressOptions>
): CompressOptions {
  const meta = PRESETS.find((p) => p.id === presetId) ?? PRESETS[0];
  return {
    preset: meta.id,
    codec: meta.codec,
    crf: meta.crf,
    resolution: meta.resolution,
    targetSizeMb: prev?.targetSizeMb ?? 50,
    removeAudio: prev?.removeAudio ?? false,
    audioCopy: prev?.audioCopy ?? true,
    audioBitrateKbps: prev?.audioBitrateKbps ?? 128,
    setsarOne: prev?.setsarOne ?? false,
    outputMode: prev?.outputMode ?? "sameDir",
    customOutputDir: prev?.customOutputDir ?? null,
    filenameSuffix: meta.suffix,
  };
}

export function formatBytes(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes) || bytes < 0) return "-";
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(1)} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb.toFixed(mb >= 100 ? 1 : 2)} MB`;
  return `${(mb / 1024).toFixed(2)} GB`;
}

export function formatDuration(sec: number | null | undefined): string {
  if (sec == null || !Number.isFinite(sec) || sec <= 0) return "--:--";
  const s = Math.round(sec);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  if (h > 0) {
    return `${h}:${String(m).padStart(2, "0")}:${String(r).padStart(2, "0")}`;
  }
  return `${String(m).padStart(2, "0")}:${String(r).padStart(2, "0")}`;
}

export function formatReduction(
  inputBytes: number,
  outputBytes: number | null | undefined
): string | null {
  if (!outputBytes || inputBytes <= 0) return null;
  const pct = ((outputBytes - inputBytes) / inputBytes) * 100;
  if (pct <= 0) {
    return `${pct.toFixed(1)}%`;
  }
  return `+${pct.toFixed(1)}%`;
}

export function baseName(filePath: string): string {
  const parts = filePath.split(/[/\\]/);
  return parts[parts.length - 1] || filePath;
}

export function presetName(id: PresetId): string {
  return PRESETS.find((p) => p.id === id)?.name ?? id;
}

export function sourceLabel(source: string): string {
  switch (source) {
    case "manual":
      return "手动指定";
    case "sidecar":
      return "内置";
    case "app_data":
      return "已下载";
    case "local_programs":
      return "用户目录";
    case "system_path":
      return "系统 PATH";
    default:
      return source;
  }
}

export function extractErrorMessage(err: unknown): string {
  if (typeof err === "string") return err;
  if (err && typeof err === "object" && "message" in err) {
    return String((err as { message: unknown }).message);
  }
  return "操作失败，请重试";
}
