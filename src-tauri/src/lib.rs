pub mod commands;
pub mod error;
pub mod ffmpeg;
pub mod jobs;
pub mod lan;
pub mod store;

use commands::AppState;
use ffmpeg::locator::FfmpegCache;
use jobs::manager::JobManager;
use lan::LanServer;
use std::sync::Arc;
use store::config::ConfigStore;
use tauri::{Manager, RunEvent};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("video-compressor"));
            let app_config_dir = app
                .path()
                .app_config_dir()
                .unwrap_or_else(|_| app_data_dir.clone());

            let store = Arc::new(ConfigStore::new(app_config_dir));
            let ffmpeg_cache = Arc::new(FfmpegCache::new());
            let initial_settings = tauri::async_runtime::block_on(store.load());
            let jobs = Arc::new(JobManager::new(
                app_data_dir.clone(),
                Arc::clone(&store),
                Arc::clone(&ffmpeg_cache),
                initial_settings.max_concurrency,
            ));
            let lan = Arc::new(LanServer::new(app.handle().clone(), &app_data_dir));

            app.manage(AppState {
                app_data_dir,
                store,
                ffmpeg_cache,
                jobs,
                lan,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::detect_environment,
            commands::download_ffmpeg,
            commands::probe_paths,
            commands::enqueue_jobs,
            commands::cancel_job,
            commands::cancel_all_jobs,
            commands::get_settings,
            commands::save_settings,
            commands::clear_history,
            commands::open_in_folder,
            commands::open_file,
            lan::lan_server_info,
            lan::start_lan_server,
            lan::stop_lan_server,
            lan::list_lan_files,
            lan::publish_lan_output,
            lan::lan_qr_svg,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            if let Some(state) = handle.try_state::<AppState>() {
                tauri::async_runtime::block_on(async {
                    state.jobs.cancel_all().await;
                    state.lan.stop().await;
                });
            }
        }
    });
}
