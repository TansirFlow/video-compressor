# 视频压制工具（Rust + Tauri v2）

基于 **Rust + Tauri v2 + React 18 + TypeScript + Vite** 的轻量视频压制桌面客户端（M1–M2 可运行 MVP）。

## 已实现功能

- **零配置 FFmpeg 探测**：按 `手动指定 → 应用同级 Sidecar → AppData/bin → %LOCALAPPDATA%/Programs/ffmpeg → 系统 PATH` 自动查找，并逐个做 1 帧空编码探针验证真正可用的 GPU 硬件编码器（NVENC / QSV / AMF）。
- **多镜像一键下载**：无可用 FFmpeg 时支持从 `npmmirror` 或 GitHub 官方源一键下载静态构建，并做 SHA256 完整性校验。
- **媒体元数据解析**：优先调用 `ffprobe` JSON，缺失时自动降级解析 `ffmpeg -i` 输出。
- **5 个场景预设**：
  - 小体积传输（720p · H.264 CRF 22 · `maxrate 2200k` · `faststart`）
  - 均衡画质（原分辨率 · H.265 CRF 23 · `hvc1`）
  - 强兼容 1080p（H.264 CRF 23）
  - 极速硬件压制（自动优选 NVENC / QSV / AMF，无则回退 `libx264`）
  - 指定体积上限（按目标 MB 自动推导视频码率与 `maxrate`）
- **批量队列与实时进度**：拖拽文件/文件夹导入、`-progress pipe:1` 精确进度/FPS/速度/ETA/预计成片体积、并发控制（1–3）。
- **手机互传与局域网队列**：应用内置 Rust/Axum Web 服务，桌面弹窗按局域网、Tailscale、其他网络分组选择地址并生成访问链接与二维码；手机页面支持流式上传、待压制队列、可下载队列与 Range 下载。手机上传会实时加入桌面压制队列，压制完成后自动发布到下载区，已处理项通过持久化清单从待压制队列隐藏。
- **音频与界面细节**：支持保留/拷贝/转码音轨，或一键静音移除音频（`-an`）；侧栏、任务列表与错误日志使用统一的细窄自定义滚动条。
- **安全落盘与取消清理**：永不覆盖原片（重名自动递增序号）；先写 `.part` 文件完成后原子重命名；取消任务时先向 FFmpeg 发送 `q`，超时 `kill` 并清理临时文件；Windows 下使用 `CREATE_NO_WINDOW` 避免黑框闪烁。
- **设置与历史记录**：持久化 FFmpeg 路径、默认输出规则、并发数及最近 100 条压制记录；支持一键打开目录或系统播放器播放成片。

## 目录结构

```text
video-compressor/
├── src/                        # React + TS 前端
│   ├── App.tsx                 # 主界面、拖拽导入、队列/历史、设置弹窗
│   ├── presets.ts              # 预设元数据与格式化工具
│   ├── styles.css              # 深色桌面端样式
│   └── types/ipc.ts            # 与 Rust serde 对齐的类型定义
└── src-tauri/
    ├── .cargo/config.toml      # rsproxy-sparse 镜像源
    ├── capabilities/default.json
    ├── tauri.conf.json
    └── src/
        ├── error.rs            # 结构化 AppError
        ├── commands.rs         # Tauri IPC commands
        ├── ffmpeg/
        │   ├── locator.rs      # FFmpeg 查找与硬件编码器探针
        │   ├── downloader.rs   # 多镜像下载 + SHA256 校验
        │   ├── probe.rs        # ffprobe / ffmpeg -i 元数据解析
        │   ├── args.rs         # 纯函数参数构建（含单元测试）
        │   └── runner.rs       # 子进程执行、进度解析、取消与原子重命名
        ├── jobs/
        │   ├── model.rs        # 领域模型与 IPC 事件
        │   └── manager.rs      # 并发队列调度与取消管理
        ├── lan/
        │   ├── mod.rs          # 内置 Web 服务、网络分组、上传/下载与发布
        │   └── web/            # 手机端上传/队列页面（编译时嵌入）
        └── store/
            └── config.rs       # settings.json 原子持久化
```

## 开发与构建

### 本机环境（Windows）

若终端默认未把 Rust / MSVC 加入 `PATH`，在 `cmd` 中先初始化工具链环境：

```bat
call "D:\claude_workspace\20261215-2133-rustdesk-custom\tools\vsbuildtools\VC\Auxiliary\Build\vcvars64.bat"
set RUSTUP_HOME=D:\rd\rustup
set CARGO_HOME=D:\rd\cargo
set PATH=D:\rd\cargo\bin;%PATH%
```

### 常用命令

```bat
pnpm install
pnpm build

cd src-tauri && cargo test

:: 开发模式
pnpm tauri dev

:: 仅编译 Release 可执行文件
pnpm tauri build --no-bundle

:: 生成 Windows 安装包（NSIS / MSI）
pnpm tauri build
```

## 后续路线（M3–M4）

- 2-Pass 目标体积精确控制
- 压制后一键解码校验与 SSIM / PSNR 评分卡片
- 窗口关闭时等待子进程彻底退出并清理 `.part`
- NSIS 安装包与完成系统通知
