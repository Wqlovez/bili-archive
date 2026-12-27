mod bili;
mod db;
mod download;
mod ffmpeg;
mod model;
mod naming;
mod scan;
mod state;
mod workbook;

use crate::bili::Creator;
use crate::ffmpeg::Tools;
use crate::model::{Diagnostics, JobOverview, JobSnapshot};
use crate::state::{AppState, Inner};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

#[tauri::command]
async fn search_creator(query: String, state: State<'_, AppState>) -> Result<Vec<Creator>, String> {
    let q = query.trim().to_string();
    if q.is_empty() {
        return Err("请输入要搜索的 UP 主昵称".into());
    }
    let mut last: Option<String> = None;
    for attempt in 0..2 {
        match state.inner.bili.search_creator(&q).await {
            Ok(v) => return Ok(v),
            Err(e) => {
                let transient = e.is_transient();
                last = Some(e.user_message());
                if !transient || attempt == 1 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        }
    }
    Err(last.unwrap_or_else(|| "搜索暂时不可用，请稍后重试或直接粘贴 UID／空间链接".into()))
}

#[tauri::command]
async fn resolve_creator(uid: u64, state: State<'_, AppState>) -> Result<Creator, String> {
    state.inner.bili.resolve_creator(uid).await.map_err(|e| e.user_message())
}

#[tauri::command]
async fn scan_creator(
    app: AppHandle,
    state: State<'_, AppState>,
    scan_id: Option<String>,
    uid: u64,
    year: i32,
    month: Option<u8>,
    root: String,
) -> Result<JobSnapshot, String> {
    let scan_id = scan_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let cancel = state.try_begin_scan(&scan_id)?;
    let result = scan::scan_creator(&app, &state.inner.db, &state.inner.bili, &scan_id, &cancel, uid, year, month, &root).await;
    state.finish_scan(&scan_id);
    let snapshot = result?;
    let _ = state.broadcast(&snapshot.job.job_id);
    Ok(state.snapshot(&snapshot.job.job_id).unwrap_or(snapshot))
}

#[tauri::command]
fn cancel_scan(scan_id: String, state: State<'_, AppState>) -> Result<(), String> {
    state.cancel_scan(&scan_id)
}

#[tauri::command]
fn get_job_snapshot(job_id: String, state: State<'_, AppState>) -> Result<JobSnapshot, String> {
    state.snapshot(&job_id)
}

#[tauri::command]
fn list_jobs(state: State<'_, AppState>) -> Result<Vec<JobOverview>, String> {
    state.list_jobs()
}

#[tauri::command]
fn delete_job_records(
    items: Vec<crate::model::DeleteJobRequest>, state: State<'_, AppState>,
) -> Result<crate::model::DeleteJobResult, String> {
    state.delete_job_records(&items)
}

#[tauri::command]
async fn start_job(
    job_id: String,
    mode: String,
    min_quality: Option<u32>,
    upgrade_existing: Option<bool>,
    state: State<'_, AppState>,
) -> Result<JobSnapshot, String> {
    download::start_job(&state, &job_id, &mode, min_quality.unwrap_or(0), upgrade_existing.unwrap_or(false)).await
}

#[tauri::command]
fn pause_job(job_id: String, state: State<'_, AppState>) -> Result<(), String> {
    download::pause_job(&state, &job_id)
}

#[tauri::command]
fn resume_job(job_id: String, state: State<'_, AppState>) -> Result<(), String> {
    download::resume_job(&state, &job_id)
}

#[tauri::command]
fn retry_failed_job(job_id: String, state: State<'_, AppState>) -> Result<(), String> {
    download::retry_failed_job(&state, &job_id)
}

#[tauri::command]
fn cancel_job(job_id: String, state: State<'_, AppState>) -> Result<(), String> {
    download::cancel_job(&state, &job_id)
}

#[tauri::command]
fn sync_manifest(job_id: String, state: State<'_, AppState>) -> Result<JobSnapshot, String> {
    download::sync_manifest_job(&state, &job_id)
}

#[tauri::command]
fn get_diagnostics(state: State<'_, AppState>) -> Diagnostics {
    let tools = &state.inner.tools;
    let (ffmpeg_available, ffmpeg_path, ffprobe_path, ffmpeg_version, ffprobe_version) = match tools {
        Ok(t) => (
            true,
            Some(t.ffmpeg.to_string_lossy().to_string()),
            Some(t.ffprobe.to_string_lossy().to_string()),
            ffmpeg::version_line(&t.ffmpeg),
            ffmpeg::version_line(&t.ffprobe),
        ),
        Err(_) => (false, None, None, None, None),
    };
    Diagnostics {
        app_version: state.inner.app_version.clone(),
        data_dir: state.inner.data_dir.to_string_lossy().to_string(),
        db_path: state.inner.db_path.to_string_lossy().to_string(),
        ffmpeg_available,
        ffmpeg_path,
        ffprobe_path,
        ffmpeg_version,
        ffprobe_version,
        anonymous_mode: true,
        notice: if ffmpeg_available {
            "当前使用 B 站公开 Web 接口匿名访问；不读取浏览器 Cookie，不保存登录令牌，不绕过验证码或风控。".into()
        } else {
            "未找到随附的 FFmpeg / ffprobe：可仅导出 Excel，下载与校验功能暂不可用。".into()
        },
    }
}

#[tauri::command]
fn open_local_path(app: AppHandle, path: String) -> Result<(), String> {
    let p = std::path::Path::new(&path);
    if !p.exists() {
        return Err(format!("路径不存在：{path}"));
    }
    app.opener().open_path(path, None::<&str>).map_err(|e| format!("无法用系统默认程序打开：{e}"))
}

#[tauri::command]
fn open_external_url(app: AppHandle, url: String) -> Result<(), String> {
    let parsed = url::Url::parse(&url).map_err(|e| format!("链接格式无效：{e}"))?;
    let host = parsed.host_str().unwrap_or("");
    let allowed_host = matches!(host, "www.bilibili.com" | "space.bilibili.com" | "search.bilibili.com" | "m.bilibili.com");
    if parsed.scheme() != "https" || !allowed_host {
        return Err("只允许在系统浏览器中打开 B 站页面链接。".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| format!("无法在系统浏览器中打开：{e}"))
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let handle = app.handle().clone();
            let data_dir = match std::env::var("BILI_ARCHIVE_DATA_DIR") {
                Ok(v) if !v.trim().is_empty() => PathBuf::from(v),
                _ => app
                    .path()
                    .app_local_data_dir()
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, format!("无法定位本地应用数据目录：{e}")))?,
            };
            std::fs::create_dir_all(&data_dir).map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, format!("无法创建应用数据目录：{e}")))?;
            let db_path = data_dir.join("bili-archive.db");
            let conn = db::open_db(&db_path).map_err(std::io::Error::other)?;
            db::recover_on_startup(&conn).map_err(std::io::Error::other)?;
            let tools: Result<Tools, String> = ffmpeg::locate_tools(&handle);
            let state = AppState {
                inner: Arc::new(Inner {
                    app: handle.clone(),
                    db: Arc::new(Mutex::new(conn)),
                    bili: bili::BiliClient::new(),
                    tools,
                    active: Mutex::new(None),
                    scan_control: Mutex::new(None),
                    speed: Mutex::new(None),
                    data_dir,
                    db_path,
                    app_version: env!("CARGO_PKG_VERSION").to_string(),
                }),
            };
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            search_creator,
            resolve_creator,
            scan_creator,
            cancel_scan,
            get_job_snapshot,
            list_jobs,
            delete_job_records,
            start_job,
            pause_job,
            resume_job,
            retry_failed_job,
            cancel_job,
            sync_manifest,
            get_diagnostics,
            open_local_path,
            open_external_url,
        ])
        .run(tauri::generate_context!())
        .expect("error while running FrameDock");
}
