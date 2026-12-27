use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub job_id: String,
    pub uid: u64,
    pub creator_name: String,
    pub creator_face: String,
    pub year: i32,
    pub month: Option<u8>,
    pub start_ts: i64,
    pub end_ts: i64,
    pub root: String,
    pub root_id: Option<i64>,
    pub state: String,
    pub scan_complete: bool,
    pub issues: Option<String>,
    pub mode: Option<String>,
    pub min_quality: u32,
    pub upgrade_existing: bool,
    pub manifest_path: Option<String>,
    pub manifest_version: i64,
    pub manifest_pending: bool,
    pub last_error: Option<String>,
    pub reported_total: u64,
    pub raw_count: u64,
    pub own_count: u64,
    pub collab_excluded: u64,
    pub pages_scanned: u32,
    /// Monotonically increasing optimistic-concurrency revision. Updated by a
    /// database trigger on every job write; old rows start at 1.
    pub revision: i64,
    pub can_delete: bool,
    pub blocked_reason: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartView {
    pub cid: u64,
    pub p_index: u32,
    pub part_title: String,
    pub page_url: String,
    pub duration: u64,
    pub status: String,
    pub error: Option<String>,
    pub retry_count: i64,
    pub received_bytes: i64,
    pub total_bytes: i64,
    pub relative_path: Option<String>,
    pub quality: Option<String>,
    pub media_width: Option<u32>,
    pub media_height: Option<u32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub file_size: Option<i64>,
    pub target_quality: Option<String>,
    pub source: Option<String>,
    pub quality_note: Option<String>,
    pub upgrade_result: Option<String>,
    pub video_fps: Option<f64>,
    pub video_bitrate: Option<i64>,
    pub audio_bitrate: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoView {
    pub bvid: String,
    pub title: String,
    pub pubdate: i64,
    pub date_text: String,
    pub datetime_text: String,
    pub page_url: String,
    pub part_count: u32,
    pub parse_error: Option<String>,
    pub state: String,
    pub status_label: String,
    pub progress: f64,
    pub completed_parts: u32,
    pub failed_parts: u32,
    pub restricted_parts: u32,
    pub explanation: String,
    pub parts: Vec<PartView>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub total_parts: u32,
    pub total_videos: u32,
    pub processed_parts: u32,
    pub done_parts: u32,
    pub reused_parts: u32,
    pub failed_parts: u32,
    pub restricted_parts: u32,
    pub cancelled_parts: u32,
    pub pending_parts: u32,
    pub active_index: Option<u32>,
    pub active_bvid: Option<String>,
    pub active_cid: Option<u64>,
    pub total_bytes: i64,
    pub received_bytes: i64,
    pub speed_bps: u64,
    pub below_target_parts: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobSnapshot {
    pub job: Job,
    pub videos: Vec<VideoView>,
    pub summary: Summary,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobOverview {
    pub job: Job,
    pub summary: Summary,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteJobRequest {
    pub job_id: String,
    pub revision: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteJobResult {
    pub deleted_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgress {
    pub scan_id: String,
    pub stage: String,
    pub message: String,
    pub pages_scanned: u32,
    pub reported_total: u64,
    pub raw_count: u64,
    pub verified: u64,
    pub to_verify: u64,
    pub included: u64,
}

/// One row/change in the v0.4 streaming preview. `state` is one of
/// `cached`, `pending`, `confirmed` or `removed`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanPreviewRow {
    pub bvid: String,
    pub title: String,
    pub pubdate: i64,
    pub page_url: String,
    pub part_count: u32,
    pub verified_at: Option<i64>,
    pub state: String,
    pub stale: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanPreviewEvent {
    pub scan_id: String,
    pub seq: u64,
    pub source: String,
    pub verified_at: Option<i64>,
    pub rows: Vec<ScanPreviewRow>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostics {
    pub app_version: String,
    pub data_dir: String,
    pub db_path: String,
    pub ffmpeg_available: bool,
    pub ffmpeg_path: Option<String>,
    pub ffprobe_path: Option<String>,
    pub ffmpeg_version: Option<String>,
    pub ffprobe_version: Option<String>,
    pub anonymous_mode: bool,
    pub notice: String,
}

#[derive(Debug, Clone)]
pub struct PartRecord {
    pub job_id: String,
    pub bvid: String,
    pub cid: u64,
    pub p_index: u32,
    pub part_title: String,
    pub page_url: String,
    pub duration: u64,
    pub status: String,
    pub error: Option<String>,
    pub retry_count: i64,
    pub received_bytes: i64,
    pub total_bytes: i64,
    pub target_rel_path: Option<String>,
    pub media_quality: Option<String>,
    pub media_width: Option<u32>,
    pub media_height: Option<u32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub file_size: Option<i64>,
    pub sha256: Option<String>,
    pub video_track_id: Option<i64>,
    pub audio_track_id: Option<i64>,
    pub video_total_bytes: Option<i64>,
    pub audio_total_bytes: Option<i64>,
    pub target_quality: Option<String>,
    pub source_kind: Option<String>,
    pub quality_note: Option<String>,
    pub upgrade_result: Option<String>,
    pub video_fps: Option<f64>,
    pub video_bitrate: Option<i64>,
    pub audio_bitrate: Option<i64>,
    pub upgrade_candidate: bool,
    pub upgrade_old_json: Option<String>,
    pub upgrade_backup_path: Option<String>,
    pub title: String,
    pub pubdate: i64,
    pub part_count: u32,
}

#[derive(Debug, Clone)]
pub struct VideoRecord {
    pub job_id: String,
    pub bvid: String,
    pub title: String,
    pub pubdate: i64,
    pub owner_uid: u64,
    pub owner_name: String,
    pub page_url: String,
    pub part_count: u32,
    pub parse_error: Option<String>,
    pub aid: u64,
    pub cover: String,
    pub duration: u64,
}
