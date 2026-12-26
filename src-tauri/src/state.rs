use crate::bili::BiliClient;
use crate::db;
use crate::ffmpeg::Tools;
use crate::model::JobSnapshot;
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::{AppHandle, Emitter};

#[derive(Debug)]
pub struct JobControl {
    pub job_id: String,
    pub pause: AtomicBool,
    pub cancel: AtomicBool,
}

impl JobControl {
    pub fn new(job_id: &str) -> Self {
        Self { job_id: job_id.to_string(), pause: AtomicBool::new(false), cancel: AtomicBool::new(false) }
    }
    pub fn request_pause(&self) {
        self.pause.store(true, Ordering::SeqCst);
    }
    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
    pub fn is_pause(&self) -> bool {
        self.pause.load(Ordering::SeqCst)
    }
    pub fn is_cancel(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

pub struct Inner {
    pub app: AppHandle,
    pub db: Arc<Mutex<Connection>>,
    pub bili: BiliClient,
    pub tools: Result<Tools, String>,
    pub active: Mutex<Option<Arc<JobControl>>>,
    pub speed: Mutex<Option<(String, u64)>>,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub app_version: String,
}

#[derive(Clone)]
pub struct AppState {
    pub inner: Arc<Inner>,
}

impl AppState {
    pub fn lock_db(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.inner.db.lock().map_err(|_| "本地数据库锁异常，请重启应用".to_string())
    }

    pub fn try_begin_active(&self, job_id: &str) -> Result<Arc<JobControl>, String> {
        let mut active = self.inner.active.lock().map_err(|_| "任务调度锁异常".to_string())?;
        if let Some(current) = active.as_ref() {
            return Err(format!("已有任务（{}）正在执行，请先暂停或取消它，再开始新的下载", short_id(&current.job_id)));
        }
        let c = Arc::new(JobControl::new(job_id));
        *active = Some(c.clone());
        Ok(c)
    }

    pub fn current_active(&self, job_id: &str) -> Option<Arc<JobControl>> {
        self.inner.active.lock().ok().and_then(|a| a.as_ref().filter(|c| c.job_id == job_id).cloned())
    }

    pub fn clear_active(&self, job_id: &str) {
        if let Ok(mut active) = self.inner.active.lock() {
            if active.as_ref().map(|c| c.job_id == job_id).unwrap_or(false) {
                *active = None;
            }
        }
    }

    pub fn set_speed(&self, job_id: &str, bps: u64) {
        if let Ok(mut speed) = self.inner.speed.lock() {
            *speed = Some((job_id.to_string(), bps));
        }
    }

    pub fn clear_speed(&self, job_id: &str) {
        if let Ok(mut speed) = self.inner.speed.lock() {
            if speed.as_ref().map(|(id, _)| id == job_id).unwrap_or(false) {
                *speed = None;
            }
        }
    }

    pub fn speed_for(&self, job_id: &str) -> u64 {
        self.inner
            .speed
            .lock()
            .ok()
            .and_then(|s| s.as_ref().filter(|(id, _)| id == job_id).map(|(_, b)| *b))
            .unwrap_or(0)
    }

    pub fn snapshot(&self, job_id: &str) -> Result<JobSnapshot, String> {
        let conn = self.lock_db()?;
        db::snapshot_with_speed(&conn, job_id, self.speed_for(job_id))
    }

    /// Read the current database state and broadcast it to the UI.
    pub fn broadcast(&self, job_id: &str) -> Result<JobSnapshot, String> {
        let snapshot = self.snapshot(job_id)?;
        let _ = self.inner.app.emit("job-updated", &snapshot);
        Ok(snapshot)
    }
}

pub fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}
