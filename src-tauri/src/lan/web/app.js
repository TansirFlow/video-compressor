const MAX_LOCAL_FILES = 20;
const VIDEO_PATTERN =
  /\.(mp4|mov|m4v|mkv|avi|webm|flv|wmv|mts|m2ts|ts|mpg|mpeg|3gp|hevc)$/i;

const elements = {
  connection: document.getElementById("connection"),
  dropZone: document.getElementById("drop-zone"),
  fileInput: document.getElementById("file-input"),
  pickButton: document.getElementById("pick-button"),
  uploadButton: document.getElementById("upload-button"),
  selectedSummary: document.getElementById("selected-summary"),
  pageMessage: document.getElementById("page-message"),
  uploadQueue: document.getElementById("upload-queue"),
  sharedList: document.getElementById("shared-list"),
  sharedCount: document.getElementById("shared-count"),
  inboxList: document.getElementById("inbox-list"),
  inboxCount: document.getElementById("inbox-count"),
  refreshButton: document.getElementById("refresh-button"),
};

const accessKey = new URLSearchParams(window.location.search).get("key");
const selectedFiles = [];
let uploading = false;
let refreshTimer = null;

function makeId() {
  return `${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

function buildUrl(pathname, params = {}) {
  const url = new URL(pathname, window.location.origin);
  if (accessKey) url.searchParams.set("key", accessKey);
  for (const [name, value] of Object.entries(params)) {
    url.searchParams.set(name, value);
  }
  return `${url.pathname}${url.search}`;
}

function formatBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes < 0) return "-";
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index += 1;
  }
  const digits = value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return `${value.toFixed(digits)} ${units[index]}`;
}

function formatTime(timestamp) {
  if (!Number.isFinite(timestamp)) return "";
  const date = new Date(timestamp);
  const now = new Date();
  const sameDay =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate();
  const time = date.toLocaleTimeString("zh-CN", {
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });
  if (sameDay) return `今天 ${time}`;
  return `${date.getMonth() + 1}月${date.getDate()}日 ${time}`;
}

function setConnection(mode, label) {
  elements.connection.className = `status-pill ${mode}`;
  elements.connection.textContent = label;
}

function showMessage(text, type = "info") {
  elements.pageMessage.hidden = !text;
  elements.pageMessage.className = `message ${type}`;
  elements.pageMessage.textContent = text || "";
}

function isVideoFile(file) {
  return file.type.startsWith("video/") || VIDEO_PATTERN.test(file.name);
}

function addSelectedFiles(files) {
  if (uploading) return;
  const incoming = Array.from(files);
  const rejected = incoming.filter((file) => !isVideoFile(file));
  const accepted = incoming.filter(isVideoFile);

  for (const file of accepted) {
    if (selectedFiles.length >= MAX_LOCAL_FILES) break;
    const duplicate = selectedFiles.some(
      (entry) =>
        entry.file.name === file.name &&
        entry.file.size === file.size &&
        entry.file.lastModified === file.lastModified
    );
    if (duplicate) continue;
    selectedFiles.push({
      id: makeId(),
      file,
      state: "ready",
      progress: 0,
      detail: formatBytes(file.size),
    });
  }

  if (rejected.length > 0) {
    showMessage(`已忽略 ${rejected.length} 个非视频文件。`, "error");
  } else if (accepted.length > 0) {
    showMessage("");
  }
  renderSelection();
}

function renderSelection() {
  const pendingCount = selectedFiles.filter(
    (entry) => entry.state === "ready" || entry.state === "error"
  ).length;
  elements.uploadButton.disabled = uploading || pendingCount === 0;
  elements.pickButton.disabled = uploading;
  elements.uploadButton.textContent = uploading ? "正在上传" : "开始上传";

  const totalBytes = selectedFiles
    .filter((entry) => entry.state !== "error")
    .reduce((sum, entry) => sum + entry.file.size, 0);
  elements.selectedSummary.textContent =
    selectedFiles.length === 0
      ? "未选择文件"
      : `${selectedFiles.length} 个 · ${formatBytes(totalBytes)}`;

  elements.uploadQueue.replaceChildren();
  for (const entry of selectedFiles) {
    const item = document.createElement("article");
    item.className = `file-row upload-item ${entry.state}`;

    const info = document.createElement("div");
    info.className = "file-info";
    const name = document.createElement("div");
    name.className = "file-name";
    name.textContent = entry.file.name;
    name.title = entry.file.name;
    const meta = document.createElement("div");
    meta.className = "file-meta";
    meta.textContent = entry.detail;
    info.append(name, meta);

    const state = document.createElement("span");
    state.className = "file-state";
    const labels = {
      ready: "待上传",
      uploading: `${Math.round(entry.progress)}%`,
      done: "已上传",
      error: "失败",
    };
    state.textContent = labels[entry.state] || entry.state;
    item.append(info, state);

    if (entry.state === "uploading") {
      const track = document.createElement("div");
      track.className = "progress-track";
      const fill = document.createElement("div");
      fill.className = "progress-fill";
      fill.style.width = `${entry.progress}%`;
      track.append(fill);
      item.append(track);
    }

    elements.uploadQueue.append(item);
  }
}

function updateUploadItem(entry) {
  const items = elements.uploadQueue.querySelectorAll(".upload-item");
  const index = selectedFiles.indexOf(entry);
  const item = items[index];
  if (!item) return;

  item.className = `file-row upload-item ${entry.state}`;
  const state = item.querySelector(".file-state");
  if (state) {
    if (entry.state === "uploading") {
      state.textContent = `${Math.round(entry.progress)}%`;
    } else {
      state.textContent =
        entry.state === "done"
          ? "已上传"
          : entry.state === "error"
            ? "失败"
            : "待上传";
    }
  }

  let track = item.querySelector(".progress-track");
  if (entry.state === "uploading") {
    if (!track) {
      track = document.createElement("div");
      track.className = "progress-track";
      const fill = document.createElement("div");
      fill.className = "progress-fill";
      track.append(fill);
      item.append(track);
    }
    const fill = track.querySelector(".progress-fill");
    if (fill) fill.style.width = `${entry.progress}%`;
  } else if (track) {
    track.remove();
  }
}

function uploadOne(entry) {
  return new Promise((resolve, reject) => {
    const request = new XMLHttpRequest();
    request.open(
      "POST",
      buildUrl("/api/upload", { name: entry.file.name })
    );
    request.setRequestHeader(
      "Content-Type",
      entry.file.type || "application/octet-stream"
    );

    request.upload.addEventListener("progress", (event) => {
      if (!event.lengthComputable) return;
      entry.progress = Math.min(99, (event.loaded / event.total) * 100);
      updateUploadItem(entry);
    });

    request.addEventListener("load", () => {
      let payload = null;
      try {
        payload = JSON.parse(request.responseText);
      } catch {
        // Keep the generic status error below.
      }
      if (request.status >= 200 && request.status < 300) {
        entry.progress = 100;
        entry.state = "done";
        entry.detail = `${formatBytes(entry.file.size)} · 已保存`;
        resolve(payload);
      } else {
        entry.state = "error";
        reject(new Error(payload?.error || `上传失败 (${request.status})`));
      }
    });

    request.addEventListener("error", () => {
      entry.state = "error";
      reject(new Error("网络连接中断，上传失败。"));
    });

    request.addEventListener("abort", () => {
      entry.state = "error";
      reject(new Error("上传已取消。"));
    });

    entry.state = "uploading";
    entry.progress = 0;
    updateUploadItem(entry);
    request.send(entry.file);
  });
}

async function startUpload() {
  if (uploading) return;
  const pending = selectedFiles.filter(
    (entry) => entry.state === "ready" || entry.state === "error"
  );
  if (pending.length === 0) return;

  uploading = true;
  showMessage("");
  renderSelection();

  let completed = 0;
  for (const entry of pending) {
    entry.state = "uploading";
    entry.progress = 0;
    updateUploadItem(entry);
    try {
      await uploadOne(entry);
      completed += 1;
    } catch (error) {
      showMessage(`${entry.file.name}：${error.message}`, "error");
    }
    updateUploadItem(entry);
  }

  uploading = false;
  renderSelection();
  if (completed > 0) {
    showMessage(
      `已上传 ${completed} 个视频，电脑端压制完成后会出现在「可下载队列」。`,
      "success"
    );
    await refreshFiles();
  }
}

function createFileRow(file, kind) {
  const row = document.createElement("article");
  row.className = "file-row";

  const info = document.createElement("div");
  info.className = "file-info";
  const name = document.createElement("div");
  name.className = "file-name";
  name.textContent = file.name;
  name.title = file.name;
  const meta = document.createElement("div");
  meta.className = "file-meta";
  meta.textContent = `${formatBytes(file.size)} · ${formatTime(file.mtimeMs)}`;
  info.append(name, meta);

  if (kind === "shared") {
    const link = document.createElement("a");
    link.className = "button primary download-button";
    link.href = buildUrl(`/download/${encodeURIComponent(file.name)}`);
    link.download = file.name;
    link.textContent = "下载";
    row.append(info, link);
  } else {
    const badge = document.createElement("span");
    badge.className = "file-state pending";
    badge.textContent = "等待压制";
    row.append(info, badge);
  }

  return row;
}

function renderFileList(container, files, kind) {
  container.replaceChildren();
  if (files.length === 0) {
    const empty = document.createElement("div");
    empty.className = "empty-state";
    empty.textContent =
      kind === "shared" ? "还没有可下载的成片" : "暂无待压制视频";
    container.append(empty);
    return;
  }
  for (const file of files) {
    container.append(createFileRow(file, kind));
  }
}

async function refreshFiles() {
  elements.refreshButton.disabled = true;
  try {
    const response = await fetch(buildUrl("/api/files"), {
      cache: "no-store",
    });
    const payload = await response.json().catch(() => null);
    if (!response.ok || !payload?.ok) {
      throw new Error(payload?.error || `读取失败 (${response.status})`);
    }

    setConnection("online", "已连接");
    elements.sharedCount.textContent = `${payload.shared.length} 个文件`;
    elements.inboxCount.textContent = `${payload.inbox.length} 个文件`;
    renderFileList(elements.sharedList, payload.shared, "shared");
    renderFileList(elements.inboxList, payload.inbox, "inbox");
  } catch (error) {
    setConnection("offline", "连接异常");
    if (elements.sharedList.querySelector(".empty-state")) {
      elements.sharedList.replaceChildren();
      const empty = document.createElement("div");
      empty.className = "empty-state error-state";
      empty.textContent = error.message;
      elements.sharedList.append(empty);
    }
  } finally {
    elements.refreshButton.disabled = false;
  }
}

elements.pickButton.addEventListener("click", () => elements.fileInput.click());
elements.fileInput.addEventListener("change", () => {
  addSelectedFiles(elements.fileInput.files);
  elements.fileInput.value = "";
});
elements.uploadButton.addEventListener("click", () => void startUpload());
elements.refreshButton.addEventListener("click", () => void refreshFiles());

for (const eventName of ["dragenter", "dragover"]) {
  elements.dropZone.addEventListener(eventName, (event) => {
    event.preventDefault();
    if (!uploading) elements.dropZone.classList.add("dragging");
  });
}
for (const eventName of ["dragleave", "drop"]) {
  elements.dropZone.addEventListener(eventName, (event) => {
    event.preventDefault();
    elements.dropZone.classList.remove("dragging");
  });
}
elements.dropZone.addEventListener("drop", (event) => {
  if (uploading) return;
  addSelectedFiles(event.dataTransfer?.files || []);
});

document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible") void refreshFiles();
});

window.addEventListener("offline", () => setConnection("offline", "已离线"));
window.addEventListener("online", () => void refreshFiles());

renderSelection();
void refreshFiles();
refreshTimer = window.setInterval(() => {
  if (document.visibilityState === "visible" && !uploading) {
    void refreshFiles();
  }
}, 3500);
window.addEventListener("pagehide", () => {
  if (refreshTimer) window.clearInterval(refreshTimer);
});
