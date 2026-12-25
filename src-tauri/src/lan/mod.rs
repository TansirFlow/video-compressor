use crate::commands::AppState;
use crate::error::AppError;
use axum::{
    body::Body,
    extract::{Path as AxumPath, Query, Request, State},
    http::{
        header::{self, HeaderValue},
        HeaderMap, Method, StatusCode,
    },
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use futures_util::StreamExt;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use qrcode::{render::svg, QrCode};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    io::SeekFrom,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::UNIX_EPOCH,
};
use tauri::{AppHandle, Emitter, State as TauriState};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    net::TcpListener,
    sync::{oneshot, Mutex},
    task::JoinHandle,
};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

const DEFAULT_PORT: u16 = 8765;
const MAX_UPLOAD_BYTES: u64 = 50 * 1024 * 1024 * 1024;
const INDEX_HTML: &str = include_str!("web/index.html");
const STYLES_CSS: &str = include_str!("web/styles.css");
const APP_JS: &str = include_str!("web/app.js");

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanAddress {
    pub id: String,
    pub kind: String,
    pub group_label: String,
    pub interface_name: String,
    pub ip: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanServerInfo {
    pub running: bool,
    pub port: u16,
    pub access_key: Option<String>,
    pub addresses: Vec<LanAddress>,
    pub inbox_dir: String,
    pub shared_dir: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanInboxFile {
    pub name: String,
    pub size: u64,
    pub mtime_ms: u64,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanSharedFile {
    pub name: String,
    pub size: u64,
    pub mtime_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanFilesInfo {
    pub inbox: Vec<LanInboxFile>,
    pub shared: Vec<LanSharedFile>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanUploadEvent {
    pub path: String,
    pub name: String,
    pub size: u64,
}

struct RunningServer {
    port: u16,
    access_key: String,
    shutdown: Option<oneshot::Sender<()>>,
    join: JoinHandle<()>,
}

pub struct LanServer {
    app_handle: AppHandle,
    inbox_dir: PathBuf,
    shared_dir: PathBuf,
    processed_path: PathBuf,
    processed: Arc<Mutex<HashSet<String>>>,
    inner: Mutex<Option<RunningServer>>,
}

struct ServerContext {
    app_handle: AppHandle,
    inbox_dir: PathBuf,
    shared_dir: PathBuf,
    processed_path: PathBuf,
    processed: Arc<Mutex<HashSet<String>>>,
    access_key: String,
}

impl LanServer {
    pub fn new(app_handle: AppHandle, app_data_dir: &Path) -> Self {
        let root = app_data_dir.join("lan-transfer");
        let inbox_dir = root.join("inbox");
        let shared_dir = root.join("shared");
        let processed_path = root.join(".processed.json");
        let _ = std::fs::create_dir_all(&inbox_dir);
        let _ = std::fs::create_dir_all(&shared_dir);
        let processed = load_processed_names(&processed_path);

        Self {
            app_handle,
            inbox_dir,
            shared_dir,
            processed_path,
            processed: Arc::new(Mutex::new(processed)),
            inner: Mutex::new(None),
        }
    }

    pub async fn info(&self) -> LanServerInfo {
        let guard = self.inner.lock().await;
        self.build_info(guard.as_ref())
    }

    pub async fn start(&self, port: u16) -> Result<LanServerInfo, AppError> {
        if !(1024..=65535).contains(&port) {
            return Err(AppError::InvalidInput(
                "端口需要在 1024–65535 之间。".into(),
            ));
        }

        let mut guard = self.inner.lock().await;
        if guard.is_some() {
            return Ok(self.build_info(guard.as_ref()));
        }

        let bind_addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
        let listener = TcpListener::bind(bind_addr).await.map_err(|err| {
            AppError::Io(format!("无法在端口 {port} 启动手机互传服务：{err}"))
        })?;

        let access_key = Uuid::new_v4().simple().to_string()[..12].to_string();
        let context = Arc::new(ServerContext {
            app_handle: self.app_handle.clone(),
            inbox_dir: self.inbox_dir.clone(),
            shared_dir: self.shared_dir.clone(),
            processed_path: self.processed_path.clone(),
            processed: Arc::clone(&self.processed),
            access_key: access_key.clone(),
        });
        let app = Router::new()
            .route("/", get(serve_index))
            .route("/styles.css", get(serve_css))
            .route("/app.js", get(serve_js))
            .route("/favicon.ico", get(serve_favicon))
            .route("/api/files", get(api_files))
            .route("/api/upload", axum::routing::post(api_upload))
            .route("/download/{*name}", get(api_download).head(api_download))
            .with_state(context);

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let join = tokio::spawn(async move {
            let result = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
            if let Err(err) = result {
                eprintln!("[lan-server] {err}");
            }
        });

        *guard = Some(RunningServer {
            port,
            access_key,
            shutdown: Some(shutdown_tx),
            join,
        });
        Ok(self.build_info(guard.as_ref()))
    }

    pub async fn stop(&self) {
        let running = self.inner.lock().await.take();
        if let Some(mut running) = running {
            if let Some(shutdown) = running.shutdown.take() {
                let _ = shutdown.send(());
            }
            let _ = running.join.await;
        }
    }

    pub async fn list_files(&self) -> LanFilesInfo {
        let processed = self.processed.lock().await.clone();
        let inbox_files = list_directory(&self.inbox_dir, Some(&processed)).await;
        let inbox = inbox_files
            .into_iter()
            .map(|file| LanInboxFile {
                name: file.name.clone(),
                size: file.size,
                mtime_ms: file.mtime_ms,
                path: self
                    .inbox_dir
                    .join(&file.name)
                    .to_string_lossy()
                    .to_string(),
            })
            .collect();
        let shared = list_directory(&self.shared_dir, None)
            .await
            .into_iter()
            .map(|file| LanSharedFile {
                name: file.name,
                size: file.size,
                mtime_ms: file.mtime_ms,
            })
            .collect();

        LanFilesInfo { inbox, shared }
    }

    pub async fn publish_output(
        &self,
        input_path: Option<&Path>,
        output_path: &Path,
    ) -> Result<Option<LanSharedFile>, AppError> {
        let running = self.inner.lock().await.as_ref().map(|server| {
            (server.port, server.access_key.clone())
        });
        if running.is_none() {
            return Ok(None);
        }

        let metadata = fs::metadata(output_path).await.map_err(|_| {
            AppError::SourceNotFound(output_path.to_string_lossy().to_string())
        })?;
        if !metadata.is_file() {
            return Err(AppError::InvalidInput("输出路径不是文件。".into()));
        }

        let filename = sanitize_filename(
            output_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("output.mp4"),
        );
        if filename.is_empty() {
            return Err(AppError::InvalidInput("输出文件名无效。".into()));
        }

        let source_parent = match output_path.parent() {
            Some(parent) => fs::canonicalize(parent).await.ok(),
            None => None,
        };
        let shared_canonical = fs::canonicalize(&self.shared_dir).await.ok();
        if let (Some(source_parent), Some(shared_canonical)) =
            (source_parent, shared_canonical)
        {
            if source_parent == shared_canonical
                && output_path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| name == filename)
                    .unwrap_or(false)
            {
                let file = shared_file_info(&self.shared_dir, &filename).await?;
                self.mark_inbox_processed(input_path, output_path).await?;
                return Ok(Some(file));
            }
        }

        let existing_path = self.shared_dir.join(&filename);
        if let Ok(existing) = fs::metadata(&existing_path).await {
            if existing.is_file() && existing.len() == metadata.len() {
                let file = shared_file_info(&self.shared_dir, &filename).await?;
                self.mark_inbox_processed(input_path, output_path).await?;
                let _ = self.app_handle.emit("lan-download-published", &file);
                return Ok(Some(file));
            }
        }

        let temp_name = format!(".publish-{}.part", Uuid::new_v4().simple());
        let temp_path = self.shared_dir.join(temp_name);
        if let Err(err) = fs::copy(output_path, &temp_path).await {
            let _ = fs::remove_file(&temp_path).await;
            return Err(AppError::Io(format!("发布成片到下载区失败：{err}")));
        }

        let (published_name, published_path) =
            match move_to_unique_name(&temp_path, &self.shared_dir, &filename).await {
                Ok(result) => result,
                Err(err) => {
                    let _ = fs::remove_file(&temp_path).await;
                    return Err(err);
                }
            };
        let published = fs::metadata(&published_path).await?;
        let file = LanSharedFile {
            name: published_name.clone(),
            size: published.len(),
            mtime_ms: modified_ms(&published),
        };
        self.mark_inbox_processed(input_path, output_path).await?;
        let _ = self.app_handle.emit("lan-download-published", &file);
        Ok(Some(file))
    }

    async fn mark_inbox_processed(
        &self,
        input_path: Option<&Path>,
        output_path: &Path,
    ) -> Result<(), AppError> {
        let mut inbox_names = Vec::new();
        if is_direct_child_of(output_path, &self.inbox_dir).await {
            if let Some(name) = output_path.file_name().and_then(|name| name.to_str()) {
                inbox_names.push(name.to_string());
            }
        }
        if let Some(input_path) = input_path {
            if is_direct_child_of(input_path, &self.inbox_dir).await {
                if let Some(name) = input_path.file_name().and_then(|name| name.to_str()) {
                    inbox_names.push(name.to_string());
                }
            }
        }
        if !inbox_names.is_empty() {
            let mut processed = self.processed.lock().await;
            let mut changed = false;
            for name in inbox_names {
                changed = processed.insert(name) || changed;
            }
            if changed {
                persist_processed_names(&self.processed_path, &processed).await?;
            }
        }
        Ok(())
    }

    fn build_info(&self, running: Option<&RunningServer>) -> LanServerInfo {
        let (running_flag, port, access_key) = match running {
            Some(server) => (true, server.port, Some(server.access_key.clone())),
            None => (false, DEFAULT_PORT, None),
        };
        LanServerInfo {
            running: running_flag,
            port,
            access_key,
            addresses: discover_lan_addresses(),
            inbox_dir: self.inbox_dir.to_string_lossy().to_string(),
            shared_dir: self.shared_dir.to_string_lossy().to_string(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteFileInfo {
    name: String,
    size: u64,
    mtime_ms: u64,
}

fn load_processed_names(path: &Path) -> HashSet<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|content| serde_json::from_str::<Vec<String>>(&content).ok())
        .unwrap_or_default()
        .into_iter()
        .collect()
}

async fn persist_processed_names(
    path: &Path,
    names: &HashSet<String>,
) -> Result<(), AppError> {
    let mut values = names.iter().cloned().collect::<Vec<_>>();
    values.sort();
    let data = serde_json::to_vec_pretty(&values)
        .map_err(|err| AppError::Io(format!("保存已处理清单失败：{err}")))?;
    fs::write(path, data).await?;
    Ok(())
}

async fn is_direct_child_of(path: &Path, directory: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let Ok(parent) = fs::canonicalize(parent).await else {
        return false;
    };
    let Ok(directory) = fs::canonicalize(directory).await else {
        return false;
    };
    parent == directory
}

async fn list_directory(
    directory: &Path,
    excluded_names: Option<&HashSet<String>>,
) -> Vec<RemoteFileInfo> {
    let mut files = Vec::new();
    let Ok(mut entries) = fs::read_dir(directory).await else {
        return files;
    };

    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(".upload-")
            || name.starts_with(".publish-")
            || name.ends_with(".part")
            || excluded_names.is_some_and(|excluded| excluded.contains(&name))
        {
            continue;
        }
        let Ok(file_type) = entry.file_type().await else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let Ok(metadata) = entry.metadata().await else {
            continue;
        };
        files.push(RemoteFileInfo {
            name,
            size: metadata.len(),
            mtime_ms: modified_ms(&metadata),
        });
    }

    files.sort_by(|left, right| right.mtime_ms.cmp(&left.mtime_ms));
    files
}

fn modified_ms(metadata: &std::fs::Metadata) -> u64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

async fn shared_file_info(
    shared_dir: &Path,
    filename: &str,
) -> Result<LanSharedFile, AppError> {
    let metadata = fs::metadata(shared_dir.join(filename)).await?;
    Ok(LanSharedFile {
        name: filename.to_string(),
        size: metadata.len(),
        mtime_ms: modified_ms(&metadata),
    })
}

fn sanitize_filename(raw_name: &str) -> String {
    let mut cleaned = raw_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .filter_map(|character| {
            if character.is_control() || matches!(character, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                Some('_')
            } else {
                Some(character)
            }
        })
        .collect::<String>();

    while cleaned.ends_with('.') || cleaned.ends_with(' ') {
        cleaned.pop();
    }
    cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return String::new();
    }

    let stem = cleaned.split('.').next().unwrap_or("").to_ascii_lowercase();
    let reserved = matches!(
        stem.as_str(),
        "con" | "prn" | "aux" | "nul"
    ) || (stem.len() == 4
        && (stem.starts_with("com") || stem.starts_with("lpt"))
        && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        cleaned.insert(0, '_');
    }

    if cleaned.len() > 180 {
        let extension = Path::new(&cleaned)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| format!(".{ext}"))
            .unwrap_or_default();
        let extension = extension.chars().take(20).collect::<String>();
        let max_stem_bytes = 180usize.saturating_sub(extension.len());
        let mut stem = String::new();
        for character in cleaned.chars() {
            if stem.len() + character.len_utf8() > max_stem_bytes {
                break;
            }
            stem.push(character);
        }
        cleaned = format!("{stem}{extension}");
    }

    cleaned
}

fn is_video_upload(filename: &str, content_type: &str) -> bool {
    let content_type = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if content_type.starts_with("video/") {
        return true;
    }

    let extension = Path::new(filename)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "mp4"
            | "mov"
            | "m4v"
            | "mkv"
            | "avi"
            | "webm"
            | "flv"
            | "wmv"
            | "mts"
            | "m2ts"
            | "ts"
            | "mpg"
            | "mpeg"
            | "3gp"
            | "hevc"
    )
}

async fn move_to_unique_name(
    source: &Path,
    directory: &Path,
    filename: &str,
) -> Result<(String, PathBuf), AppError> {
    let extension = Path::new(filename)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| format!(".{ext}"))
        .unwrap_or_default();
    let stem = filename
        .strip_suffix(&extension)
        .unwrap_or(filename)
        .to_string();

    for index in 0..10_000u32 {
        let candidate = if index == 0 {
            filename.to_string()
        } else {
            format!("{stem} ({index}){extension}")
        };
        let target = directory.join(&candidate);
        if fs::try_exists(&target).await.unwrap_or(false) {
            continue;
        }
        match fs::rename(source, &target).await {
            Ok(()) => return Ok((candidate, target)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(AppError::Io(err.to_string())),
        }
    }

    Err(AppError::InvalidInput(
        "同名文件过多，请修改文件名后重试。".into(),
    ))
}

fn discover_lan_addresses() -> Vec<LanAddress> {
    let mut seen = HashSet::new();
    let mut addresses = Vec::new();
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return addresses;
    };

    for interface in interfaces {
        let IpAddr::V4(ip) = interface.ip() else {
            continue;
        };
        if ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() {
            continue;
        }
        if !seen.insert(ip) {
            continue;
        }

        let (kind, group_label) = classify_interface(&interface.name, ip);
        addresses.push(LanAddress {
            id: format!("{kind}:{ip}"),
            kind: kind.to_string(),
            group_label: group_label.to_string(),
            interface_name: interface.name,
            ip: ip.to_string(),
        });
    }

    addresses.sort_by(|left, right| {
        address_rank(&left.kind)
            .cmp(&address_rank(&right.kind))
            .then_with(|| left.interface_name.cmp(&right.interface_name))
            .then_with(|| left.ip.cmp(&right.ip))
    });
    addresses
}

fn classify_interface(name: &str, ip: Ipv4Addr) -> (&'static str, &'static str) {
    let lower = name.to_ascii_lowercase();
    if lower.contains("tailscale") || is_tailscale_ip(ip) {
        return ("tailscale", "Tailscale");
    }

    let virtual_adapter = [
        "vmware",
        "virtual",
        "vethernet",
        "vbox",
        "hyper-v",
        "docker",
        "wsl",
        "loopback",
        "zerotier",
        "clash",
        "wintun",
    ]
    .iter()
    .any(|keyword| lower.contains(keyword));
    if virtual_adapter {
        return ("other", "其他网络");
    }

    if ip.is_private() {
        return ("lan", "局域网");
    }
    ("other", "其他网络")
}

fn address_rank(kind: &str) -> u8 {
    match kind {
        "lan" => 0,
        "tailscale" => 1,
        _ => 2,
    }
}

fn is_tailscale_ip(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 100 && (64..=127).contains(&octets[1])
}

fn harden(mut response: Response) -> Response {
    let headers = response.headers_mut();
    let _ = headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    let _ = headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    let _ = headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    let _ = headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'",
        ),
    );
    response
}

