use crate::bili::BiliClient;
use crate::db;
use crate::ffmpeg::Tools;
use crate::model::{DeleteJobRequest, DeleteJobResult, Job, JobOverview, JobSnapshot};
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
    /// At most one scan command may run at a time. The UI supplies the scan id
    /// used by both scan events and `cancel_scan`.
    pub scan_control: Mutex<Option<(String, Arc<AtomicBool>)>>,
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

    pub fn try_begin_scan(&self, scan_id: &str) -> Result<Arc<AtomicBool>, String> {
        let mut slot = self.inner.scan_control.lock().map_err(|_| "扫描控制锁异常".to_string())?;
        if let Some((id, _)) = slot.as_ref() {
            return Err(format!("已有扫描任务（{}）正在进行，请先取消或等待完成", short_id(id)));
        }
        let flag = Arc::new(AtomicBool::new(false));
        *slot = Some((scan_id.to_string(), flag.clone()));
        Ok(flag)
    }

    pub fn cancel_scan(&self, scan_id: &str) -> Result<(), String> {
        let slot = self.inner.scan_control.lock().map_err(|_| "扫描控制锁异常".to_string())?;
        match slot.as_ref() {
            Some((id, flag)) if id == scan_id => {
                flag.store(true, Ordering::SeqCst);
                Ok(())
            }
            Some(_) => Err("扫描编号不匹配，不能取消其他扫描".into()),
            None => Err("当前没有正在进行的扫描".into()),
        }
    }

    pub fn finish_scan(&self, scan_id: &str) {
        if let Ok(mut slot) = self.inner.scan_control.lock() {
            if slot.as_ref().map(|(id, _)| id == scan_id).unwrap_or(false) {
                *slot = None;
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
        let active_id = self.active_job_id();
        let mut snapshot = {
            let conn = self.lock_db()?;
            db::snapshot_with_speed(&conn, job_id, self.speed_for(job_id))?
        };
        Self::annotate_job(&mut snapshot.job, active_id.as_deref());
        Ok(snapshot)
    }

    pub fn active_job_id(&self) -> Option<String> {
        self.inner.active.lock().ok().and_then(|a| a.as_ref().map(|c| c.job_id.clone()))
    }

    fn annotate_job(job: &mut Job, active_id: Option<&str>) {
        let reason = db::deletion_block_reason(&job.state, active_id == Some(job.job_id.as_str()));
        job.can_delete = reason.is_none();
        job.blocked_reason = reason;
    }

    /// List task records for the UI with current revision and deletion
    /// eligibility. The active scheduler id is read before any DB lock.
    pub fn list_jobs(&self) -> Result<Vec<JobOverview>, String> {
        let active_id = self.active_job_id();
        let mut jobs = {
            let conn = self.lock_db()?;
            db::list_overviews(&conn)?
        };
        for overview in &mut jobs {
            Self::annotate_job(&mut overview.job, active_id.as_deref());
        }
        Ok(jobs)
    }

    /// Delete explicitly selected records while holding the same scheduling
    /// lock used by downloads. DB transaction/revision checks are in db.rs.
    pub fn delete_job_records(&self, items: &[DeleteJobRequest]) -> Result<DeleteJobResult, String> {
        let active = self.inner.active.lock().map_err(|_| "任务调度锁异常".to_string())?;
        let active_id = active.as_ref().map(|c| c.job_id.as_str());
        let mut conn = self.lock_db()?;
        let result = db::delete_job_records(&mut conn, items, active_id)?;
        drop(conn);
        drop(active);
        Ok(result)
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
