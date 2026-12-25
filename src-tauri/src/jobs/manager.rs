use crate::error::AppError;
use crate::ffmpeg::args::{build_encode_args, resolve_output_path};
use crate::ffmpeg::locator::FfmpegCache;
use crate::ffmpeg::probe::probe_media;
use crate::ffmpeg::runner::{available_disk_bytes, run_ffmpeg_encode};
use crate::jobs::model::{EnqueueItem, HistoryItem, JobEvent, JobStatus};
use crate::store::config::ConfigStore;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::ipc::Channel;
use tokio::sync::{watch, Mutex, Semaphore};

pub struct JobManager {
    app_data_dir: PathBuf,
    store: Arc<ConfigStore>,
    ffmpeg_cache: Arc<FfmpegCache>,
    cancels: Mutex<HashMap<String, watch::Sender<bool>>>,
    semaphore: Mutex<Arc<Semaphore>>,
    current_concurrency: Mutex<usize>,
}

impl JobManager {
    pub fn new(
        app_data_dir: PathBuf,
        store: Arc<ConfigStore>,
        ffmpeg_cache: Arc<FfmpegCache>,
        max_concurrency: usize,
    ) -> Self {
        let clamped = max_concurrency.clamp(1, 3);
        Self {
            app_data_dir,
            store,
            ffmpeg_cache,
            cancels: Mutex::new(HashMap::new()),
            semaphore: Mutex::new(Arc::new(Semaphore::new(clamped))),
            current_concurrency: Mutex::new(clamped),
        }
    }

    pub async fn set_concurrency(&self, max_concurrency: usize) {
        let clamped = max_concurrency.clamp(1, 3);
        let mut curr = self.current_concurrency.lock().await;
        if *curr != clamped {
            *curr = clamped;
            *self.semaphore.lock().await = Arc::new(Semaphore::new(clamped));
        }
    }

    pub async fn enqueue(
        self: &Arc<Self>,
        items: Vec<EnqueueItem>,
        on_event: Channel<JobEvent>,
    ) -> Result<Vec<String>, AppError> {
        let mut ids = Vec::with_capacity(items.len());
        let sem = self.semaphore.lock().await.clone();

        for item in items {
            let job_id = item.job_id.clone();
            let (tx, rx) = watch::channel(false);
            self.cancels.lock().await.insert(job_id.clone(), tx);
            let _ = on_event.send(JobEvent::StatusChanged {
                job_id: job_id.clone(),
                status: JobStatus::Queued,
                output_path: None,
            });
            ids.push(job_id.clone());

            let mgr = Arc::clone(self);
            let sem_clone = Arc::clone(&sem);
            let ev = on_event.clone();
            tokio::spawn(async move {
                mgr.execute_job(item, rx, sem_clone, ev).await;
            });
        }
        Ok(ids)
    }

    pub async fn cancel_job(&self, job_id: &str) -> bool {
        if let Some(tx) = self.cancels.lock().await.get(job_id) {
            let _ = tx.send(true);
            true
        } else {
            false
        }
    }

    pub async fn cancel_all(&self) {
        let guard = self.cancels.lock().await;
        for tx in guard.values() {
            let _ = tx.send(true);
        }
    }

    pub async fn active_count(&self) -> usize {
        self.cancels.lock().await.len()
    }