fn text_response(status: StatusCode, message: &'static str) -> Response {
    harden(
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(message))
            .unwrap(),
    )
}

fn json_error(status: StatusCode, message: impl Into<String>) -> Response {
    harden(
        (
            status,
            Json(serde_json::json!({
                "ok": false,
                "error": message.into(),
            })),
        )
            .into_response(),
    )
}

fn asset_response(content_type: &'static str, body: &'static str) -> Response {
    harden(
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(body))
            .unwrap(),
    )
}

fn cookie_value(headers: &HeaderMap) -> Option<&str> {
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in cookie.split(';') {
        let (name, value) = part.trim().split_once('=')?;
        if name == "lan_key" {
            return Some(value);
        }
    }
    None
}

fn authorized(
    headers: &HeaderMap,
    params: &HashMap<String, String>,
    access_key: &str,
) -> bool {
    cookie_value(headers).is_some_and(|value| value == access_key)
        || params
            .get("key")
            .is_some_and(|value| value == access_key)
}

async fn serve_index(
    State(context): State<Arc<ServerContext>>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers, &params, &context.access_key) {
        return text_response(StatusCode::FORBIDDEN, "访问口令无效或已过期。");
    }

    let mut response = asset_response("text/html; charset=utf-8", INDEX_HTML);
    if params
        .get("key")
        .is_some_and(|key| key == &context.access_key)
    {
        if let Ok(cookie) = HeaderValue::from_str(&format!(
            "lan_key={}; Path=/; Max-Age=604800; HttpOnly; SameSite=Strict",
            context.access_key
        )) {
            response.headers_mut().insert(header::SET_COOKIE, cookie);
        }
    }
    response
}

