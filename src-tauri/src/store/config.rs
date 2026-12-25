use crate::error::AppError;
use crate::jobs::model::{AppSettings, HistoryItem};
use std::path::PathBuf;
use tokio::sync::Mutex;

pub struct ConfigStore {
    file_path: PathBuf,
    lock: Mutex<()>,
}

impl ConfigStore {
    pub fn new(config_dir: PathBuf) -> Self {
        Self {
            file_path: config_dir.join("settings.json"),
            lock: Mutex::new(()),
        }
    }

    pub async fn load(&self) -> AppSettings {
        let _guard = self.lock.lock().await;
        match tokio::fs::read_to_string(&self.file_path).await {
            Ok(content) => serde_json::from_str(&content).unwrap_or_default(),
            Err(_) => AppSettings::default(),
        }
    }

    pub async fn save(&self, settings: &AppSettings) -> Result<(), AppError> {
        let _guard = self.lock.lock().await;
        self.write_atomic(settings).await
    }

    pub async fn append_history(&self, item: HistoryItem) -> Result<(), AppError> {
        let _guard = self.lock.lock().await;
        let mut settings = match tokio::fs::read_to_string(&self.file_path).await {
            Ok(content) => serde_json::from_str::<AppSettings>(&content).unwrap_or_default(),
            Err(_) => AppSettings::default(),
        };
        settings.history.insert(0, item);
        settings.history.truncate(100);
        self.write_atomic(&settings).await
    }

    async fn write_atomic(&self, settings: &AppSettings) -> Result<(), AppError> {
        if let Some(parent) = self.file_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let tmp = self.file_path.with_extension("json.tmp");
        let data = serde_json::to_vec_pretty(settings)
            .map_err(|e| AppError::Io(format!("配置序列化失败：{e}")))?;
        tokio::fs::write(&tmp, data).await?;
        tokio::fs::rename(&tmp, &self.file_path).await?;
        Ok(())
    }
}
