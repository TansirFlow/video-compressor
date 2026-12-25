import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Copy,
  Cpu,
  Download,
  Film,
  FolderOpen,
  History,
  Link2,
  Loader2,
  Network,
  Play,
  QrCode,
  RadioTower,
  RefreshCw,
  Router,
  RotateCcw,
  Settings,
  Smartphone,
  Square,
  Trash2,
  Upload,
  Wifi,
  WifiOff,
  X,
} from "lucide-react";
import {
  AppSettings,
  CompressOptions,
  DownloadEvent,
  EnqueueItem,
  EnvReport,
  JobEvent,
  LanAddress,
  LanAddressKind,
  LanFilesInfo,
  LanServerInfo,
  LanSharedFile,
  LanUploadEvent,
  MediaInfo,
  MirrorChoice,
  PresetId,
  ProbeEvent,
  QueueJob,
  ResolutionCap,
  VideoCodec,
} from "./types/ipc";
import {
  baseName,
  extractErrorMessage,
  formatBytes,
  formatDuration,
  formatReduction,
  optionsFromPreset,
  presetName,
  PRESETS,
  sourceLabel,
} from "./presets";

const VIDEO_FILTERS = [
  {
    name: "视频文件",
    extensions: [
      "mp4",
      "mov",
      "mkv",
      "avi",
      "webm",
      "flv",
      "wmv",
      "m4v",
      "ts",
      "mts",
      "m2ts",
      "mpg",
      "mpeg",
    ],
  },
];

const STATUS_LABELS: Record<QueueJob["status"], string> = {
  ready: "待压制",
  queued: "排队中",
  probing: "解析中",
  encoding: "压制中",
  completed: "已完成",
  failed: "失败",
  cancelled: "已取消",
};

interface ImportProgressState {
  current: number;
  total: number;
  currentFile: string;
  indeterminate: boolean;
}

function validateTargetSize(raw: string): { value: number | null; error: string | null } {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { value: null, error: "请输入目标体积上限（1–4096 MB）" };
  }
  if (!/^\d+(\.\d+)?$/.test(trimmed)) {
    return { value: null, error: "请输入有效数字，例如 25、50 或 80.5" };
  }
  const num = Number(trimmed);
  if (!Number.isFinite(num)) {
    return { value: null, error: "请输入有效数字，例如 25、50 或 80.5" };
  }
  if (num < 1 || num > 4096) {
    return { value: null, error: "目标体积需在 1–4096 MB 之间" };
  }
  return { value: num, error: null };
}

function validateLanPort(raw: string): { value: number | null; error: string | null } {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) {
    return { value: null, error: "请输入 1024–65535 之间的整数端口" };
  }
  const port = Number(trimmed);
  if (!Number.isInteger(port) || port < 1024 || port > 65535) {
    return { value: null, error: "端口需在 1024–65535 之间" };
  }
  return { value: port, error: null };
}

const LAN_GROUP_ORDER: LanAddressKind[] = ["lan", "tailscale", "other"];

function preferredLanAddressId(
  addresses: LanAddress[],
  currentId: string | null
): string | null {
  if (currentId && addresses.some((address) => address.id === currentId)) {
    return currentId;
  }
  for (const kind of LAN_GROUP_ORDER) {
    const match = addresses.find((address) => address.kind === kind);
    if (match) return match.id;
  }
  return addresses[0]?.id ?? null;
}

function makeId(): string {
  if (typeof crypto !== "undefined" && crypto.randomUUID) {
    return crypto.randomUUID();
  }
  return `${Date.now()}-${Math.random().toString(16).slice(2)}`;
}