async fn serve_css() -> Response {
    asset_response("text/css; charset=utf-8", STYLES_CSS)
}

async fn serve_js() -> Response {
    asset_response("text/javascript; charset=utf-8", APP_JS)
}

async fn serve_favicon() -> Response {
    harden(
        Response::builder()
            .status(StatusCode::NO_CONTENT)
            .header(header::CACHE_CONTROL, "public, max-age=86400")
            .body(Body::empty())
            .unwrap(),
    )
}

async fn api_files(
    State(context): State<Arc<ServerContext>>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers, &params, &context.access_key) {
        return json_error(StatusCode::UNAUTHORIZED, "访问口令无效或已过期。");
    }

    let processed = context.processed.lock().await.clone();
    let inbox = list_directory(&context.inbox_dir, Some(&processed)).await;
    let shared = list_directory(&context.shared_dir, None).await;
    let server_time_ms = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);

    harden(
        Json(serde_json::json!({
            "ok": true,
            "inbox": inbox,
            "shared": shared,
            "serverTimeMs": server_time_ms,
        }))
        .into_response(),
    )
}

async fn api_upload(
    State(context): State<Arc<ServerContext>>,
    Query(params): Query<HashMap<String, String>>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    if !authorized(&parts.headers, &params, &context.access_key) {
        return json_error(StatusCode::UNAUTHORIZED, "访问口令无效或已过期。");
    }

    let filename = sanitize_filename(
        params.get("name").map(String::as_str).unwrap_or(""),
    );
    if filename.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "文件名无效。");
    }

    let content_type = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if !is_video_upload(&filename, content_type) {
        return json_error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "只允许上传视频文件。");
    }

    let expected_bytes = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    if expected_bytes > MAX_UPLOAD_BYTES {
        return json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "文件超过服务器允许的上传大小上限。",
        );
    }

    let temp_name = format!(".upload-{}.part", Uuid::new_v4().simple());
    let temp_path = context.inbox_dir.join(temp_name);
    let mut output = match fs::File::create(&temp_path).await {
        Ok(file) => file,
        Err(err) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("无法创建上传文件：{err}"),
            );
        }
    };

    let mut stream = body.into_data_stream();
    let mut received_bytes = 0u64;
    while let Some(chunk) = stream.next().await {
        let bytes = match chunk {
            Ok(bytes) => bytes,
            Err(_) => {
                let _ = fs::remove_file(&temp_path).await;
                return json_error(StatusCode::BAD_REQUEST, "上传连接中断。");
            }
        };
        received_bytes = received_bytes.saturating_add(bytes.len() as u64);
        if received_bytes > MAX_UPLOAD_BYTES {
            drop(output);
            let _ = fs::remove_file(&temp_path).await;
            return json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "文件超过服务器允许的上传大小上限。",
            );
        }
        if let Err(err) = output.write_all(&bytes).await {
            drop(output);
            let _ = fs::remove_file(&temp_path).await;
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("写入上传文件失败：{err}"),
            );
        }
    }
    if let Err(err) = output.flush().await {
        drop(output);
        let _ = fs::remove_file(&temp_path).await;
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写入上传文件失败：{err}"),
        );
    }
    drop(output);

    if received_bytes == 0 {
        let _ = fs::remove_file(&temp_path).await;
        return json_error(StatusCode::BAD_REQUEST, "上传内容为空。");
    }

    let (final_name, final_path) =
        match move_to_unique_name(&temp_path, &context.inbox_dir, &filename).await {
            Ok(result) => result,
            Err(err) => {
                let _ = fs::remove_file(&temp_path).await;
                return json_error(StatusCode::CONFLICT, err.to_string());
            }
        };

    {
        let mut processed = context.processed.lock().await;
        if processed.remove(&final_name) {
            let _ = persist_processed_names(&context.processed_path, &processed).await;
        }
    }

    let event = LanUploadEvent {
        path: final_path.to_string_lossy().to_string(),
        name: final_name.clone(),
        size: received_bytes,
    };
    let _ = context.app_handle.emit("lan-upload-received", event);

    harden(
        (
            StatusCode::CREATED,
            Json(serde_json::json!({
                "ok": true,
                "name": final_name,
                "size": received_bytes,
            })),
        )
            .into_response(),
    )
}