    async fn execute_job(
        self: Arc<Self>,
        item: EnqueueItem,
        cancel_rx: watch::Receiver<bool>,
        sem: Arc<Semaphore>,
        on_event: Channel<JobEvent>,
    ) {
        let job_id = item.job_id.clone();
        let _permit = match sem.acquire_owned().await {
            Ok(p) => p,
            Err(_) => {
                self.cancels.lock().await.remove(&job_id);
                return;
            }
        };

        if *cancel_rx.borrow() {
            self.cancels.lock().await.remove(&job_id);
            let _ = on_event.send(JobEvent::Cancelled { job_id });
            return;
        }

        let res = self.run_pipeline(&item, cancel_rx, &on_event).await;
        self.cancels.lock().await.remove(&job_id);

        match res {
            Ok((output_path, input_size, output_size, duration_sec, elapsed_sec, encoder_used)) => {
                let _ = self
                    .store
                    .append_history(HistoryItem {
                        id: job_id.clone(),
                        input_path: item.input_path.clone(),
                        output_path: output_path.clone(),
                        preset: item.options.preset,
                        encoder_used: encoder_used.clone(),
                        input_size_bytes: input_size,
                        output_size_bytes: output_size,
                        duration_sec,
                        elapsed_sec,
                        finished_at: unix_timestamp_iso(),
                    })
                    .await;
                let _ = on_event.send(JobEvent::Completed {
                    job_id,
                    output_path,
                    input_size_bytes: input_size,
                    output_size_bytes: output_size,
                    elapsed_sec,
                    encoder_used,
                });
            }
            Err(AppError::Cancelled) => {
                let _ = on_event.send(JobEvent::Cancelled { job_id });
            }
            Err(err) => {
                let stderr_tail = match &err {
                    AppError::EncodeFailed { stderr_tail, .. } if !stderr_tail.is_empty() => {
                        Some(stderr_tail.clone())
                    }
                    _ => None,
                };
                let _ = on_event.send(JobEvent::Failed {
                    job_id,
                    code: err.code().to_string(),
                    message: err.to_string(),
                    stderr_tail,
                });
            }
        }
    }

    async fn run_pipeline(
        &self,
        item: &EnqueueItem,
        cancel_rx: watch::Receiver<bool>,
        on_event: &Channel<JobEvent>,
    ) -> Result<(String, u64, u64, f64, f64, String), AppError> {
        let settings = self.store.load().await;
        let ffmpeg = self
            .ffmpeg_cache
            .get_or_locate(settings.ffmpeg_path.as_deref(), &self.app_data_dir)
            .await
            .ok_or(AppError::FfmpegMissing)?;

        let input_path = Path::new(&item.input_path);
        let _ = on_event.send(JobEvent::StatusChanged {
            job_id: item.job_id.clone(),
            status: JobStatus::Probing,
            output_path: None,
        });

        let media = probe_media(&ffmpeg, input_path).await?;
        let final_output = resolve_output_path(input_path, &item.options)?;
        if final_output == input_path {
            return Err(AppError::SameInputOutput);
        }

        // 磁盘剩余空间检查
        if let Some(parent) = final_output.parent() {
            let check_dir = if parent.exists() {
                parent.to_path_buf()
            } else {
                parent
                    .ancestors()
                    .find(|a| a.exists())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| parent.to_path_buf())
            };
            if let Some(free_bytes) = available_disk_bytes(&check_dir) {
                let required = (media.size_bytes / 2).max(200 * 1024 * 1024);
                if free_bytes < required {
                    return Err(AppError::InsufficientDiskSpace {
                        available_mb: free_bytes / (1024 * 1024),
                        required_mb: required / (1024 * 1024),
                    });
                }
            }
        }

        let output_str = final_output.to_string_lossy().to_string();
        let _ = on_event.send(JobEvent::Probed {
            job_id: item.job_id.clone(),
            media: media.clone(),
            output_path: output_str.clone(),
        });

        let part_path = final_output.with_file_name(format!(
            "{}.part",
            final_output
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "out.mp4".into())
        ));

        let (args, encoder_used) = build_encode_args(
            input_path,
            &part_path,
            &media,
            &item.options,
            &ffmpeg.hw_encoders,
        )?;

        let _ = on_event.send(JobEvent::StatusChanged {
            job_id: item.job_id.clone(),
            status: JobStatus::Encoding,
            output_path: Some(output_str.clone()),
        });

        let ev_clone = on_event.clone();
        let job_id_clone = item.job_id.clone();
        let (final_size, elapsed_sec) = run_ffmpeg_encode(
            Path::new(&ffmpeg.path),
            &args,
            &part_path,
            &final_output,
            media.duration_sec,
            cancel_rx,
            move |progress| {
                let _ = ev_clone.send(JobEvent::Progress {
                    job_id: job_id_clone.clone(),
                    progress,
                });
            },
        )
        .await?;

        Ok((
            output_str,
            media.size_bytes,
            final_size,
            media.duration_sec,
            elapsed_sec,
            encoder_used,
        ))
    }
}

fn unix_timestamp_iso() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    secs.to_string()
}