export default function App() {
  const [env, setEnv] = useState<EnvReport | null>(null);
  const [detecting, setDetecting] = useState(true);
  const [settings, setSettings] = useState<AppSettings>({
    ffmpegPath: null,
    defaultOutputMode: "sameDir",
    defaultOutputDir: null,
    maxConcurrency: 1,
    defaultPreset: "share720p",
    history: [],
  });
  const [options, setOptions] = useState<CompressOptions>(() =>
    optionsFromPreset("share720p")
  );
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [jobs, setJobs] = useState<QueueJob[]>([]);
  const [activeTab, setActiveTab] = useState<"queue" | "history">("queue");
  const [isDragging, setIsDragging] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  // 下载 FFmpeg 状态
  const [mirror, setMirror] = useState<MirrorChoice>("npmmirror");
  const [downloading, setDownloading] = useState(false);
  const [dlEvent, setDlEvent] = useState<DownloadEvent | null>(null);

  // 设置弹窗
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [draftFfmpegPath, setDraftFfmpegPath] = useState("");
  const [draftOutputDir, setDraftOutputDir] = useState("");
  const [draftConcurrency, setDraftConcurrency] = useState(1);

  // 错误详情展开
  const [expandedErrIds, setExpandedErrIds] = useState<Record<string, boolean>>({});

  // 导入解析进度条
  const [importProgress, setImportProgress] = useState<ImportProgressState | null>(null);

  // 目标体积自由输入草稿与校验错误
  const [targetSizeDraft, setTargetSizeDraft] = useState("50");
  const [targetSizeError, setTargetSizeError] = useState<string | null>(null);
  const targetSizeInputRef = useRef<HTMLInputElement | null>(null);

  // 手机互传
  const [lanOpen, setLanOpen] = useState(false);
  const [lanInfo, setLanInfo] = useState<LanServerInfo | null>(null);
  const [lanFiles, setLanFiles] = useState<LanFilesInfo | null>(null);
  const [lanPortDraft, setLanPortDraft] = useState("8765");
  const [lanSelectedId, setLanSelectedId] = useState<string | null>(null);
  const [lanQrSvg, setLanQrSvg] = useState("");
  const [lanBusy, setLanBusy] = useState(false);
  const [lanError, setLanError] = useState<string | null>(null);
  const [lanCopied, setLanCopied] = useState(false);

  const jobsRef = useRef(jobs);
  jobsRef.current = jobs;

  const refreshEnv = useCallback(async () => {
    setDetecting(true);
    try {
      const report = await invoke<EnvReport>("detect_environment");
      setEnv(report);
    } catch (e) {
      setNotice(extractErrorMessage(e));
    } finally {
      setDetecting(false);
    }
  }, []);

  const refreshSettings = useCallback(async () => {
    try {
      const s = await invoke<AppSettings>("get_settings");
      setSettings(s);
      setOptions((prev) =>
        optionsFromPreset(s.defaultPreset ?? prev.preset, {
          outputMode: s.defaultOutputMode,
          customOutputDir: s.defaultOutputDir,
        })
      );
    } catch (e) {
      setNotice(extractErrorMessage(e));
    }
  }, []);

  useEffect(() => {
    void refreshSettings().then(() => refreshEnv());
  }, [refreshEnv, refreshSettings]);

  const addPaths = useCallback(async (paths: string[]) => {
    if (paths.length === 0) return;
    setNotice(null);

    const existing = new Set(jobsRef.current.map((j) => j.inputPath));
    const unique = paths.filter((p) => !existing.has(p));

    if (unique.length === 0) {
      setNotice("所选文件已在列表中。");
      return;
    }

    setImportProgress({
      current: 0,
      total: unique.length,
      currentFile: baseName(unique[0]),
      indeterminate: true,
    });
    setActiveTab("queue");

    const failedMessages: string[] = [];
    let addedCount = 0;

    const channel = new Channel<ProbeEvent>();
    channel.onmessage = (ev) => {
      switch (ev.event) {
        case "started":
          setImportProgress({
            current: 0,
            total: ev.total,
            currentFile: ev.total > 0 ? "正在读取视频信息..." : "",
            indeterminate: true,
          });
          break;
        case "itemDone":
          setImportProgress({
            current: ev.index,
            total: ev.total,
            currentFile: baseName(ev.path),
            indeterminate: false,
          });
          if (ev.media) {
            const media = ev.media;
            addedCount += 1;
            setJobs((prev) => {
              if (prev.some((j) => j.inputPath === media.path)) return prev;
              return [
                ...prev,
                {
                  id: makeId(),
                  inputPath: media.path,
                  fileName: media.fileName,
                  status: "ready",
                  media,
                  outputPath: null,
                  progress: null,
                  outputSizeBytes: null,
                  elapsedSec: null,
                  encoderUsed: null,
                  errorMessage: null,
                  stderrTail: null,
                },
              ];
            });
          } else if (ev.error) {
            failedMessages.push(`${baseName(ev.path)}：${ev.error}`);
          }
          break;
        case "finished":
          break;
      }
    };

    try {
      await invoke<MediaInfo[]>("probe_paths", {
        paths: unique,
        onProgress: channel,
      });
      if (failedMessages.length > 0) {
        setNotice(
          `部分文件导入失败（${failedMessages.length} 个）：${failedMessages.slice(0, 2).join("；")}`
        );
      } else if (addedCount === 0) {
        setNotice("未找到可识别的视频文件。");
      }
    } catch (err) {
      setNotice(extractErrorMessage(err));
    } finally {
      window.setTimeout(() => {
        setImportProgress(null);
      }, 280);
    }
  }, []);

  const refreshLanFiles = useCallback(async (): Promise<LanFilesInfo | null> => {
    try {
      const files = await invoke<LanFilesInfo>("list_lan_files");
      setLanFiles(files);
      return files;
    } catch {
      return null;
    }
  }, []);

  const refreshLanInfo = useCallback(
    async (queueInbox = false) => {
      try {
        const info = await invoke<LanServerInfo>("lan_server_info");
        setLanInfo(info);
        setLanSelectedId((current) =>
          preferredLanAddressId(info.addresses, current)
        );
        if (info.running) {
          setLanPortDraft(String(info.port));
          const files = await refreshLanFiles();
          if (queueInbox && files && files.inbox.length > 0) {
            void addPaths(files.inbox.map((file) => file.path));
          }
        }
        return info;
      } catch (err) {
        setLanError(extractErrorMessage(err));
        return null;
      }
    },
    [addPaths, refreshLanFiles]
  );

  const openLanPanel = useCallback(() => {
    setLanOpen(true);
    setLanError(null);
    void refreshLanInfo(false);
  }, [refreshLanInfo]);

  const handleStartLanServer = useCallback(async () => {
    const check = validateLanPort(lanPortDraft);
    if (check.error || check.value == null) {
      setLanError(check.error ?? "请输入有效端口");
      return;
    }

    setLanBusy(true);
    setLanError(null);
    try {
      await invoke<LanServerInfo>("start_lan_server", { port: check.value });
      const info = await refreshLanInfo(true);
      if (info?.running) {
        setLanPortDraft(String(info.port));
        const completedOutputs = jobsRef.current
          .filter((job) => job.status === "completed" && job.outputPath)
          .map((job) => ({
            inputPath: job.inputPath,
            outputPath: job.outputPath as string,
          }));
        if (completedOutputs.length > 0) {
          await Promise.allSettled(
            completedOutputs.map(({ inputPath, outputPath }) =>
              invoke<LanSharedFile | null>("publish_lan_output", {
                inputPath,
                outputPath,
              })
            )
          );
          await refreshLanFiles();
        }
      }
    } catch (err) {
      setLanError(extractErrorMessage(err));
    } finally {
      setLanBusy(false);
    }
  }, [lanPortDraft, refreshLanFiles, refreshLanInfo]);

  const handleStopLanServer = useCallback(async () => {
    setLanBusy(true);
    setLanError(null);
    try {
      await invoke("stop_lan_server");
      await refreshLanInfo(false);
      setLanQrSvg("");
    } catch (err) {
      setLanError(extractErrorMessage(err));
    } finally {
      setLanBusy(false);
    }
  }, [refreshLanInfo]);

  const handleCopyLanUrl = useCallback(async (url: string) => {
    if (!url) return;
    try {
      await navigator.clipboard.writeText(url);
    } catch {
      const textarea = document.createElement("textarea");
      textarea.value = url;
      textarea.style.position = "fixed";
      textarea.style.opacity = "0";
      document.body.appendChild(textarea);
      textarea.select();
      document.execCommand("copy");
      textarea.remove();
    }
    setLanCopied(true);
    window.setTimeout(() => setLanCopied(false), 1600);
  }, []);

  useEffect(() => {
    void refreshLanInfo(false);
  }, [refreshLanInfo]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void listen<LanUploadEvent>("lan-upload-received", (event) => {
      const uploaded = event.payload;
      void addPaths([uploaded.path]).then(() => {
        setNotice(`手机上传已加入压制队列：${uploaded.name}`);
        void refreshLanFiles();
      });
    })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => {
      if (unlisten) unlisten();
    };
  }, [addPaths, refreshLanFiles]);

  useEffect(() => {
    if (!lanOpen || !lanInfo?.running) return;
    void refreshLanFiles();
    const timer = window.setInterval(() => {
      void refreshLanFiles();
    }, 3000);
    return () => window.clearInterval(timer);
  }, [lanInfo?.running, lanOpen, refreshLanFiles]);

  // 监听 Tauri 原生拖拽
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        if (event.payload.type === "over" || event.payload.type === "enter") {
          setIsDragging(true);
        } else if (event.payload.type === "leave") {
          setIsDragging(false);
        } else if (event.payload.type === "drop") {
          setIsDragging(false);
          void addPaths(event.payload.paths);
        }
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => {
      if (unlisten) unlisten();
    };
  }, [addPaths]);

  const handleJobEvent = useCallback(
    (ev: JobEvent) => {
      const completedJob =
        ev.event === "completed"
          ? jobsRef.current.find((job) => job.id === ev.jobId)
          : null;
      setJobs((prev) =>
        prev.map((job) => {
          if (job.id !== ev.jobId) return job;
          switch (ev.event) {
            case "statusChanged":
              return {
                ...job,
                status: ev.status,
                outputPath: ev.outputPath ?? job.outputPath,
                errorMessage: null,
                stderrTail: null,
              };
            case "probed":
              return {
                ...job,
                media: ev.media,
                outputPath: ev.outputPath,
              };
            case "progress":
              return {
                ...job,
                status: "encoding",
                progress: ev.progress,
              };
            case "completed":
              return {
                ...job,
                status: "completed",
                outputPath: ev.outputPath,
                outputSizeBytes: ev.outputSizeBytes,
                elapsedSec: ev.elapsedSec,
                encoderUsed: ev.encoderUsed,
                progress: {
                  percent: 100,
                  frame: job.progress?.frame ?? 0,
                  fps: job.progress?.fps ?? 0,
                  speed: job.progress?.speed ?? "-",
                  outTimeSec: job.media?.durationSec ?? 0,
                  encodedBytes: ev.outputSizeBytes,
                  estimatedTotalBytes: ev.outputSizeBytes,
                  etaSec: 0,
                },
              };
            case "failed":
              return {
                ...job,
                status: "failed",
                errorMessage: ev.message,
                stderrTail: ev.stderrTail,
              };
            case "cancelled":
              return {
                ...job,
                status: "cancelled",
                progress: null,
              };
            default:
              return job;
          }
        })
      );

      if (ev.event === "completed") {
        void invoke<LanSharedFile | null>("publish_lan_output", {
          inputPath: completedJob?.inputPath ?? null,
          outputPath: ev.outputPath,
        })
          .then((published) => {
            if (!published) return;
            setNotice(`成片已发布到手机下载队列：${published.name}`);
            void refreshLanFiles();
          })
          .catch((err) => setNotice(extractErrorMessage(err)));
        void invoke<AppSettings>("get_settings")
          .then((s) => setSettings(s))
          .catch(() => {});
      }
    },
    [refreshLanFiles]
  );

  const startPendingJobs = useCallback(
    async (targetIds?: string[]) => {
      if (!env?.ffmpeg) {
        setNotice("请先配置或一键下载 FFmpeg。");
        return;
      }
      if (options.outputMode === "customDir" && !options.customOutputDir) {
        setNotice("请先选择自定义输出目录。");
        return;
      }

      let effectiveOptions: CompressOptions = { ...options };
      if (options.preset === "targetSize") {
        const check = validateTargetSize(targetSizeDraft);
        if (check.error || check.value == null) {
          setTargetSizeError(check.error ?? "请输入有效的目标体积");
          setNotice(check.error ?? "目标体积上限格式无效。");
          targetSizeInputRef.current?.focus();
          return;
        }
        setTargetSizeError(null);
        effectiveOptions = { ...effectiveOptions, targetSizeMb: check.value };
        setOptions((prev) => ({ ...prev, targetSizeMb: check.value }));
      }

      const targets = jobsRef.current.filter((j) => {
        if (targetIds) return targetIds.includes(j.id);
        return j.status === "ready" || j.status === "failed" || j.status === "cancelled";
      });
      if (targets.length === 0) return;

      const items: EnqueueItem[] = targets.map((j) => ({
        jobId: j.id,
        inputPath: j.inputPath,
        options: effectiveOptions,
      }));

      const channel = new Channel<JobEvent>();
      channel.onmessage = handleJobEvent;

      setNotice(null);
      try {
        await invoke<string[]>("enqueue_jobs", { items, onEvent: channel });
      } catch (e) {
        setNotice(extractErrorMessage(e));
      }
    },
    [env?.ffmpeg, handleJobEvent, options, targetSizeDraft]
  );

  const handleSelectFiles = async () => {
    const selected = await open({
      multiple: true,
      directory: false,
      filters: VIDEO_FILTERS,
    });
    if (typeof selected === "string") {
      void addPaths([selected]);
    } else if (Array.isArray(selected)) {
      void addPaths(selected);
    }
  };

  const handleSelectFolder = async () => {
    const selected = await open({
      multiple: false,
      directory: true,
    });
    if (typeof selected === "string") {
      void addPaths([selected]);
    }
  };

  const handleSelectOutputDir = async () => {
    const selected = await open({ multiple: false, directory: true });
    if (typeof selected === "string") {
      setOptions((prev) => ({
        ...prev,
        outputMode: "customDir",
        customOutputDir: selected,
      }));
    }
  };

  const handleDownloadFfmpeg = async () => {
    setDownloading(true);
    setDlEvent({
      stage: "downloading",
      downloadedBytes: 0,
      totalBytes: null,
      percent: 0,
      message: "正在初始化下载...",
    });
    setNotice(null);
    const channel = new Channel<DownloadEvent>();
    channel.onmessage = (ev) => setDlEvent(ev);
    try {
      await invoke("download_ffmpeg", { mirror, onProgress: channel });
      await refreshEnv();
    } catch (e) {
      setNotice(extractErrorMessage(e));
    } finally {
      setDownloading(false);
    }
  };

  const openSettings = () => {
    setDraftFfmpegPath(settings.ffmpegPath ?? "");
    setDraftOutputDir(settings.defaultOutputDir ?? "");
    setDraftConcurrency(settings.maxConcurrency);
    setSettingsOpen(true);
  };

  const handleSaveSettings = async () => {
    const next: AppSettings = {
      ...settings,
      ffmpegPath: draftFfmpegPath.trim() ? draftFfmpegPath.trim() : null,
      defaultOutputDir: draftOutputDir.trim() ? draftOutputDir.trim() : null,
      maxConcurrency: draftConcurrency,
      defaultPreset: options.preset,
      defaultOutputMode: options.outputMode,
    };
    try {
      await invoke("save_settings", { settings: next });
      setSettings(next);
      setSettingsOpen(false);
      await refreshEnv();
    } catch (e) {
      setNotice(extractErrorMessage(e));
    }
  };

  const handlePickFfmpegExe = async () => {
    const selected = await open({
      multiple: false,
      directory: false,
      filters: [{ name: "FFmpeg 可执行文件", extensions: ["exe"] }],
    });
    if (typeof selected === "string") {
      setDraftFfmpegPath(selected);
    }
  };

  const handlePresetClick = (id: PresetId) => {
    setOptions((prev) =>
      optionsFromPreset(id, {
        targetSizeMb: prev.targetSizeMb,
        removeAudio: prev.removeAudio,
        audioCopy: prev.audioCopy,
        audioBitrateKbps: prev.audioBitrateKbps,
        setsarOne: prev.setsarOne,
        outputMode: prev.outputMode,
        customOutputDir: prev.customOutputDir,
      })
    );
  };

  const pendingCount = useMemo(
    () =>
      jobs.filter(
        (j) => j.status === "ready" || j.status === "failed" || j.status === "cancelled"
      ).length,
    [jobs]
  );

  const runningCount = useMemo(
    () =>
      jobs.filter(
        (j) => j.status === "queued" || j.status === "probing" || j.status === "encoding"
      ).length,
    [jobs]
  );

  const finishedCount = useMemo(
    () => jobs.filter((j) => j.status === "completed").length,
    [jobs]
  );

  const outputRuleSummary =
    options.outputMode === "customDir" && options.customOutputDir
      ? `输出至 ${options.customOutputDir} · *${options.filenameSuffix}.mp4`
      : `输出至同目录 · *${options.filenameSuffix}.mp4`;

  const lanAddresses = lanInfo?.addresses ?? [];
  const selectedLanAddress =
    lanAddresses.find((address) => address.id === lanSelectedId) ??
    lanAddresses.find((address) => address.kind === "lan") ??
    lanAddresses.find((address) => address.kind === "tailscale") ??
    lanAddresses[0] ??
    null;
  const lanAccessUrl =
    lanInfo?.running && lanInfo.accessKey && selectedLanAddress
      ? `http://${selectedLanAddress.ip}:${lanInfo.port}/?key=${encodeURIComponent(
          lanInfo.accessKey
        )}`
      : "";

  useEffect(() => {
    let cancelled = false;
    if (!lanInfo?.running || !lanAccessUrl) {
      setLanQrSvg("");
      return;
    }
    void invoke<string>("lan_qr_svg", { text: lanAccessUrl })
      .then((svg) => {
        if (!cancelled) setLanQrSvg(svg);
      })
      .catch((err) => {
        if (!cancelled) {
          setLanQrSvg("");
          setLanError(extractErrorMessage(err));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [lanAccessUrl, lanInfo?.running]);

  const renderLanAddressGroups = () => {
    if (lanAddresses.length === 0) {
      return <div className="lan-queue-empty">未检测到可用 IPv4 地址</div>;
    }

    return LAN_GROUP_ORDER.map((kind) => {
      const group = lanAddresses.filter((address) => address.kind === kind);
      if (group.length === 0) return null;
      const GroupIcon =
        kind === "lan" ? Router : kind === "tailscale" ? RadioTower : Network;

      return (
        <div className="lan-network-group" key={kind}>
          <div className="lan-network-group-title">
            <span>{group[0].groupLabel}</span>
            <span>{group.length} 个地址</span>
          </div>
          <div
            className="lan-network-list"
            role="radiogroup"
            aria-label={group[0].groupLabel}
          >
            {group.map((address) => {
              const active = selectedLanAddress?.id === address.id;
              return (
                <button
                  type="button"
                  role="radio"
                  aria-checked={active}
                  className={`lan-address-option ${active ? "active" : ""}`}
                  key={address.id}
                  onClick={() => setLanSelectedId(address.id)}
                >
                  <span className="lan-address-icon">
                    <GroupIcon size={14} />
                  </span>
                  <span className="lan-address-copy">
                    <strong>{address.interfaceName}</strong>
                    <span>{address.ip}</span>
                  </span>
                  {active ? (
                    <span className="lan-address-selected">
                      <Check size={12} />
                      已选
                    </span>
                  ) : (
                    <span className="lan-address-choose">选择</span>
                  )}
                </button>
              );
            })}
          </div>
        </div>
      );
    });
  };

  return (
    <div className="app-shell">
      {/* Topbar */}
      <header className="topbar">
        <div className="brand">
          <div className="brand-icon">
            <Film size={17} />
          </div>
          <div>
            <h1>视频压制工具</h1>
            <span>Rust + Tauri v2 · 本地无损音轨/多预设压制</span>
          </div>
        </div>
        <div className="topbar-right">
          {detecting ? (
            <span className="pill">正在检测 FFmpeg...</span>
          ) : env?.ffmpeg ? (
            <>
              <span className="pill ok" title={env.ffmpeg.path}>
                <CheckCircle2 size={13} />
                FFmpeg {env.ffmpeg.version.split("-")[0]} ({sourceLabel(env.ffmpeg.source)})
              </span>
              {env.ffmpeg.hwEncoders.length > 0 && (
                <span
                  className="pill gpu"
                  title={`可用硬件编码器：${env.ffmpeg.hwEncoders.join(", ")}`}
                >
                  <Cpu size={13} />
                  {env.ffmpeg.hwEncoders[0]}
                </span>
              )}
            </>
          ) : (
            <span className="pill warn">
              <AlertTriangle size={13} />
              未检测到 FFmpeg
            </span>
          )}
          <button
            className={`btn lan-topbar-btn ${lanInfo?.running ? "running" : ""}`}
            title="局域网手机互传"
            onClick={openLanPanel}
          >
            {lanInfo?.running ? <Wifi size={14} /> : <Smartphone size={14} />}
            手机互传
            {lanInfo?.running && <span className="lan-live-dot" aria-hidden="true" />}
          </button>
          <button
            className="icon-btn"
            title="重新检测环境"
            onClick={() => void refreshEnv()}
          >
            <RefreshCw size={15} />
          </button>
          <button className="icon-btn" title="设置" onClick={openSettings}>
            <Settings size={15} />
          </button>
        </div>
      </header>

      {/* Missing FFmpeg Banner */}
      {!detecting && !env?.ffmpeg && (
        <div className="banner">
          <div className="banner-info">
            <AlertTriangle size={16} />
            <span>未检测到可用 FFmpeg。可从国内镜像一键下载（约 79 MB，带 SHA256 校验），或在设置中手动指定。</span>
          </div>
          {downloading && dlEvent ? (
            <div className="dl-progress">
              <div className="dl-bar">
                <div style={{ width: `${dlEvent.percent}%` }} />
              </div>
              <span>{dlEvent.message}</span>
            </div>
          ) : (
            <div className="banner-actions">
              <select
                value={mirror}
                onChange={(e) => setMirror(e.target.value as MirrorChoice)}
                style={{
                  padding: "4px 8px",
                  borderRadius: 6,
                  border: "1px solid var(--border)",
                  background: "var(--bg)",
                  fontSize: 12,
                }}
              >
                <option value="npmmirror">npmmirror 镜像</option>
                <option value="github">GitHub 官方</option>
              </select>
              <button className="btn primary" onClick={() => void handleDownloadFfmpeg()}>
                <Download size={14} />
                一键下载
              </button>
              <button className="btn" onClick={openSettings}>
                手动指定
              </button>
            </div>
          )}
        </div>
      )}

      {/* Workspace */}
      <div className="workspace">
        {/* Sidebar */}
        <aside className="sidebar">
          <div>
            <h2 className="section-title">场景预设</h2>
            <div className="preset-list">
              {PRESETS.map((p) => (
                <button
                  key={p.id}
                  className={`preset-card ${options.preset === p.id ? "active" : ""}`}
                  onClick={() => handlePresetClick(p.id)}
                >
                  <div className="preset-head">
                    <span>{p.name}</span>
                    <span className="preset-tag">{p.tag}</span>
                  </div>
                  <div className="preset-desc">{p.desc}</div>
                </button>
              ))}
            </div>
          </div>

          {options.preset === "targetSize" && (
            <div className="field">
              <label htmlFor="target-size-input">目标体积上限（MB）</label>
              <input
                id="target-size-input"
                ref={targetSizeInputRef}
                type="text"
                inputMode="decimal"
                placeholder="如 25、50 或 100"
                className={targetSizeError ? "input-error" : ""}
                value={targetSizeDraft}
                onChange={(e) => {
                  setTargetSizeDraft(e.target.value);
                  if (targetSizeError) setTargetSizeError(null);
                }}
                onBlur={() => {
                  const check = validateTargetSize(targetSizeDraft);
                  if (check.error || check.value == null) {
                    setTargetSizeError(check.error);
                  } else {
                    setTargetSizeError(null);
                    setTargetSizeDraft(String(check.value));
                    setOptions((prev) => ({
                      ...prev,
                      targetSizeMb: check.value,
                    }));
                  }
                }}
              />
              {targetSizeError ? (
                <div className="field-error">{targetSizeError}</div>
              ) : (
                <div className="field-hint">范围 1–4096 MB，支持小数，失焦或开始压制时校验</div>
              )}
            </div>
          )}

          <div>
            <h2 className="section-title">输出规则</h2>
            <div className="field">
              <div className="seg-group">
                <button
                  className={`seg-btn ${options.outputMode === "sameDir" ? "active" : ""}`}
                  onClick={() =>
                    setOptions((prev) => ({ ...prev, outputMode: "sameDir" }))
                  }
                >
                  同目录另存
                </button>
                <button
                  className={`seg-btn ${options.outputMode === "customDir" ? "active" : ""}`}
                  onClick={() =>
                    setOptions((prev) => ({ ...prev, outputMode: "customDir" }))
                  }
                >
                  指定目录
                </button>
              </div>
            </div>
            {options.outputMode === "customDir" && (
              <div className="field">
                <div className="path-inline">
                  <input
                    type="text"
                    readOnly
                    placeholder="请选择目录"
                    value={options.customOutputDir ?? ""}
                  />
                  <button className="btn sm" onClick={() => void handleSelectOutputDir()}>
                    浏览
                  </button>
                </div>
              </div>
            )}
            <div className="field">
              <label>文件名后缀（不覆盖原片）</label>
              <input
                type="text"
                value={options.filenameSuffix}
                onChange={(e) =>
                  setOptions((prev) => ({ ...prev, filenameSuffix: e.target.value }))
                }
              />
            </div>
          </div>

          <div>
            <button
              className="collapse-btn"
              onClick={() => setShowAdvanced((v) => !v)}
            >
              <span>高级参数</span>
              {showAdvanced ? <ChevronUp size={15} /> : <ChevronDown size={15} />}
            </button>
            {showAdvanced && (
              <div className="adv-body">
                <div className="field">
                  <label>视频编码器</label>
                  <select
                    value={options.codec}
                    onChange={(e) =>
                      setOptions((prev) => ({
                        ...prev,
                        codec: e.target.value as VideoCodec,
                      }))
                    }
                  >
                    <option value="h264">H.264 (libx264 · 最强兼容)</option>
                    <option value="h265">H.265 (libx265 · 更高压缩率)</option>
                    <option value="autoHw">自动硬件编码（GPU 优先）</option>
                  </select>
                </div>

                <div className="field">
                  <label>分辨率上限（不放大）</label>
                  <select
                    value={options.resolution}
                    onChange={(e) =>
                      setOptions((prev) => ({
                        ...prev,
                        resolution: e.target.value as ResolutionCap,
                      }))
                    }
                  >
                    <option value="original">保留原分辨率</option>
                    <option value="p1080">1080p 高</option>
                    <option value="p720">720p 高</option>
                    <option value="p480">480p 高</option>
                  </select>
                </div>

                {options.preset !== "targetSize" && (
                  <div className="field">
                    <div className="field-row">
                      <label>画质 CRF（越小越清晰）</label>
                      <span style={{ fontSize: 12, fontWeight: 600 }}>
                        {options.crf}
                      </span>
                    </div>
                    <input
                      type="range"
                      min={16}
                      max={32}
                      value={options.crf}
                      onChange={(e) =>
                        setOptions((prev) => ({
                          ...prev,
                          crf: Number(e.target.value),
                        }))
                      }
                    />
                  </div>
                )}

                <label className="check-row">
                  <input
                    type="checkbox"
                    checked={options.removeAudio}
                    onChange={(e) =>
                      setOptions((prev) => ({
                        ...prev,
                        removeAudio: e.target.checked,
                      }))
                    }
                  />
                  去除音频（输出静音视频）
                </label>

                {!options.removeAudio && (
                  <>
                    <label className="check-row">
                      <input
                        type="checkbox"
                        checked={options.audioCopy}
                        onChange={(e) =>
                          setOptions((prev) => ({
                            ...prev,
                            audioCopy: e.target.checked,
                          }))
                        }
                      />
                      AAC ≤ 192k 时直接拷贝原音轨
                    </label>

                    {!options.audioCopy && (
                      <div className="field">
                        <label>音频码率 (kbps)</label>
                        <select
                          value={options.audioBitrateKbps}
                          onChange={(e) =>
                            setOptions((prev) => ({
                              ...prev,
                              audioBitrateKbps: Number(e.target.value),
                            }))
                          }
                        >
                          <option value={96}>96 kbps</option>
                          <option value={128}>128 kbps</option>
                          <option value={160}>160 kbps</option>
                          <option value={192}>192 kbps</option>
                        </select>
                      </div>
                    )}
                  </>
                )}

                <label className="check-row" style={{ marginBottom: 0 }}>
                  <input
                    type="checkbox"
                    checked={options.setsarOne}
                    onChange={(e) =>
                      setOptions((prev) => ({
                        ...prev,
                        setsarOne: e.target.checked,
                      }))
                    }
                  />
                  强制 SAR 1:1（正方形像素）
                </label>
              </div>
            )}
          </div>
        </aside>

        {/* Main Pane */}
        <main className="main-pane">
          {notice && (
            <div className="notice">
              <span>{notice}</span>
              <button className="icon-btn" style={{ width: 24, height: 24 }} onClick={() => setNotice(null)}>
                <X size={13} />
              </button>
            </div>
          )}

          <div className={`dropzone ${isDragging ? "dragging" : ""}`}>
            <Upload size={26} className="dropzone-icon" />
            <div className="dropzone-title">拖拽视频文件或文件夹到此处</div>
            <div className="dropzone-sub">
              支持 MP4 / MOV / MKV / AVI / WebM / TS 等格式，自动保留原文件并写入临时 .part 文件
            </div>
            <div className="dropzone-actions">
              <button className="btn" onClick={() => void handleSelectFiles()}>
                <Film size={14} />
                选择视频文件
              </button>
              <button className="btn" onClick={() => void handleSelectFolder()}>
                <FolderOpen size={14} />
                选择文件夹
              </button>
            </div>
          </div>

          {importProgress && (
            <div className="import-bar" role="status" aria-live="polite">
              <div className="import-bar-head">
                <div className="import-bar-title">
                  <Loader2 size={14} className="spin" />
                  <span>
                    正在导入并解析：{importProgress.currentFile || "正在读取视频信息..."}
                  </span>
                </div>
                <span className="import-bar-count">
                  {importProgress.total > 0
                    ? `${importProgress.current} / ${importProgress.total}`
                    : "扫描中"}
                </span>
              </div>
              <div className="progress-track">
                <div
                  className={`progress-fill ${importProgress.indeterminate ? "indeterminate" : ""}`}
                  style={
                    importProgress.indeterminate
                      ? undefined
                      : {
                          width: `${
                            importProgress.total > 0
                              ? Math.min(100, (importProgress.current / importProgress.total) * 100)
                              : 100
                          }%`,
                        }
                  }
                />
              </div>
            </div>
          )}

          <div className="tabs">
            <div className="tab-group">
              <button
                className={`tab-btn ${activeTab === "queue" ? "active" : ""}`}
                onClick={() => setActiveTab("queue")}
              >
                当前队列 ({jobs.length})
              </button>
              <button
                className={`tab-btn ${activeTab === "history" ? "active" : ""}`}
                onClick={() => setActiveTab("history")}
              >
                <History size={13} style={{ verticalAlign: -2, marginRight: 4 }} />
                历史记录 ({settings.history.length})
              </button>
            </div>
            {activeTab === "history" && settings.history.length > 0 && (
              <button
                className="btn sm"
                style={{ marginBottom: 4 }}
                onClick={() => {
                  void invoke("clear_history").then(() =>
                    setSettings((s) => ({ ...s, history: [] }))
                  );
                }}
              >
                <Trash2 size={12} />
                清空历史
              </button>
            )}
          </div>

          {activeTab === "queue" ? (
            jobs.length === 0 ? (
              <div className="empty-state">
                <Film size={32} opacity={0.35} />
                <div>暂未添加视频</div>
                <div style={{ fontSize: 12 }}>拖入视频后选好预设，点击右下角「开始压制」</div>
              </div>
            ) : (
              <div className="job-scroll">
                {jobs.map((job) => {
                  const pct = job.progress?.percent ?? (job.status === "completed" ? 100 : 0);
                  const displayOutBytes =
                    job.status === "completed"
                      ? job.outputSizeBytes
                      : job.progress?.estimatedTotalBytes ?? null;
                  const reduction =
                    job.media && displayOutBytes
                      ? formatReduction(job.media.sizeBytes, displayOutBytes)
                      : null;
                  const isActive =
                    job.status === "queued" ||
                    job.status === "probing" ||
                    job.status === "encoding";
                  const errOpen = Boolean(expandedErrIds[job.id]);

                  return (
                    <div key={job.id} className={`job-card ${job.status}`}>
                      <div className="job-top">
                        <div className="job-title-wrap">
                          <div className="job-name" title={job.inputPath}>
                            {job.fileName}
                          </div>
                          {job.media && (
                            <div className="job-meta">
                              <span>
                                {job.media.width}×{job.media.height}
                              </span>
                              <span>{job.media.fps.toFixed(job.media.fps % 1 === 0 ? 0 : 2)} fps</span>
                              <span>{job.media.videoCodec.toUpperCase()}</span>
                              <span>{formatDuration(job.media.durationSec)}</span>
                              {job.media.hasAudio && (
                                <span>
                                  音频 {job.media.audioCodec?.toUpperCase() ?? "YES"}
                                  {job.media.audioBitrateKbps
                                    ? ` ${job.media.audioBitrateKbps}k`
                                    : ""}
                                </span>
                              )}
                              {job.encoderUsed && <span>编码器 {job.encoderUsed}</span>}
                            </div>
                          )}
                        </div>
                        <span className={`status-badge ${job.status}`}>
                          {STATUS_LABELS[job.status]}
                        </span>
                      </div>

                      {(job.status === "encoding" || job.status === "completed") && (
                        <div className="progress-track">
                          <div
                            className={`progress-fill ${job.status === "completed" ? "done" : ""}`}
                            style={{ width: `${pct}%` }}
                          />
                        </div>
                      )}

                      <div className="job-bottom">
                        <div className="job-stats">
                          {job.media && (
                            <span>
                              {formatBytes(job.media.sizeBytes)}
                              {displayOutBytes && (
                                <>
                                  {" → "}
                                  <strong>
                                    {job.status === "completed" ? "" : "预计 "}
                                    {formatBytes(displayOutBytes)}
                                  </strong>
                                  {reduction && (
                                    <span className="reduction-good"> ({reduction})</span>
                                  )}
                                </>
                              )}
                            </span>
                          )}
                          {job.status === "encoding" && job.progress && (
                            <>
                              <span>{pct.toFixed(1)}%</span>
                              <span>{job.progress.fps.toFixed(0)} fps</span>
                              <span>{job.progress.speed}</span>
                              {job.progress.etaSec != null && (
                                <span>剩余 {formatDuration(job.progress.etaSec)}</span>
                              )}
                            </>
                          )}
                          {job.status === "completed" && job.elapsedSec != null && (
                            <span>耗时 {formatDuration(job.elapsedSec)}</span>
                          )}
                        </div>

                        <div className="job-actions">
                          {isActive && (
                            <button
                              className="btn sm danger"
                              onClick={() =>
                                void invoke("cancel_job", { jobId: job.id })
                              }
                            >
                              <Square size={11} />
                              取消
                            </button>
                          )}
                          {(job.status === "failed" || job.status === "cancelled") && (
                            <button
                              className="btn sm"
                              onClick={() => void startPendingJobs([job.id])}
                            >
                              <RotateCcw size={11} />
                              重试
                            </button>
                          )}
                          {job.status === "completed" && job.outputPath && (
                            <>
                              <button
                                className="btn sm"
                                onClick={() =>
                                  void invoke("open_file", { path: job.outputPath })
                                }
                              >
                                <Play size={11} />
                                播放
                              </button>
                              <button
                                className="btn sm"
                                onClick={() =>
                                  void invoke("open_in_folder", {
                                    path: job.outputPath,
                                  })
                                }
                              >
                                <FolderOpen size={11} />
                                目录
                              </button>
                            </>
                          )}
                          {!isActive && (
                            <button
                              className="btn sm"
                              title="从队列移除"
                              onClick={() =>
                                setJobs((prev) => prev.filter((x) => x.id !== job.id))
                              }
                            >
                              <Trash2 size={11} />
                            </button>
                          )}
                        </div>
                      </div>

                      {job.status === "failed" && job.errorMessage && (
                        <div className="error-box">
                          <div
                            style={{
                              display: "flex",
                              justifyContent: "space-between",
                              alignItems: "center",
                            }}
                          >
                            <span>{job.errorMessage}</span>
                            {job.stderrTail && (
                              <button
                                className="btn sm"
                                onClick={() =>
                                  setExpandedErrIds((prev) => ({
                                    ...prev,
                                    [job.id]: !errOpen,
                                  }))
                                }
                              >
                                {errOpen ? "收起日志" : "查看日志"}
                              </button>
                            )}
                          </div>
                          {errOpen && job.stderrTail && (
                            <pre className="stderr-pre">{job.stderrTail}</pre>
                          )}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            )
          ) : settings.history.length === 0 ? (
            <div className="empty-state">
              <History size={30} opacity={0.35} />
              <div>暂无压制记录</div>
            </div>
          ) : (
            <div className="job-scroll">
              {settings.history.map((item) => {
                const reduction = formatReduction(
                  item.inputSizeBytes,
                  item.outputSizeBytes
                );
                return (
                  <div key={`${item.id}-${item.finishedAt}`} className="job-card completed">
                    <div className="job-top">
                      <div className="job-title-wrap">
                        <div className="job-name" title={item.outputPath}>
                          {baseName(item.outputPath)}
                        </div>
                        <div className="job-meta">
                          <span>{presetName(item.preset)}</span>
                          <span>{item.encoderUsed}</span>
                          <span>时长 {formatDuration(item.durationSec)}</span>
                          <span>耗时 {formatDuration(item.elapsedSec)}</span>
                        </div>
                      </div>
                      <span className="status-badge completed">已完成</span>
                    </div>
                    <div className="job-bottom">
                      <div className="job-stats">
                        <span>
                          {formatBytes(item.inputSizeBytes)} →{" "}
                          <strong>{formatBytes(item.outputSizeBytes)}</strong>
                          {reduction && (
                            <span className="reduction-good"> ({reduction})</span>
                          )}
                        </span>
                      </div>
                      <div className="job-actions">
                        <button
                          className="btn sm"
                          onClick={() =>
                            void invoke("open_file", { path: item.outputPath }).catch(
                              (e) => setNotice(extractErrorMessage(e))
                            )
                          }
                        >
                          <Play size={11} />
                          播放
                        </button>
                        <button
                          className="btn sm"
                          onClick={() =>
                            void invoke("open_in_folder", {
                              path: item.outputPath,
                            }).catch((e) => setNotice(extractErrorMessage(e)))
                          }
                        >
                          <FolderOpen size={11} />
                          目录
                        </button>
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </main>
      </div>

      {/* Footer */}
      <footer className="footer">
        <div className="footer-summary" title={outputRuleSummary}>
          {outputRuleSummary}
        </div>
        <div className="footer-actions">
          {finishedCount > 0 && (
            <button
              className="btn"
              onClick={() =>
                setJobs((prev) => prev.filter((j) => j.status !== "completed"))
              }
            >
              清空已完成 ({finishedCount})
            </button>
          )}
          {runningCount > 0 && (
            <button
              className="btn danger"
              onClick={() => void invoke("cancel_all_jobs")}
            >
              <Square size={12} />
              全部取消 ({runningCount})
            </button>
          )}
          <button
            className="btn primary"
            disabled={pendingCount === 0 || !env?.ffmpeg}
            onClick={() => void startPendingJobs()}
          >
            <Play size={14} />
            开始压制 ({pendingCount})
          </button>
        </div>
      </footer>

      {/* Phone Transfer Modal */}
      {lanOpen && (
        <div className="modal-backdrop" onClick={() => setLanOpen(false)}>
          <div
            className="modal lan-modal"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="modal-header">
              <div className="lan-modal-title">
                <span
                  className={`lan-modal-icon ${
                    lanInfo?.running ? "running" : ""
                  }`}
                >
                  <Smartphone size={17} />
                </span>
                <div>
                  <h2>手机互传</h2>
                  <span>
                    {lanInfo?.running
                      ? `服务运行中 · 端口 ${lanInfo?.port}`
                      : "服务未启动"}
                  </span>
                </div>
              </div>
              <button
                className="icon-btn"
                title="关闭"
                onClick={() => setLanOpen(false)}
              >
                <X size={15} />
              </button>
            </div>

            {lanError && (
              <div className="lan-error-banner" role="alert">
                <AlertTriangle size={14} />
                <span>{lanError}</span>
                <button
                  className="icon-btn"
                  title="关闭提示"
                  onClick={() => setLanError(null)}
                >
                  <X size={12} />
                </button>
              </div>
            )}

            {!lanInfo?.running ? (
              <>
                <div className="lan-start-panel">
                  <div className="lan-port-field">
                    <label htmlFor="lan-port-input">服务端口</label>
                    <input
                      id="lan-port-input"
                      type="text"
                      inputMode="numeric"
                      value={lanPortDraft}
                      onChange={(e) => {
                        setLanPortDraft(e.target.value);
                        if (lanError) setLanError(null);
                      }}
                      onBlur={() => {
                        const check = validateLanPort(lanPortDraft);
                        if (check.error) {
                          setLanError(check.error);
                        } else if (check.value != null) {
                          setLanPortDraft(String(check.value));
                        }
                      }}
                    />
                  </div>
                  <button
                    className="btn primary lan-start-button"
                    disabled={lanBusy}
                    onClick={() => void handleStartLanServer()}
                  >
                    {lanBusy ? (
                      <Loader2 size={14} className="spin" />
                    ) : (
                      <Wifi size={14} />
                    )}
                    开启服务
                  </button>
                  <button
                    className="btn"
                    disabled={lanBusy}
                    onClick={() => void refreshLanInfo(false)}
                  >
                    <RefreshCw size={14} />
                    刷新网络
                  </button>
                </div>

                <div className="lan-section-block">
                  <div className="lan-section-title">
                    <span>访问网络</span>
                    <span>按网卡类型分组</span>
                  </div>
                  <div className="lan-network-groups">
                    {renderLanAddressGroups()}
                  </div>
                </div>
              </>
            ) : (
              <>
                <div className="lan-running-bar">
                  <div className="lan-running-status">
                    <span className="lan-live-dot" aria-hidden="true" />
                    <strong>手机互传已开启</strong>
                    <span>端口 {lanInfo?.port}</span>
                  </div>
                  <div className="lan-running-actions">
                    <button
                      className="btn sm"
                      disabled={lanBusy}
                      onClick={() => void refreshLanInfo(false)}
                    >
                      <RefreshCw size={13} />
                      刷新网络
                    </button>
                    <button
                      className="btn danger sm"
                      disabled={lanBusy}
                      onClick={() => void handleStopLanServer()}
                    >
                      {lanBusy ? (
                        <Loader2 size={13} className="spin" />
                      ) : (
                        <WifiOff size={13} />
                      )}
                      关闭服务
                    </button>
                  </div>
                </div>

                <div className="lan-running-grid">
                  <div className="lan-control-column">
                    <div className="lan-section-title">
                      <span>手机访问网络</span>
                      <span>{lanAddresses.length} 个可用地址</span>
                    </div>
                    <div className="lan-network-groups">
                      {renderLanAddressGroups()}
                    </div>
                  </div>

                  <div className="lan-qr-column">
                    <div className="lan-section-title">
                      <span>扫码访问</span>
                      <span>{selectedLanAddress?.groupLabel ?? "未选择"}</span>
                    </div>
                    <div className="lan-qr-box">
                      {lanQrSvg ? (
                        <div
                          className="lan-qr-svg"
                          aria-label="手机访问二维码"
                          dangerouslySetInnerHTML={{ __html: lanQrSvg }}
                        />
                      ) : (
                        <Loader2 size={24} className="spin" />
                      )}
                    </div>
                    <div className="lan-url-box">
                      <label htmlFor="lan-access-url">访问链接</label>
                      <div className="lan-url-row">
                        <input
                          id="lan-access-url"
                          type="text"
                          readOnly
                          value={lanAccessUrl}
                          onFocus={(e) => e.currentTarget.select()}
                        />
                        <button
                          className="btn"
                          disabled={!lanAccessUrl}
                          onClick={() => void handleCopyLanUrl(lanAccessUrl)}
                        >
                          {lanCopied ? <Check size={14} /> : <Copy size={14} />}
                          {lanCopied ? "已复制" : "复制"}
                        </button>
                      </div>
                    </div>
                    {selectedLanAddress && (
                      <div className="lan-address-chip">
                        <Link2 size={13} />
                        <span>{selectedLanAddress.interfaceName}</span>
                        <span>{selectedLanAddress.ip}</span>
                      </div>
                    )}
                  </div>
                </div>

                <div className="lan-queue-section">
                  <div className="lan-section-title">
                    <span>同步队列</span>
                    <span>
                      待压制 {lanFiles?.inbox.length ?? 0} · 可下载{" "}
                      {lanFiles?.shared.length ?? 0}
                    </span>
                  </div>
                  <div className="lan-queue-grid">
                    <div className="lan-queue-panel">
                      <div className="lan-queue-head">
                        <span>
                          <RadioTower size={13} />
                          待压制队列
                        </span>
                        <strong>{lanFiles?.inbox.length ?? 0}</strong>
                      </div>
                      <div className="lan-queue-rows">
                        {lanFiles?.inbox.length ? (
                          lanFiles.inbox.map((file) => (
                            <div className="lan-queue-file" key={file.path}>
                              <span title={file.path}>{file.name}</span>
                              <small>{formatBytes(file.size)}</small>
                            </div>
                          ))
                        ) : (
                          <div className="lan-queue-empty">暂无待压制视频</div>
                        )}
                      </div>
                    </div>
                    <div className="lan-queue-panel">
                      <div className="lan-queue-head">
                        <span>
                          <Download size={13} />
                          可下载队列
                        </span>
                        <strong>{lanFiles?.shared.length ?? 0}</strong>
                      </div>
                      <div className="lan-queue-rows">
                        {lanFiles?.shared.length ? (
                          lanFiles.shared.map((file) => (
                            <div className="lan-queue-file" key={file.name}>
                              <span title={file.name}>{file.name}</span>
                              <small>{formatBytes(file.size)}</small>
                            </div>
                          ))
                        ) : (
                          <div className="lan-queue-empty">暂无已发布成片</div>
                        )}
                      </div>
                    </div>
                  </div>
                </div>
              </>
            )}

            <div className="modal-footer lan-modal-footer">
              <span>
                <QrCode size={13} />
                局域网 / Tailscale 地址独立分组
              </span>
              <button className="btn" onClick={() => setLanOpen(false)}>
                关闭
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Settings Modal */}
      {settingsOpen && (
        <div className="modal-backdrop" onClick={() => setSettingsOpen(false)}>
          <div className="modal" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h2>设置</h2>
              <button className="icon-btn" onClick={() => setSettingsOpen(false)}>
                <X size={15} />
              </button>
            </div>

            <div className="field">
              <label>FFmpeg 路径（留空则自动探测）</label>
              <div className="path-inline">
                <input
                  type="text"
                  placeholder="自动探测（Sidecar / AppData / PATH）"
                  value={draftFfmpegPath}
                  onChange={(e) => setDraftFfmpegPath(e.target.value)}
                />
                <button className="btn sm" onClick={() => void handlePickFfmpegExe()}>
                  浏览
                </button>
              </div>
              {env?.ffmpeg && (
                <div style={{ fontSize: 11, color: "var(--muted)" }}>
                  当前使用：{env.ffmpeg.path}
                </div>
              )}
            </div>

            <div className="field">
              <label>默认并发任务数（推荐 1）</label>
              <select
                value={draftConcurrency}
                onChange={(e) => setDraftConcurrency(Number(e.target.value))}
              >
                <option value={1}>1（推荐，避免 CPU/GPU 抢占）</option>
                <option value={2}>2</option>
                <option value={3}>3</option>
              </select>
            </div>

            <div className="field">
              <label>默认自定义输出目录</label>
              <input
                type="text"
                placeholder="可留空"
                value={draftOutputDir}
                onChange={(e) => setDraftOutputDir(e.target.value)}
              />
            </div>

            <div className="modal-footer">
              <button className="btn" onClick={() => setSettingsOpen(false)}>
                取消
              </button>
              <button className="btn primary" onClick={() => void handleSaveSettings()}>
                保存并重新检测
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