async fn api_download(
    State(context): State<Arc<ServerContext>>,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(encoded_name): AxumPath<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers, &params, &context.access_key) {
        return json_error(StatusCode::UNAUTHORIZED, "访问口令无效或已过期。");
    }

    let filename = encoded_name.trim_start_matches('/');
    if filename.is_empty()
        || filename.starts_with('.')
        || filename.contains('/')
        || filename.contains('\\')
    {
        return json_error(StatusCode::BAD_REQUEST, "文件名无效。");
    }

    let file_path = context.shared_dir.join(filename);
    let metadata = match fs::metadata(&file_path).await {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return json_error(StatusCode::NOT_FOUND, "文件不存在或已被移除。"),
    };
    let total_bytes = metadata.len();
    let content_type = download_content_type(filename);
    let disposition = build_content_disposition(filename);

    let range = parse_range(
        headers
            .get(header::RANGE)
            .and_then(|value| value.to_str().ok()),
        total_bytes,
    );
    if headers.contains_key(header::RANGE) && range.is_none() {
        let response = Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{total_bytes}"))
            .body(Body::empty())
            .unwrap();
        return harden(response);
    }

    let (status, start, end) = match range {
        Some((start, end)) => (StatusCode::PARTIAL_CONTENT, start, end),
        None => (StatusCode::OK, 0, total_bytes.saturating_sub(1)),
    };
    let length = end.saturating_sub(start) + 1;

    let mut file = match fs::File::open(&file_path).await {
        Ok(file) => file,
        Err(_) => return json_error(StatusCode::NOT_FOUND, "文件不存在或已被移除。"),
    };
    if start > 0 && file.seek(SeekFrom::Start(start)).await.is_err() {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "读取下载文件失败。",
        );
    }

    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        let stream = ReaderStream::new(file.take(length));
        Body::from_stream(stream)
    };

    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_LENGTH, length.to_string());
    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total_bytes}"),
        );
    }
    harden(builder.body(body).unwrap())
}

fn download_content_type(filename: &str) -> &'static str {
    let extension = Path::new(filename)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        _ => "application/octet-stream",
    }
}

fn build_content_disposition(filename: &str) -> String {
    let ascii_name = filename
        .chars()
        .map(|character| {
            if character.is_ascii_graphic()
                && !matches!(character, '"' | '\\')
                || character == ' '
            {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    let encoded =
        utf8_percent_encode(filename, NON_ALPHANUMERIC).to_string();
    format!(
        "attachment; filename=\"{ascii_name}\"; filename*=UTF-8''{encoded}"
    )
}

fn parse_range(range: Option<&str>, total_bytes: u64) -> Option<(u64, u64)> {
    if total_bytes == 0 {
        return None;
    }
    let range = range?;
    let value = range.strip_prefix("bytes=")?;
    let (start_raw, end_raw) = value.split_once('-')?;
    if start_raw.is_empty() && end_raw.is_empty() {
        return None;
    }

    if start_raw.is_empty() {
        let suffix_length = end_raw.parse::<u64>().ok()?;
        if suffix_length == 0 {
            return None;
        }
        let start = total_bytes.saturating_sub(suffix_length);
        return Some((start, total_bytes - 1));
    }

    let start = start_raw.parse::<u64>().ok()?;
    let end = if end_raw.is_empty() {
        total_bytes - 1
    } else {
        end_raw.parse::<u64>().ok()?
    };
    if start >= total_bytes || end < start {
        return None;
    }
    Some((start, end.min(total_bytes - 1)))
}

#[tauri::command]
pub async fn lan_server_info(state: TauriState<'_, AppState>) -> Result<LanServerInfo, AppError> {
    Ok(state.lan.info().await)
}

#[tauri::command]
pub async fn start_lan_server(
    state: TauriState<'_, AppState>,
    port: u16,
) -> Result<LanServerInfo, AppError> {
    state.lan.start(port).await
}

#[tauri::command]
pub async fn stop_lan_server(state: TauriState<'_, AppState>) -> Result<(), AppError> {
    state.lan.stop().await;
    Ok(())
}

#[tauri::command]
pub async fn list_lan_files(state: TauriState<'_, AppState>) -> Result<LanFilesInfo, AppError> {
    Ok(state.lan.list_files().await)
}

#[tauri::command]
pub async fn publish_lan_output(
    state: TauriState<'_, AppState>,
    input_path: Option<String>,
    output_path: String,
) -> Result<Option<LanSharedFile>, AppError> {
    state
        .lan
        .publish_output(
            input_path.as_deref().map(Path::new),
            Path::new(&output_path),
        )
        .await
}

#[tauri::command]
pub fn lan_qr_svg(text: String) -> Result<String, AppError> {
    let code = QrCode::new(text.as_bytes())
        .map_err(|err| AppError::InvalidInput(format!("生成二维码失败：{err}")))?;
    Ok(code
        .render::<svg::Color>()
        .min_dimensions(260, 260)
        .quiet_zone(true)
        .dark_color(svg::Color("#10252d"))
        .light_color(svg::Color("#ffffff"))
        .build())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_upload_filenames() {
        assert_eq!(
            sanitize_filename(r"C:\fakepath\旅行:视频?.mov"),
            "旅行_视频_.mov"
        );
        assert_eq!(sanitize_filename("CON.mp4"), "_CON.mp4");
        assert_eq!(sanitize_filename(".."), "");
    }

    #[test]
    fn classifies_tailscale_lan_and_virtual_adapters() {
        assert_eq!(
            classify_interface("Tailscale", Ipv4Addr::new(100, 64, 0, 6)),
            ("tailscale", "Tailscale")
        );
        assert_eq!(
            classify_interface("以太网", Ipv4Addr::new(192, 168, 1, 103)),
            ("lan", "局域网")
        );
        assert_eq!(
            classify_interface("VMware Network Adapter VMnet8", Ipv4Addr::new(192, 168, 92, 1)),
            ("other", "其他网络")
        );
    }

    #[test]
    fn parses_range_requests() {
        assert_eq!(parse_range(Some("bytes=0-15"), 100), Some((0, 15)));
        assert_eq!(parse_range(Some("bytes=90-"), 100), Some((90, 99)));
        assert_eq!(parse_range(Some("bytes=-10"), 100), Some((90, 99)));
        assert_eq!(parse_range(Some("bytes=100-"), 100), None);
    }
}
