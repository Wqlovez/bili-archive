//! Serial download pipeline, DASH→MP4 muxing, validation, resume and manifest updates.

use crate::bili::{DashTrack, ErrorKind, PlayInfo};
use crate::db::{self, db_err};
use crate::ffmpeg::{self, MediaProbe};
use crate::model::*;
use crate::naming;
use crate::state::{AppState, JobControl};
use crate::workbook;
use futures_util::StreamExt;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MEDIA_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const MEDIA_CHUNK: u64 = 4 * 1024 * 1024;
const SAFE_FREE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone)]
struct ExistingFile {
    rel_path: String,
    size: i64,
    sha256: String,
    quality: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    video_codec: Option<String>,
    audio_codec: Option<String>,
    video_fps: Option<f64>,
    video_bitrate: Option<i64>,
    audio_bitrate: Option<i64>,
    source_kind: Option<String>,
    duration: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UpgradeOldSpec {
    rel_path: String,
    size: i64,
    sha256: String,
    quality: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    video_codec: Option<String>,
    audio_codec: Option<String>,
    video_fps: Option<f64>,
    video_bitrate: Option<i64>,
    audio_bitrate: Option<i64>,
    source_kind: Option<String>,
    duration: u64,
}

impl UpgradeOldSpec {
    fn from_existing(old: &ExistingFile) -> Self {
        Self {
            rel_path: old.rel_path.clone(), size: old.size, sha256: old.sha256.clone(),
            quality: old.quality.clone(), width: old.width, height: old.height,
            video_codec: old.video_codec.clone(), audio_codec: old.audio_codec.clone(),
            video_fps: old.video_fps, video_bitrate: old.video_bitrate,
            audio_bitrate: old.audio_bitrate, source_kind: old.source_kind.clone(), duration: old.duration,
        }
    }
    fn describe(&self) -> String {
        self.quality.clone().unwrap_or_else(|| match (self.width, self.height) {
            (Some(w), Some(h)) => format!("{w}×{h}"),
            _ => "画质未知".into(),
        })
    }
}

fn load_existing_file(conn: &Connection, root_id: i64, bvid: &str, cid: u64) -> Result<Option<ExistingFile>, String> {
    conn.query_row(
        "SELECT rel_path,size,sha256,media_quality,media_width,media_height,video_codec,audio_codec,video_fps,video_bitrate,audio_bitrate,source_kind,duration
         FROM files WHERE root_id=?1 AND bvid=?2 AND cid=?3",
        params![root_id, bvid, cid],
        |r| Ok(ExistingFile {
            rel_path: r.get(0)?, size: r.get(1)?, sha256: r.get(2)?, quality: r.get(3)?,
            width: r.get::<_, Option<i64>>(4)?.map(|x| x as u32),
            height: r.get::<_, Option<i64>>(5)?.map(|x| x as u32),
            video_codec: r.get(6)?, audio_codec: r.get(7)?, video_fps: r.get(8)?,
            video_bitrate: r.get(9)?, audio_bitrate: r.get(10)?, source_kind: r.get(11)?,
            duration: r.get::<_, i64>(12)?.max(0) as u64,
        }),
    ).optional().map_err(db_err)
}

fn quality_target_label(min_quality: u32) -> String {
    if min_quality == 0 { "最高可用".into() } else { format!("至少 {min_quality}P") }
}

fn short_side(width: Option<u32>, height: Option<u32>) -> Option<u32> {
    match (width, height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some(w.min(h)),
        _ => None,
    }
}

#[derive(Debug)]
enum EndReason {
    Completed,
    Paused,
    PausedWithMessage(String),
    Cancelled,
    Fatal(String),
}

#[derive(Debug)]
enum PartOutcome {
    Continue,
    Pause,
    Cancel,
    RiskPause(String),
    DiskPause(String),
}

#[derive(Debug)]
enum SelectedMedia {
    Dash { video: DashTrack, audio: Option<DashTrack>, duration_ms: u64 },
    Progressive { urls: Vec<String>, size: u64, duration_ms: u64, quality: i64 },
}

#[derive(Debug)]
enum TrackEnd {
    Complete,
    Paused,
    Cancelled,
}

#[derive(Debug)]
enum TrackError {
    Expired,
    RangeMismatch,
    Risk(String),
    Transient(String),
    DiskFull(String),
    Io(String),
    Fatal(String),
}

struct ProgressTracker {
    state: AppState,
    job_id: String,
    bvid: String,
    cid: u64,
    video_path: PathBuf,
    audio_path: PathBuf,
    video_total: u64,
    audio_total: u64,
    control: Arc<JobControl>,
    last_emit: Instant,
    last_time: Instant,
    last_bytes: u64,
    speed: f64,
}

impl ProgressTracker {
    fn new(
        state: AppState, job_id: &str, bvid: &str, cid: u64, video_path: PathBuf, audio_path: PathBuf,
        video_total: u64, audio_total: u64, control: Arc<JobControl>,
    ) -> Self {
        let now = Instant::now();
        Self {
            state, job_id: job_id.to_string(), bvid: bvid.to_string(), cid,
            video_path, audio_path, video_total, audio_total, control,
            last_emit: now, last_time: now, last_bytes: 0, speed: 0.0,
        }
    }

    fn received(&self) -> u64 {
        file_len_capped(&self.video_path, self.video_total) + file_len_capped(&self.audio_path, self.audio_total)
    }

    fn record(&mut self, force: bool) -> Result<(), String> {
        let now = Instant::now();
        if !force && now.duration_since(self.last_emit) < Duration::from_millis(160) {
            return Ok(());
        }
        let received = self.received();
        let elapsed = now.duration_since(self.last_time).as_secs_f64();
        if elapsed > 0.001 {
            let inst = (received as f64 - self.last_bytes as f64).max(0.0) / elapsed;
            self.speed = if self.speed <= 0.0 { inst } else { self.speed * 0.65 + inst * 0.35 };
        }
        let total = self.video_total + self.audio_total;
        self.state.set_speed(&self.job_id, self.speed.max(0.0) as u64);
        {
            let conn = self.state.lock_db()?;
            conn.execute(
                "UPDATE parts SET received_bytes=?4, total_bytes=?5, updated_at=?6 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
                params![self.job_id, self.bvid, self.cid, received as i64, total as i64, db::now_ts()],
            ).map_err(db_err)?;
        }
        self.state.broadcast(&self.job_id)?;
        self.last_emit = now;
        self.last_time = now;
        self.last_bytes = received;
        Ok(())
    }

    fn note_retry(&self) -> Result<(), String> {
        {
            let conn = self.state.lock_db()?;
            conn.execute(
                "UPDATE parts SET retry_count=retry_count+1, updated_at=?4 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
                params![self.job_id, self.bvid, self.cid, db::now_ts()],
            ).map_err(db_err)?;
        }
        self.state.broadcast(&self.job_id)?;
        Ok(())
    }
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn file_len_capped(path: &Path, cap: u64) -> u64 {
    file_len(path).min(cap)
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("无法读取文件进行校验：{e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("计算文件摘要失败：{e}"))?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn is_disk_full(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(28 | 39 | 112 | 122))
}

fn load_job(state: &AppState, job_id: &str) -> Result<Job, String> {
    let conn = state.lock_db()?;
    db::get_job(&conn, job_id)
}

fn get_part(state: &AppState, job_id: &str, bvid: &str, cid: u64) -> Result<PartRecord, String> {
    let conn = state.lock_db()?;
    db::get_parts(&conn, job_id)?
        .into_iter()
        .find(|p| p.bvid == bvid && p.cid == cid)
        .ok_or_else(|| "分 P 记录不存在".to_string())
}

fn set_part_status(state: &AppState, job_id: &str, bvid: &str, cid: u64, status: &str, error: Option<&str>) -> Result<(), String> {
    let conn = state.lock_db()?;
    conn.execute(
        "UPDATE parts SET status=?4, error=?5, updated_at=?6 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
        params![job_id, bvid, cid, status, error, db::now_ts()],
    ).map_err(db_err)?;
    Ok(())
}

fn terminal_part(state: &AppState, job_id: &str, bvid: &str, cid: u64, status: &str, error: &str) -> Result<(), String> {
    set_part_status(state, job_id, bvid, cid, status, Some(error))?;
    state.broadcast(job_id)?;
    Ok(())
}

fn inc_retry_only(state: &AppState, job_id: &str, bvid: &str, cid: u64) -> Result<(), String> {
    {
        let conn = state.lock_db()?;
        conn.execute(
            "UPDATE parts SET retry_count=retry_count+1, updated_at=?4 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
            params![job_id, bvid, cid, db::now_ts()],
        ).map_err(db_err)?;
    }
    state.broadcast(job_id)?;
    Ok(())
}

struct Interrupt {
    cancel: bool,
}

async fn wait_or_interrupt(control: &JobControl, secs: u64) -> Option<Interrupt> {
    let ticks = secs.saturating_mul(10);
    for _ in 0..ticks.max(1) {
        if control.is_cancel() {
            return Some(Interrupt { cancel: true });
        }
        if control.is_pause() {
            return Some(Interrupt { cancel: false });
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    None
}

fn check_ctrl(control: &JobControl) -> Option<PartOutcome> {
    if control.is_cancel() {
        Some(PartOutcome::Cancel)
    } else if control.is_pause() {
        Some(PartOutcome::Pause)
    } else {
        None
    }
}

fn media_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(MEDIA_UA)
        .https_only(true)
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("无法构建媒体下载客户端：{e}"))
}

fn track_urls(track: &DashTrack) -> Vec<String> {
    let mut v = vec![track.base_url.clone()];
    for u in &track.backup_urls {
        if !v.contains(u) {
            v.push(u.clone());
        }
    }
    v
}

fn track_urls_progressive(seg: &crate::bili::DurlSegment) -> Vec<String> {
    let mut v = vec![seg.url.clone()];
    for u in &seg.backup_urls {
        if !v.contains(u) {
            v.push(u.clone());
        }
    }
    v
}

/// Progressive HTML5 MP4s use a negative track id as a marker. Encoding the
/// quality tier in it lets a pause/resume notice when the offered MP4 changed
/// between attempts and only then discard the partial file.
fn progressive_track_id(quality: i64) -> i64 {
    -1000 - quality.max(0)
}

fn is_progressive_track_id(id: i64) -> bool {
    // Older versions used -1 as the progressive marker.
    id == -1 || id <= -1000
}

fn codec_label(codec: &str, probe_style: bool) -> String {
    let c = codec.to_ascii_lowercase();
    if c.starts_with("avc1") || c == "h264" { "H.264".into() }
    else if c.starts_with("hev1") || c.starts_with("hvc1") || c == "hevc" { "H.265".into() }
    else if c.starts_with("av01") || c == "av1" { "AV1".into() }
    else if c.starts_with("mp4a") || c == "aac" { "AAC".into() }
    else if c == "mp3" { "MP3".into() }
    else if c == "opus" { "Opus".into() }
    else if c.is_empty() { if probe_style { "未知".into() } else { "未知".into() } }
    else { codec.to_string() }
}

fn pick_video(videos: &[DashTrack]) -> Option<&DashTrack> {
    let mut candidates: Vec<(u8, &DashTrack)> = videos
        .iter()
        .filter_map(|v| {
            let codec = v.codecs.to_ascii_lowercase();
            let mime_mp4 = v.mime_type.to_ascii_lowercase().contains("mp4");
            if codec.starts_with("avc1") {
                Some((0, v))
            } else if mime_mp4 && (codec.starts_with("hev1") || codec.starts_with("hvc1") || codec.starts_with("av01")) {
                Some((1, v))
            } else {
                None
            }
        })
        .collect();
    candidates.sort_by(|a, b| {
        b.1.height.cmp(&a.1.height)
            .then(a.0.cmp(&b.0))
            .then(b.1.bandwidth.cmp(&a.1.bandwidth))
            .then(b.1.id.cmp(&a.1.id))
    });
    candidates.first().map(|(_, v)| *v)
}

fn pick_audio(audios: &[DashTrack]) -> Option<&DashTrack> {
    let mut candidates: Vec<(u8, &DashTrack)> = audios
        .iter()
        .filter_map(|a| {
            let codec = a.codecs.to_ascii_lowercase();
            if codec.starts_with("mp4a") {
                Some((0, a))
            } else if a.mime_type.to_ascii_lowercase().contains("mp4") {
                Some((1, a))
            } else {
                None
            }
        })
        .collect();
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.bandwidth.cmp(&a.1.bandwidth)).then(b.1.id.cmp(&a.1.id)));
    candidates.first().map(|(_, a)| *a)
}

fn choose_media(play: &PlayInfo) -> Result<SelectedMedia, String> {
    if !play.videos.is_empty() {
        let video = pick_video(&play.videos).ok_or_else(|| "播放接口没有返回可封装为 MP4 的兼容视频编码（H.264 / H.265 / AV1）".to_string())?;
        let audio = if play.audios.is_empty() {
            None
        } else {
            Some(pick_audio(&play.audios).ok_or_else(|| "播放接口没有返回可封装为 MP4 的兼容音轨（AAC）".to_string())?)
        };
        return Ok(SelectedMedia::Dash { video: video.clone(), audio: audio.cloned(), duration_ms: play.duration_ms });
    }
    if !play.durl.is_empty() {
        if play.durl.len() == 1 {
            let seg = &play.durl[0];
            return Ok(SelectedMedia::Progressive {
                urls: track_urls_progressive(seg),
                size: seg.size,
                duration_ms: play.duration_ms,
                quality: play.quality,
            });
        }
        return Err("播放接口只返回了分段 durl，当前版本暂不支持多段无损拼接".into());
    }
    Err("播放接口没有返回可下载的 DASH 或 MP4 地址".into())
}

fn annotate_candidate(state: &AppState, job_id: &str, bvid: &str, cid: u64, play: &PlayInfo) -> Result<(), String> {
    let conn = state.lock_db()?;
    conn.execute(
        "UPDATE parts SET source_kind=?4, quality_note=?5, error=NULL, updated_at=?6 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
        params![job_id, bvid, cid, play.source_kind, play.quality_note, db::now_ts()],
    ).map_err(db_err)?;
    Ok(())
}

/// After ffprobe validation, write the actually delivered specifications back
/// to parts. This is the source of truth for Excel and for the minimum-quality
/// decision; selection labels are never used as measured quality.
fn record_probe_specs(state: &AppState, job_id: &str, bvid: &str, cid: u64, probe: &MediaProbe, min_quality: u32) -> Result<(), String> {
    let part = get_part(state, job_id, bvid, cid)?;
    let vc = codec_label(probe.video_codec.as_deref().unwrap_or(""), true);
    let ac = probe.audio_codec.as_deref().map(|c| codec_label(c, true)).unwrap_or_else(|| "无音轨".into());
    let width = probe.width.unwrap_or(0);
    let height = probe.height.unwrap_or(0);
    let quality = format!("{width}×{height} · {vc} · {ac}");
    let shot = short_side(probe.width, probe.height).unwrap_or(0);
    let mut note = part.quality_note.unwrap_or_default();
    if !note.contains("成品实测") {
        if !note.is_empty() { note.push('；'); }
        note.push_str(&format!("成品实测 {width}×{height}"));
        if let Some(fps) = probe.video_fps {
            note.push_str(&format!("，{fps:.2} fps"));
        }
        if min_quality > 0 && shot < min_quality {
            note.push_str(&format!("，未达至少 {min_quality}P"));
        }
    }
    let conn = state.lock_db()?;
    conn.execute(
        "UPDATE parts SET media_quality=?4, media_width=?5, media_height=?6, video_codec=?7, audio_codec=?8, video_fps=?9, video_bitrate=?10, audio_bitrate=?11, quality_note=?12, upgrade_result=COALESCE(upgrade_result, ?13), updated_at=?14 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
        params![
            job_id, bvid, cid, quality, probe.width.map(|w| w as i64), probe.height.map(|h| h as i64),
            vc, ac, probe.video_fps, probe.video_bitrate.map(|v| v as i64),
            probe.audio_bitrate.map(|v| v as i64), note, if part.upgrade_candidate { None } else { Some("新下载") }, db::now_ts()
        ],
    ).map_err(db_err)?;
    Ok(())
}

fn validate_probe(probe: &MediaProbe, expected_audio: Option<bool>, expected_duration_s: f64) -> Result<(), String> {
    let fmt_ok = probe.format_names.split(',').any(|f| f.trim() == "mp4" || f.trim() == "mov");
    if !fmt_ok {
        return Err(format!("输出不是 MP4 容器（ffprobe 识别为 {}）", probe.format_names));
    }
    if probe.video_streams < 1 {
        return Err("输出不含视频轨".into());
    }
    if expected_audio == Some(true) && probe.audio_streams < 1 {
        return Err("输出缺少预期音轨（来源有音轨但合并结果无音轨）".into());
    }
    if probe.duration <= 0.1 {
        return Err("输出时长无效".into());
    }
    if expected_duration_s > 0.0 {
        let tolerance = (expected_duration_s * 0.05).max(2.0);
        if (probe.duration - expected_duration_s).abs() > tolerance {
            return Err(format!(
                "输出时长 {:.2}s 与来源 {:.2}s 相差超过校验容差",
                probe.duration, expected_duration_s
            ));
        }
    }
    Ok(())
}

fn quality_from_tracks(video: &DashTrack, audio: Option<&DashTrack>) -> String {
    let a = audio.map(|a| codec_label(&a.codecs, false)).unwrap_or_else(|| "无音轨".into());
    format!("{}×{} · {} · {}", video.width, video.height, codec_label(&video.codecs, false), a)
}

fn retry_delay(attempt: usize) -> u64 {
    match attempt { 0 => 2, 1 => 5, _ => 15 }
}

async fn probe_track_total(http: &reqwest::Client, urls: &[String], referer: &str, control: &JobControl) -> Result<u64, TrackError> {
    let mut last: TrackError = TrackError::Expired;
    for attempt in 0..4usize {
        let mut transient = false;
        for url in urls {
            match media_range_request(http, url, 0, 0, referer).await {
                Ok((status, headers, _)) if status == 206 => {
                    if let Some(total) = parse_content_range_total(headers.get("content-range").and_then(|v| v.to_str().ok())) {
                        if total > 0 {
                            return Ok(total);
                        }
                    }
                    last = TrackError::Transient("媒体响应缺少有效的 Content-Range".into());
                    transient = true;
                }
                Ok((status, headers, _)) if status == 200 => {
                    // A server that ignores Range still exposes the total through Content-Length.
                    if let Some(total) = headers
                        .get("content-length")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.trim().parse::<u64>().ok())
                    {
                        if total > 0 {
                            return Ok(total);
                        }
                    }
                    last = TrackError::Transient("媒体响应缺少有效的长度".into());
                    transient = true;
                }
                Ok((401 | 403 | 410, _, _)) => last = TrackError::Expired,
                Ok((412 | 429, _, _)) => return Err(TrackError::Risk("媒体服务器限制了请求（HTTP 412/429）".into())),
                Ok((status, _, _)) if status >= 500 => {
                    last = TrackError::Transient(format!("媒体服务器暂时异常（HTTP {status}）"));
                    transient = true;
                }
                Ok((status, _, _)) => {
                    last = TrackError::Transient(format!("媒体服务器返回 HTTP {status}"));
                    transient = true;
                }
                Err(e) => {
                    last = TrackError::Transient(format!("媒体请求失败：{e}"));
                    transient = true;
                }
            }
        }
        if !transient {
            // 403/410 on every backup: re-resolving the play URL may help.
            return Err(last);
        }
        if attempt < 3 {
            if wait_or_interrupt(control, retry_delay(attempt)).await.is_some() {
                // Caller sees Expired, re-enters its resolve loop, and checks pause/cancel there.
                return Err(TrackError::Expired);
            }
        }
    }
    Err(last)
}

fn parse_content_range_total(v: Option<&str>) -> Option<u64> {
    let s = v?;
    s.rsplit('/').next()?.trim().parse::<u64>().ok()
}

fn parse_content_range_start(v: Option<&str>) -> Option<u64> {
    let s = v?;
    let s = s.strip_prefix("bytes ")?;
    s.split('-').next()?.trim().parse::<u64>().ok()
}

async fn media_range_request(
    http: &reqwest::Client, url: &str, start: u64, end: u64, referer: &str,
) -> Result<(u16, reqwest::header::HeaderMap, reqwest::Response), String> {
    let resp = http
        .get(url)
        .header("Range", format!("bytes={start}-{end}"))
        .header("Referer", referer)
        .header("Origin", "https://www.bilibili.com")
        .header("Accept", "*/*")
        .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    Ok((status, headers, resp))
}

async fn download_track(
    _state: &AppState, http: &reqwest::Client, urls: &[String], dest: &Path, total: u64, referer: &str,
    tracker: &mut ProgressTracker,
) -> Result<TrackEnd, TrackError> {
    if total == 0 {
        return Err(TrackError::Io("媒体流总长度为 0".into()));
    }
    if let Some(parent) = dest.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            return Err(TrackError::Io(format!("无法创建临时目录：{e}")));
        }
    }
    let mut transient_retries = 0usize;
    loop {
        if tracker.control.is_cancel() { return Ok(TrackEnd::Cancelled); }
        if tracker.control.is_pause() { return Ok(TrackEnd::Paused); }
        let mut offset = file_len(dest);
        if offset > total {
            let _ = fs::remove_file(dest);
            return Err(TrackError::RangeMismatch);
        }
        if offset == total {
            return Ok(TrackEnd::Complete);
        }
        let end = (offset + MEDIA_CHUNK - 1).min(total - 1);
        let mut chosen: Option<(reqwest::Response, u16, String)> = None;
        let mut last: Option<TrackError> = None;
        let mut retryable_transient = false;
        for url in urls {
            match media_range_request(http, url, offset, end, referer).await {
                Ok((status, headers, resp)) => {
                    if status == 206 {
                        let cr_start = parse_content_range_start(headers.get("content-range").and_then(|v| v.to_str().ok()));
                        let cr_total = parse_content_range_total(headers.get("content-range").and_then(|v| v.to_str().ok()));
                        if cr_start != Some(offset) || cr_total != Some(total) {
                            last = Some(TrackError::RangeMismatch);
                            continue;
                        }
                        chosen = Some((resp, status, url.clone()));
                        break;
                    } else if status == 200 {
                        if offset > 0 {
                            last = Some(TrackError::RangeMismatch);
                            continue;
                        }
                        let len = resp.content_length().unwrap_or(0);
                        if len != total {
                            last = Some(TrackError::RangeMismatch);
                            continue;
                        }
                        chosen = Some((resp, status, url.clone()));
                        break;
                    } else if matches!(status, 401 | 403 | 410) {
                        last = Some(TrackError::Expired);
                    } else if matches!(status, 412 | 429) {
                        return Err(TrackError::Risk(format!("媒体服务器限制了请求（HTTP {status}）")));
                    } else if status == 416 {
                        last = Some(TrackError::RangeMismatch);
                    } else {
                        last = Some(TrackError::Transient(format!("媒体服务器返回 HTTP {status}")));
                        retryable_transient = true;
                    }
                }
                Err(e) => {
                    last = Some(TrackError::Transient(format!("媒体请求失败：{e}")));
                    retryable_transient = true;
                }
            }
        }
        let Some((resp, _status, _url)) = chosen else {
            match last {
                Some(TrackError::Expired) if !retryable_transient => return Err(TrackError::Expired),
                Some(TrackError::RangeMismatch) if !retryable_transient => return Err(TrackError::RangeMismatch),
                Some(TrackError::Risk(m)) => return Err(TrackError::Risk(m)),
                Some(TrackError::Transient(m)) if retryable_transient && transient_retries < 3 => {
                    if let Err(e) = tracker.note_retry() {
                        return Err(TrackError::Fatal(e));
                    }
                    let wait = retry_delay(transient_retries);
                    transient_retries += 1;
                    if let Some(i) = wait_or_interrupt(&tracker.control, wait).await {
                        return Ok(if i.cancel { TrackEnd::Cancelled } else { TrackEnd::Paused });
                    }
                    let _ = m;
                    continue;
                }
                Some(TrackError::Transient(m)) => return Err(TrackError::Transient(m)),
                Some(e) => return Err(e),
                None => return Err(TrackError::Transient("媒体服务器没有返回可用响应".into())),
            }
        };
        let mut f = match if offset == 0 {
            File::create(dest)
        } else {
            OpenOptions::new().append(true).open(dest)
        } {
            Ok(f) => f,
            Err(e) => return Err(TrackError::Io(format!("无法打开临时媒体文件：{e}"))),
        };
        let mut stream = resp.bytes_stream();
        let mut got_any = false;
        let mut stream_err: Option<String> = None;
        while let Some(item) = stream.next().await {
            if tracker.control.is_cancel() {
                let _ = f.flush();
                drop(f);
                let _ = tracker.record(true);
                return Ok(TrackEnd::Cancelled);
            }
            if tracker.control.is_pause() {
                let _ = f.flush();
                drop(f);
                let _ = tracker.record(true);
                return Ok(TrackEnd::Paused);
            }
            match item {
                Ok(bytes) => {
                    if let Err(e) = f.write_all(&bytes) {
                        let disk = is_disk_full(&e);
                        drop(f);
                        let _ = tracker.record(true);
                        return Err(if disk { TrackError::DiskFull(format!("磁盘空间不足：{e}")) } else { TrackError::Io(format!("写入临时文件失败：{e}")) });
                    }
                    got_any = true;
                    if let Err(e) = tracker.record(false) {
                        return Err(TrackError::Fatal(e));
                    }
                }
                Err(e) => {
                    stream_err = Some(e.to_string());
                    break;
                }
            }
        }
        let _ = f.flush();
        drop(f);
        if let Err(e) = tracker.record(true) {
            return Err(TrackError::Fatal(e));
        }
        let now_len = file_len(dest);
        if now_len > total {
            let _ = fs::remove_file(dest);
            return Err(TrackError::RangeMismatch);
        }
        if now_len == total {
            return Ok(TrackEnd::Complete);
        }
        if let Some(err) = stream_err {
            if transient_retries < 3 {
                if let Err(e) = tracker.note_retry() { return Err(TrackError::Fatal(e)); }
                let wait = retry_delay(transient_retries);
                transient_retries += 1;
                if let Some(i) = wait_or_interrupt(&tracker.control, wait).await {
                    return Ok(if i.cancel { TrackEnd::Cancelled } else { TrackEnd::Paused });
                }
                continue;
            }
            return Err(TrackError::Transient(format!("读取媒体流中断：{err}")));
        }
        if !got_any && now_len == offset {
            if transient_retries < 3 {
                if let Err(e) = tracker.note_retry() { return Err(TrackError::Fatal(e)); }
                let wait = retry_delay(transient_retries);
                transient_retries += 1;
                if let Some(i) = wait_or_interrupt(&tracker.control, wait).await {
                    return Ok(if i.cancel { TrackEnd::Cancelled } else { TrackEnd::Paused });
                }
                continue;
            }
            return Err(TrackError::Transient("媒体服务器多次返回空数据".into()));
        }
        // A successful short chunk: request the next bounded range from disk length.
        transient_retries = 0;
    }
}

fn set_part_media_for_dash(
    state: &AppState, job_id: &str, part: &PartRecord, video: &DashTrack, audio: Option<&DashTrack>,
    video_path: &Path, audio_path: &Path, merged_path: &Path,
) -> Result<bool, String> {
    let same_identity = part.video_track_id == Some(video.id) && part.audio_track_id == audio.map(|a| a.id);
    if !same_identity {
        let _ = fs::remove_file(video_path);
        let _ = fs::remove_file(audio_path);
        let _ = fs::remove_file(merged_path);
    }
    let quality = quality_from_tracks(video, audio);
    let vcodec = codec_label(&video.codecs, false);
    let acodec = audio.map(|a| codec_label(&a.codecs, false)).unwrap_or_else(|| "无音轨".into());
    let conn = state.lock_db()?;
    if same_identity {
        conn.execute(
            "UPDATE parts SET error=NULL, media_quality=?4, media_width=?5, media_height=?6, video_codec=?7, audio_codec=?8, updated_at=?9 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
            params![job_id, part.bvid, part.cid, quality, video.width as i64, video.height as i64, vcodec, acodec, db::now_ts()],
        ).map_err(db_err)?;
    } else {
        conn.execute(
            "UPDATE parts SET error=NULL, video_track_id=?4, audio_track_id=?5, video_total_bytes=NULL, audio_total_bytes=NULL, total_bytes=0, received_bytes=0, sha256=NULL, file_size=NULL, media_quality=?6, media_width=?7, media_height=?8, video_codec=?9, audio_codec=?10, updated_at=?11 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
            params![
                job_id, part.bvid, part.cid, video.id, audio.map(|a| a.id), quality, video.width as i64,
                video.height as i64, vcodec, acodec, db::now_ts()
            ],
        ).map_err(db_err)?;
    }
    Ok(!same_identity)
}

fn set_track_totals(state: &AppState, job_id: &str, bvid: &str, cid: u64, v_total: Option<u64>, a_total: Option<u64>) -> Result<(), String> {
    let conn = state.lock_db()?;
    conn.execute(
        "UPDATE parts SET video_total_bytes=COALESCE(?4, video_total_bytes), audio_total_bytes=COALESCE(?5, audio_total_bytes), total_bytes=COALESCE(?4, video_total_bytes, 0) + COALESCE(?5, audio_total_bytes, 0), updated_at=?6 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
        params![job_id, bvid, cid, v_total.map(|x| x as i64), a_total.map(|x| x as i64), db::now_ts()],
    ).map_err(db_err)?;
    Ok(())
}

fn is_rel_taken(conn: &Connection, root: &Path, root_id: i64, bvid: &str, cid: u64, rel: &str) -> bool {
    if root.join(rel).exists() {
        return true;
    }
    let owner: Option<(String, i64)> = conn
        .query_row(
            "SELECT bvid,cid FROM files WHERE root_id=?1 AND rel_path=?2 COLLATE NOCASE LIMIT 1",
            params![root_id, rel],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    match owner {
        Some((ob, oc)) => !(ob == bvid && oc as u64 == cid),
        None => false,
    }
}

#[cfg(windows)]
fn move_no_replace(src: &Path, dest: &Path) -> std::io::Result<bool> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};
    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain(std::iter::once(0)).collect() };
    let s = wide(src);
    let d = wide(dest);
    let ok = unsafe { MoveFileExW(s.as_ptr(), d.as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if ok != 0 {
        Ok(true)
    } else {
        let e = std::io::Error::last_os_error();
        if matches!(e.raw_os_error(), Some(80 | 183)) || e.kind() == std::io::ErrorKind::AlreadyExists {
            Ok(false)
        } else {
            Err(e)
        }
    }
}

#[cfg(not(windows))]
fn move_no_replace(src: &Path, dest: &Path) -> std::io::Result<bool> {
    if dest.exists() {
        return Ok(false);
    }
    std::fs::rename(src, dest)?;
    Ok(true)
}

fn upsert_committed_file(conn: &Connection, job: &Job, part: &PartRecord, rel: &str, size: i64, sha: &str) -> Result<(), String> {
    let root_id = job.root_id.ok_or_else(|| "任务缺少根目录索引".to_string())?;
    conn.execute(
        "INSERT INTO files(root_id,bvid,cid,rel_path,size,sha256,media_quality,media_width,media_height,video_codec,audio_codec,duration,verified_at,video_fps,video_bitrate,audio_bitrate,source_kind)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)
         ON CONFLICT(root_id,bvid,cid) DO UPDATE SET rel_path=excluded.rel_path,size=excluded.size,sha256=excluded.sha256,media_quality=excluded.media_quality,media_width=excluded.media_width,media_height=excluded.media_height,video_codec=excluded.video_codec,audio_codec=excluded.audio_codec,duration=excluded.duration,verified_at=excluded.verified_at,video_fps=excluded.video_fps,video_bitrate=excluded.video_bitrate,audio_bitrate=excluded.audio_bitrate,source_kind=excluded.source_kind",
        params![
            root_id, part.bvid, part.cid, rel, size, sha, part.media_quality, part.media_width.map(|x| x as i64),
            part.media_height.map(|x| x as i64), part.video_codec, part.audio_codec, part.duration as i64, db::now_ts(),
            part.video_fps, part.video_bitrate, part.audio_bitrate, part.source_kind
        ],
    ).map_err(db_err)?;
    Ok(())
}

fn commit_temp_file(state: &AppState, job_id: &str, bvid: &str, cid: u64, temp_mp4: &Path) -> Result<(), String> {
    let size = fs::metadata(temp_mp4).map_err(|e| format!("无法读取待提交文件：{e}"))?.len();
    let sha = sha256_file(temp_mp4)?;
    let mut conn = state.lock_db()?;
    let job = db::get_job(&conn, job_id)?;
    let root = PathBuf::from(&job.root);
    let root_id = job.root_id.ok_or_else(|| "任务缺少根目录索引".to_string())?;
    let mut part = db::get_parts(&conn, job_id)?
        .into_iter()
        .find(|p| p.bvid == bvid && p.cid == cid)
        .ok_or_else(|| "分 P 记录不存在".to_string())?;
    let mut rel = part.target_rel_path.clone().filter(|s| !s.is_empty());
    for _ in 0..8 {
        let need_alloc = match rel.as_deref() {
            Some(r) => is_rel_taken(&conn, &root, root_id, bvid, cid, r),
            None => true,
        };
        if need_alloc {
            let new_rel = naming::allocate_rel_path(&root, part.pubdate, bvid, &part.title, part.p_index, part.part_count, |r| {
                is_rel_taken(&conn, &root, root_id, bvid, cid, r)
            })?;
            rel = Some(new_rel);
        }
        let rel_now = rel.clone().unwrap();
        let dest = root.join(&rel_now);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("无法创建视频保存目录：{e}"))?;
        }
        let tx = conn.transaction().map_err(db_err)?;
        tx.execute(
            "UPDATE parts SET target_rel_path=?4, sha256=?5, file_size=?6, status='verifying', error=NULL, updated_at=?7 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
            params![job_id, bvid, cid, rel_now, sha, size as i64, db::now_ts()],
        ).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        match move_no_replace(temp_mp4, &dest) {
            Ok(true) => {
                let now = db::now_ts();
                let tx = conn.transaction().map_err(db_err)?;
                part.target_rel_path = Some(rel_now.clone());
                part.sha256 = Some(sha.clone());
                part.file_size = Some(size as i64);
                upsert_committed_file(&tx, &job, &part, &rel_now, size as i64, &sha)?;
                tx.execute(
                    "UPDATE parts SET status='done', error=NULL, received_bytes=?4, total_bytes=?4, file_size=?4, updated_at=?5 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
                    params![job_id, bvid, cid, size as i64, now],
                ).map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                // Only files in this job's own temp dir can be cleaned here.
                let tmp = naming::job_temp_dir(&root, job_id);
                let _ = fs::remove_file(tmp.join(naming::track_file_name(bvid, cid, "video", "m4s")));
                let _ = fs::remove_file(tmp.join(naming::track_file_name(bvid, cid, "audio", "m4s")));
                let _ = fs::remove_file(temp_mp4);
                return Ok(());
            }
            Ok(false) => {
                rel = None;
                continue;
            }
            Err(e) => return Err(format!("无法以不覆盖方式提交最终文件：{e}")),
        }
    }
    Err("多次尝试仍无法找到可用的最终文件名，未覆盖任何已有文件".into())
}

/// Validate already completed/reused rows and recover a crash between rename
/// and the final database update. Runs at the start of every resume/retry.
fn revalidate_and_recover_parts(state: &AppState, job_id: &str) -> Result<(), String> {
    let mut changed = false;
    {
        let mut conn = state.lock_db()?;
        let job = db::get_job(&conn, job_id)?;
        let root = PathBuf::from(&job.root);
        let root_id = job.root_id;
        let parts = db::get_parts(&conn, job_id)?;
        for p in parts {
            let complete = match (p.target_rel_path.as_deref(), p.sha256.as_deref(), p.file_size) {
                (Some(rel), Some(sha), Some(size)) => {
                    let path = root.join(rel);
                    path.is_file() && fs::metadata(&path).map(|m| m.len() as i64 == size).unwrap_or(false)
                        && sha256_file(&path).map(|actual| actual == sha).unwrap_or(false)
                }
                _ => false,
            };
            if matches!(p.status.as_str(), "done" | "reused") {
                if !complete {
                    if let Some(rid) = root_id {
                        conn.execute("DELETE FROM files WHERE root_id=?1 AND bvid=?2 AND cid=?3", params![rid, p.bvid, p.cid]).map_err(db_err)?;
                    }
                    conn.execute(
                        "UPDATE parts SET status='pending', error=NULL, target_rel_path=NULL, sha256=NULL, file_size=NULL, received_bytes=0, total_bytes=0, video_total_bytes=NULL, audio_total_bytes=NULL, updated_at=?4 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
                        params![job_id, p.bvid, p.cid, db::now_ts()],
                    ).map_err(db_err)?;
                    changed = true;
                }
            } else if complete && matches!(p.status.as_str(), "pending" | "paused" | "downloading" | "verifying") {
                // Rename succeeded before a crash: digest still matches the pre-rename record.
                if let Some(rid) = root_id {
                    let rel = p.target_rel_path.clone().unwrap();
                    let sha = p.sha256.clone().unwrap();
                    let size = p.file_size.unwrap();
                    let tx = conn.transaction().map_err(db_err)?;
                    let mut p2 = p.clone();
                    p2.target_rel_path = Some(rel.clone());
                    upsert_committed_file(&tx, &job, &p2, &rel, size, &sha)?;
                    tx.execute(
                        "UPDATE parts SET status='reused', error=NULL, received_bytes=?4, total_bytes=?4, updated_at=?5 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
                        params![job_id, p.bvid, p.cid, size, db::now_ts()],
                    ).map_err(db_err)?;
                    tx.commit().map_err(db_err)?;
                    let _ = rid;
                    changed = true;
                }
            }
        }
    }
    if changed {
        state.broadcast(job_id)?;
    }
    Ok(())
}

/// Re-validate/plan every part before a preview job starts. Existing verified
/// files in the same root (from a month or full-year job) are reused by BVID+CID.
pub fn plan_initial_paths(state: &AppState, job_id: &str) -> Result<(), String> {
    let conn = state.lock_db()?;
    let job = db::get_job(&conn, job_id)?;
    let root = PathBuf::from(&job.root);
    let root_id = job.root_id.ok_or_else(|| "任务缺少根目录索引".to_string())?;
    let mut parts = db::get_parts(&conn, job_id)?;
    let mut kept: HashSet<String> = HashSet::new();
    let target_label = quality_target_label(job.min_quality);
    // Pass 1: validate mappings and existing completed files.
    for p in parts.iter_mut() {
        p.target_quality = Some(target_label.clone());
        p.upgrade_candidate = false;
        p.upgrade_old_json = None;
        p.upgrade_backup_path = None;
        p.upgrade_result = None;
        let mut accepted_reuse = false;
        let mut upgrade_candidate = false;
        let mapping = load_existing_file(&conn, root_id, &p.bvid, p.cid)?;
        if let Some(old) = mapping {
            let path = root.join(&old.rel_path);
            let ok = path.is_file()
                && fs::metadata(&path).map(|m| m.len() as i64 == old.size).unwrap_or(false)
                && sha256_file(&path).map(|actual| actual == old.sha256).unwrap_or(false);
            if ok {
                kept.insert(old.rel_path.to_lowercase());
                if job.upgrade_existing {
                    // Keep the files row and the on-disk original intact. The
                    // pipeline downloads into a new non-conflicting path and
                    // only switches the index after the new file validates.
                    upgrade_candidate = true;
                    p.upgrade_candidate = true;
                    p.upgrade_old_json = Some(
                        serde_json::to_string(&UpgradeOldSpec::from_existing(&old))
                            .map_err(|e| format!("无法记录旧画质规格：{e}"))?,
                    );
                    p.status = "pending".into();
                    p.target_rel_path = None;
                    p.sha256 = None;
                    p.file_size = None;
                    p.total_bytes = 0;
                    p.received_bytes = 0;
                    p.media_quality = None;
                    p.media_width = None;
                    p.media_height = None;
                    p.video_codec = None;
                    p.audio_codec = None;
                    p.video_fps = None;
                    p.video_bitrate = None;
                    p.audio_bitrate = None;
                    p.source_kind = None;
                    p.quality_note = Some("已检测到旧版；将比较当前可用画质".into());
                    p.upgrade_result = Some("待检查".into());
                    p.video_track_id = None;
                    p.audio_track_id = None;
                    p.video_total_bytes = None;
                    p.audio_total_bytes = None;
                    p.error = None;
                    p.retry_count = 0;
                } else {
                    accepted_reuse = true;
                    p.status = if p.status == "done" { "done".into() } else { "reused".into() };
                    p.target_rel_path = Some(old.rel_path.clone());
                    p.sha256 = Some(old.sha256.clone());
                    p.file_size = Some(old.size);
                    p.total_bytes = old.size;
                    p.received_bytes = old.size;
                    p.media_quality = old.quality.clone();
                    p.media_width = old.width;
                    p.media_height = old.height;
                    p.video_codec = old.video_codec.clone();
                    p.audio_codec = old.audio_codec.clone();
                    p.video_fps = old.video_fps;
                    p.video_bitrate = old.video_bitrate;
                    p.audio_bitrate = old.audio_bitrate;
                    p.source_kind = Some("reused".into());
                    p.quality_note = Some("复用已有文件，未重新取流".into());
                    p.upgrade_result = Some("未开启升级，直接复用".into());
                    p.video_track_id = None;
                    p.audio_track_id = None;
                    p.video_total_bytes = None;
                    p.audio_total_bytes = None;
                    p.error = None;
                    p.retry_count = 0;
                }
            } else {
                conn.execute("DELETE FROM files WHERE root_id=?1 AND bvid=?2 AND cid=?3", params![root_id, p.bvid, p.cid]).map_err(db_err)?;
            }
        }
        if !accepted_reuse && !upgrade_candidate {
            p.status = "pending".into();
            p.target_rel_path = None;
            p.sha256 = None;
            p.file_size = None;
            p.total_bytes = 0;
            p.received_bytes = 0;
            p.retry_count = 0;
            p.error = None;
            p.media_quality = None;
            p.media_width = None;
            p.media_height = None;
            p.video_codec = None;
            p.audio_codec = None;
            p.video_fps = None;
            p.video_bitrate = None;
            p.audio_bitrate = None;
            p.source_kind = None;
            p.quality_note = None;
            p.upgrade_result = None;
            p.video_track_id = None;
            p.audio_track_id = None;
            p.video_total_bytes = None;
            p.audio_total_bytes = None;
            let _ = remove_partial_files(&root, job_id, &p.bvid, p.cid);
        }
    }
    // Pass 2: allocate paths for pending parts in stable (pubdate, BVID, P) order.
    for p in parts.iter_mut() {
        if p.target_rel_path.is_some() {
            // persist refreshed metadata/reuse status
            persist_planned_part(&conn, p)?;
            continue;
        }
        let rel = naming::allocate_rel_path(&root, p.pubdate, &p.bvid, &p.title, p.p_index, p.part_count, |r| {
            kept.contains(&r.to_lowercase()) || is_rel_taken(&conn, &root, root_id, &p.bvid, p.cid, r)
        })?;
        kept.insert(rel.to_lowercase());
        p.target_rel_path = Some(rel);
        persist_planned_part(&conn, p)?;
    }
    Ok(())
}

fn persist_planned_part(conn: &Connection, p: &PartRecord) -> Result<(), String> {
    conn.execute(
        "UPDATE parts SET status=?4, error=?5, retry_count=?6, received_bytes=?7, total_bytes=?8, target_rel_path=?9, media_quality=?10, media_width=?11, media_height=?12, video_codec=?13, audio_codec=?14, file_size=?15, sha256=?16, video_track_id=?17, audio_track_id=?18, video_total_bytes=?19, audio_total_bytes=?20, target_quality=?21, source_kind=?22, quality_note=?23, upgrade_result=?24, video_fps=?25, video_bitrate=?26, audio_bitrate=?27, upgrade_candidate=?28, upgrade_old_json=?29, upgrade_backup_path=?30, updated_at=?31 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
        params![
            p.job_id, p.bvid, p.cid, p.status, p.error, p.retry_count, p.received_bytes, p.total_bytes,
            p.target_rel_path, p.media_quality, p.media_width.map(|x| x as i64), p.media_height.map(|x| x as i64),
            p.video_codec, p.audio_codec, p.file_size, p.sha256, p.video_track_id, p.audio_track_id,
            p.video_total_bytes, p.audio_total_bytes,
            p.target_quality, p.source_kind, p.quality_note, p.upgrade_result, p.video_fps, p.video_bitrate,
            p.audio_bitrate, p.upgrade_candidate as i64, p.upgrade_old_json, p.upgrade_backup_path, db::now_ts()
        ],
    ).map_err(db_err)?;
    Ok(())
}

fn remove_partial_files(root: &Path, job_id: &str, bvid: &str, cid: u64) -> Result<(), String> {
    let tmp = naming::job_temp_dir(root, job_id);
    let _ = fs::remove_file(tmp.join(naming::track_file_name(bvid, cid, "video", "m4s")));
    let _ = fs::remove_file(tmp.join(naming::track_file_name(bvid, cid, "audio", "m4s")));
    let _ = fs::remove_file(tmp.join(naming::track_file_name(bvid, cid, "merged", "mp4")));
    Ok(())
}

fn choose_manifest_path(conn: &Connection, root: &Path, base: &str) -> PathBuf {
    let stem = base.strip_suffix(".xlsx").unwrap_or(base);
    for n in 1..10000u32 {
        let name = if n == 1 { base.to_string() } else { format!("{stem}_{n}.xlsx") };
        let p = root.join(&name);
        let in_db: bool = conn
            .query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE manifest_path=?1 COLLATE NOCASE)", params![p.to_string_lossy().to_string()], |r| r.get(0))
            .unwrap_or(false);
        if !p.exists() && !in_db {
            return p;
        }
    }
    root.join(format!("{stem}_{}.xlsx", uuid::Uuid::new_v4()))
}

/// Write (or atomically replace) the manifest from the current database state.
/// Sets manifest_pending on failure. Never changes the job's terminal state.
fn flush_manifest_file(state: &AppState, job_id: &str) -> Result<(), String> {
    let snapshot = {
        let conn = state.lock_db()?;
        db::snapshot_with_speed(&conn, job_id, 0)?
    };
    let path_str = snapshot.job.manifest_path.clone().ok_or_else(|| "任务尚未生成清单路径".to_string())?;
    let path = PathBuf::from(&path_str);
    let write_res = workbook::write_workbook(&path, &snapshot);
    let conn = state.lock_db()?;
    match write_res {
        Ok(()) => {
            conn.execute(
                "UPDATE jobs SET manifest_version=manifest_version+1, manifest_pending=0, updated_at=?2 WHERE job_id=?1",
                params![job_id, db::now_ts()],
            ).map_err(db_err)?;
            Ok(())
        }
        Err(e) => {
            conn.execute(
                "UPDATE jobs SET manifest_pending=1, updated_at=?2 WHERE job_id=?1",
                params![job_id, db::now_ts()],
            ).map_err(db_err)?;
            Err(e)
        }
    }
}

fn terminal_state_from_conn(conn: &Connection, job_id: &str) -> Result<(String, Option<String>, bool), String> {
    let parts = db::get_parts(conn, job_id)?;
    let parse_errors: i64 = conn
        .query_row("SELECT COUNT(*) FROM videos WHERE job_id=?1 AND parse_error IS NOT NULL", params![job_id], |r| r.get(0))
        .map_err(db_err)?;
    let total = parts.len() as u32;
    let done = parts.iter().filter(|p| p.status == "done").count() as u32;
    let reused = parts.iter().filter(|p| p.status == "reused").count() as u32;
    let failed = parts.iter().filter(|p| p.status == "failed").count() as u32;
    let restricted = parts.iter().filter(|p| p.status == "restricted").count() as u32;
    let cancelled = parts.iter().filter(|p| p.status == "cancelled").count() as u32;
    let nonterminal = parts.iter().filter(|p| matches!(p.status.as_str(), "pending" | "downloading" | "verifying" | "paused")).count() as u32;
    let success = done + reused;
    let all_success = success == total && parse_errors == 0;
    if all_success && nonterminal == 0 {
        let job = db::get_job(conn, job_id)?;
        if job.min_quality > 0 {
            let below = parts
                .iter()
                .filter(|p| matches!(p.status.as_str(), "done" | "reused") && !db::part_meets_min_quality(p, job.min_quality))
                .count();
            if below > 0 {
                return Ok((
                    "below_target".into(),
                    Some(format!(
                        "{below} 个文件未达画质下限（至少 {}P）。可开启“检查并升级已有视频”或改回“最高可用”后重新扫描。",
                        job.min_quality
                    )),
                    true,
                ));
            }
        }
        return Ok(("completed".into(), None, true));
    }
    let first_err = parts.iter().find_map(|p| p.error.clone());
    if success > 0 {
        let msg = if parse_errors > 0 {
            Some(format!("{parse_errors} 条投稿未能核实分 P，无法视为全部完成，请重新扫描"))
        } else {
            first_err
        };
        return Ok(("partial".into(), msg, false));
    }
    if parse_errors > 0 && total == success {
        return Ok(("partial".into(), Some(format!("{parse_errors} 条投稿未能核实分 P，请重新扫描")), false));
    }
    if failed > 0 && restricted == 0 {
        return Ok(("failed".into(), first_err.or_else(|| Some("下载失败".into())), false));
    }
    if restricted > 0 && failed == 0 {
        return Ok(("restricted".into(), first_err.or_else(|| Some("来源受限".into())), false));
    }
    if cancelled > 0 && failed == 0 && restricted == 0 {
        return Ok(("cancelled".into(), None, false));
    }
    if nonterminal > 0 {
        return Ok(("paused".into(), Some("队列中仍有未完成的文件".into()), false));
    }
    if failed > 0 || restricted > 0 {
        return Ok(("partial".into(), first_err, false));
    }
    Ok(("failed".into(), Some("下载未完成".into()), false))
}

fn cleanup_job_temp(root: &Path, job_id: &str) {
    let tmp = naming::job_temp_dir(root, job_id);
    if tmp.is_dir() {
        let _ = fs::remove_dir_all(&tmp);
    }
    let parent = naming::temp_root(root);
    if parent.is_dir() && fs::read_dir(&parent).map(|mut i| i.next().is_none()).unwrap_or(false) {
        let _ = fs::remove_dir(&parent);
    }
}

fn finalize_job(state: &AppState, job_id: &str, reason: EndReason) {
    let job = match load_job(state, job_id) {
        Ok(j) => j,
        Err(_) => return,
    };
    let root = PathBuf::from(&job.root);
    match reason {
        EndReason::Paused => {
            if let Ok(conn) = state.lock_db() {
                let _ = conn.execute(
                    "UPDATE parts SET status='paused', updated_at=?2 WHERE job_id=?1 AND status IN ('downloading','verifying')",
                    params![job_id, db::now_ts()],
                );
                let _ = conn.execute("UPDATE jobs SET state='paused', updated_at=?2 WHERE job_id=?1", params![job_id, db::now_ts()]);
            }
            let _ = flush_manifest_file(state, job_id);
            state.broadcast(job_id).ok();
        }
        EndReason::PausedWithMessage(msg) => {
            if let Ok(conn) = state.lock_db() {
                let _ = conn.execute(
                    "UPDATE parts SET status='paused', updated_at=?2 WHERE job_id=?1 AND status IN ('downloading','verifying')",
                    params![job_id, db::now_ts()],
                );
                let _ = conn.execute(
                    "UPDATE jobs SET state='paused', last_error=?2, updated_at=?3 WHERE job_id=?1",
                    params![job_id, msg, db::now_ts()],
                );
            }
            let _ = flush_manifest_file(state, job_id);
            state.broadcast(job_id).ok();
        }
        EndReason::Fatal(msg) => {
            if let Ok(conn) = state.lock_db() {
                let _ = conn.execute(
                    "UPDATE parts SET status='paused', updated_at=?2 WHERE job_id=?1 AND status IN ('downloading','verifying')",
                    params![job_id, db::now_ts()],
                );
                let _ = conn.execute(
                    "UPDATE jobs SET state='paused', last_error=?2, updated_at=?3 WHERE job_id=?1",
                    params![job_id, format!("任务中断：{msg}"), db::now_ts()],
                );
            }
            let _ = flush_manifest_file(state, job_id);
            state.broadcast(job_id).ok();
        }
        EndReason::Cancelled => {
            if let Ok(conn) = state.lock_db() {
                let _ = conn.execute(
                    "UPDATE parts SET status='cancelled', error=NULL, updated_at=?2 WHERE job_id=?1 AND status IN ('pending','paused','downloading','verifying')",
                    params![job_id, db::now_ts()],
                );
                let _ = conn.execute(
                    "UPDATE jobs SET state='cancelled', last_error=NULL, updated_at=?2 WHERE job_id=?1",
                    params![job_id, db::now_ts()],
                );
            }
            cleanup_job_temp(&root, job_id);
            let _ = flush_manifest_file(state, job_id);
            state.broadcast(job_id).ok();
        }
        EndReason::Completed => {
            let manifest_ok;
            let terminal_state: (String, Option<String>, bool);
            let mut nonterminal = 0i64;
            {
                let conn = match state.lock_db() { Ok(c) => c, Err(_) => return };
                nonterminal = conn
                    .query_row("SELECT COUNT(*) FROM parts WHERE job_id=?1 AND status IN ('pending','downloading','verifying','paused')", params![job_id], |r| r.get(0))
                    .unwrap_or(0);
                terminal_state = if nonterminal > 0 {
                    ("paused".into(), Some("队列提前结束，还有文件未完成".into()), false)
                } else {
                    match terminal_state_from_conn(&conn, job_id) {
                        Ok(v) => v,
                        Err(e) => (String::new(), Some(e), false),
                    }
                };
            }
            if nonterminal > 0 || terminal_state.0.is_empty() {
                let err = terminal_state.1.unwrap_or_else(|| "队列提前结束，还有文件未完成".into());
                if let Ok(conn) = state.lock_db() {
                    let _ = conn.execute(
                        "UPDATE parts SET status='paused', updated_at=?2 WHERE job_id=?1 AND status IN ('downloading','verifying')",
                        params![job_id, db::now_ts()],
                    );
                    let _ = conn.execute(
                        "UPDATE jobs SET state='paused', last_error=?2, updated_at=?3 WHERE job_id=?1",
                        params![job_id, format!("任务中断：{err}"), db::now_ts()],
                    );
                }
                let _ = flush_manifest_file(state, job_id);
                state.broadcast(job_id).ok();
                return;
            }
            manifest_ok = flush_manifest_file(state, job_id).is_ok();
            let mut final_state = terminal_state.0.clone();
            let mut last_error = terminal_state.1.clone();
            if terminal_state.2 {
                if manifest_ok {
                    final_state = if terminal_state.0 == "below_target" { "below_target".into() } else { "completed".into() };
                    if final_state == "completed" {
                        last_error = None;
                    }
                } else {
                    final_state = "manifest_pending".into();
                    let _ = last_error;
                    last_error = Some("文件已逐个校验，但 Excel 清单被占用或无法替换，清单待更新。关闭占用程序后重试更新清单。".into());
                }
            }
            if manifest_ok && terminal_state.2 {
                cleanup_job_temp(&root, job_id);
            }
            if let Ok(conn) = state.lock_db() {
                let pending_flag: i64 = conn
                    .query_row("SELECT manifest_pending FROM jobs WHERE job_id=?1", params![job_id], |r| r.get(0))
                    .unwrap_or(0);
                let _ = conn.execute(
                    "UPDATE jobs SET state=?2, last_error=?3, manifest_pending=?4, updated_at=?5 WHERE job_id=?1",
                    params![job_id, final_state, last_error, pending_flag, db::now_ts()],
                );
            }
            state.broadcast(job_id).ok();
        }
    }
}

async fn run_pipeline(state: &AppState, job_id: &str, control: &Arc<JobControl>) -> Result<EndReason, String> {
    let job = load_job(state, job_id)?;
    let root = PathBuf::from(&job.root);
    let temp_dir = naming::job_temp_dir(&root, job_id);
    fs::create_dir_all(&temp_dir).map_err(|e| format!("无法创建任务临时目录：{e}"))?;
    revalidate_and_recover_parts(state, job_id)?;
    state.broadcast(job_id)?;
    let http = media_client()?;
    let mut last_flush = Instant::now();
    loop {
        if control.is_cancel() { return Ok(EndReason::Cancelled); }
        if control.is_pause() { return Ok(EndReason::Paused); }
        let next = {
            let conn = state.lock_db()?;
            db::get_parts(&conn, job_id)?
                .into_iter()
                .find(|p| matches!(p.status.as_str(), "pending" | "paused" | "downloading" | "verifying"))
        };
        let Some(part) = next else { return Ok(EndReason::Completed); };
        let outcome = process_part(state, &job, &part, control.clone(), &temp_dir, &http).await?;
        match outcome {
            PartOutcome::Continue => {}
            PartOutcome::Pause => return Ok(EndReason::Paused),
            PartOutcome::Cancel => return Ok(EndReason::Cancelled),
            PartOutcome::RiskPause(msg) => return Ok(EndReason::PausedWithMessage(msg)),
            PartOutcome::DiskPause(msg) => return Ok(EndReason::PausedWithMessage(msg)),
        }
        if last_flush.elapsed() >= Duration::from_secs(3) {
            let _ = flush_manifest_file(state, job_id);
            state.broadcast(job_id).ok();
            last_flush = Instant::now();
        }
    }
}

async fn run_job(state: AppState, job_id: String, control: Arc<JobControl>) {
    let outcome = run_pipeline(&state, &job_id, &control).await;
    let reason = match outcome {
        Ok(r) => r,
        Err(e) => {
            if control.is_cancel() {
                EndReason::Cancelled
            } else if control.is_pause() {
                EndReason::Paused
            } else {
                EndReason::Fatal(e)
            }
        }
    };
    finalize_job(&state, &job_id, reason);
    state.clear_speed(&job_id);
    state.clear_active(&job_id);
    state.broadcast(&job_id).ok();
}

async fn resolve_play_with_retry(
    state: &AppState, job_id: &str, bvid: &str, cid: u64, control: &JobControl,
) -> Result<Result<PlayInfo, PartOutcome>, String> {
    let mut retry = 0usize;
    loop {
        if control.is_cancel() { return Ok(Err(PartOutcome::Cancel)); }
        if control.is_pause() { return Ok(Err(PartOutcome::Pause)); }
        match state.inner.bili.playurl(bvid, cid).await {
            Ok(play) => return Ok(Ok(play)),
            Err(e) if e.is_risk() => {
                set_part_status(state, job_id, bvid, cid, "paused", Some("请求受限，等待继续"))?;
                state.broadcast(job_id)?;
                return Ok(Err(PartOutcome::RiskPause(e.user_message())));
            }
            Err(e) if e.is_transient() && retry < 3 => {
                inc_retry_only(state, job_id, bvid, cid)?;
                let wait = retry_delay(retry);
                retry += 1;
                if let Some(i) = wait_or_interrupt(control, wait).await {
                    set_part_status(state, job_id, bvid, cid, "paused", None)?;
                    state.broadcast(job_id)?;
                    return Ok(Err(if i.cancel { PartOutcome::Cancel } else { PartOutcome::Pause }));
                }
            }
            Err(e) => {
                let status = if matches!(e.kind, ErrorKind::Api) { "restricted" } else { "failed" };
                terminal_part(state, job_id, bvid, cid, status, &e.user_message())?;
                return Ok(Err(PartOutcome::Continue));
            }
        }
    }
}

async fn process_part(
    state: &AppState, job: &Job, part: &PartRecord, control: Arc<JobControl>, temp_dir: &Path,
    http: &reqwest::Client,
) -> Result<PartOutcome, String> {
    let job_id = &job.job_id;
    let bvid = part.bvid.clone();
    let cid = part.cid;
    if let Some(o) = check_ctrl(&control) { return Ok(o); }
    let root = PathBuf::from(&job.root);
    let video_path = temp_dir.join(naming::track_file_name(&bvid, cid, "video", "m4s"));
    let audio_path = temp_dir.join(naming::track_file_name(&bvid, cid, "audio", "m4s"));
    let merged_path = temp_dir.join(naming::track_file_name(&bvid, cid, "merged", "mp4"));
    let referer = format!("https://www.bilibili.com/video/{bvid}/");
    let tools = state.inner.tools.clone().map_err(|e| e.to_string())?;
    let upgrade_old: Option<UpgradeOldSpec> = if part.upgrade_candidate {
        match part.upgrade_old_json.as_deref().map(serde_json::from_str::<UpgradeOldSpec>) {
            Some(Ok(old)) => Some(old),
            _ => {
                terminal_part(state, job_id, &bvid, cid, "failed", "旧版画质记录损坏，未修改旧文件")?;
                return Ok(PartOutcome::Continue);
            }
        }
    } else {
        None
    };

    // Crash recovery: the pre-rename digest is already stored in parts.
    if upgrade_old.is_none() {
        if let (Some(rel), Some(sha), Some(size)) = (part.target_rel_path.as_deref(), part.sha256.as_deref(), part.file_size) {
            let dest = root.join(rel);
            if dest.is_file() && fs::metadata(&dest).map(|m| m.len() as i64 == size).unwrap_or(false)
                && sha256_file(&dest).map(|s| s == sha).unwrap_or(false)
            {
                {
                    let mut conn = state.lock_db()?;
                    let tx = conn.transaction().map_err(db_err)?;
                    upsert_committed_file(&tx, job, part, rel, size, sha)?;
                    tx.execute(
                        "UPDATE parts SET status='reused', error=NULL, received_bytes=?4, total_bytes=?4, updated_at=?5 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
                        params![job_id, bvid, cid, size, db::now_ts()],
                    ).map_err(db_err)?;
                    tx.commit().map_err(db_err)?;
                }
                state.broadcast(job_id)?;
                return Ok(PartOutcome::Continue);
            }
        }
    }

    set_part_status(state, job_id, &bvid, cid, "downloading", None)?;
    state.broadcast(job_id)?;

    // A merged temp MP4 from a pause during verification can be committed
    // directly. For a progressive HTML5 download the same path is also the
    // in-progress target, so only treat it as ready once its length reaches
    // the recorded media total; otherwise it is a partial download to resume.
    let progressive_existing = part.video_track_id.map(is_progressive_track_id).unwrap_or(false);
    let progressive_complete = !progressive_existing
        || (part.video_total_bytes.unwrap_or(0) > 0
            && fs::metadata(&merged_path).map(|m| m.len() as i64 == part.video_total_bytes.unwrap_or(0)).unwrap_or(false));
    if merged_path.is_file() && progressive_complete {
        let mp = merged_path.clone();
        let tools2 = tools.clone();
        let probe = match tokio::task::spawn_blocking(move || ffmpeg::probe_file(&tools2, &mp)).await {
            Ok(Ok(p)) => p,
            _ => { let _ = fs::remove_file(&merged_path); MediaProbe::default() }
        };
        let expected_audio = if progressive_existing {
            None
        } else {
            Some(part.audio_track_id.is_some())
        };
        let expected_dur = if part.duration > 0 { part.duration as f64 } else { 0.0 };
        if probe.video_streams > 0 && validate_probe(&probe, expected_audio, expected_dur).is_ok() {
            if let Some(o) = check_ctrl(&control) { return Ok(o); }
            record_probe_specs(state, job_id, &bvid, cid, &probe, job.min_quality)?;
            let cur = get_part(state, job_id, &bvid, cid)?;
            let outcome = finalize_validated_temp(state, job, &cur, &merged_path, upgrade_old.as_ref()).await?;
            return Ok(outcome);
        }
        let _ = fs::remove_file(&merged_path);
    }

    let mut already_expired = 0usize;
    'resolve: loop {
        if let Some(o) = check_ctrl(&control) { return Ok(o); }
        let play = match resolve_play_with_retry(state, job_id, &bvid, cid, &control).await? {
            Ok(p) => p,
            Err(o) => {
                if matches!(o, PartOutcome::Pause) { set_part_status(state, job_id, &bvid, cid, "paused", None)?; state.broadcast(job_id)?; }
                return Ok(o);
            }
        };
        let selected = match choose_media(&play) {
            Ok(s) => s,
            Err(reason) => {
                terminal_part(state, job_id, &bvid, cid, "failed", &reason)?;
                return Ok(PartOutcome::Continue);
            }
        };
        annotate_candidate(state, job_id, &bvid, cid, &play)?;
        match selected {
            SelectedMedia::Dash { video, audio, duration_ms } => {
                let fresh_part = get_part(state, job_id, &bvid, cid)?;
                let changed = set_part_media_for_dash(state, job_id, &fresh_part, &video, audio.as_ref(), &video_path, &audio_path, &merged_path)?;
                let _ = changed;
                state.broadcast(job_id)?;
                let cur = get_part(state, job_id, &bvid, cid)?;
                let v_urls = track_urls(&video);
                let a_urls = audio.as_ref().map(track_urls);
                let v_total = match cur.video_total_bytes {
                    Some(t) if t > 0 => t as u64,
                    _ => match probe_track_total(http, &v_urls, &referer, &control).await {
                        Ok(t) => { set_track_totals(state, job_id, &bvid, cid, Some(t), None)?; t }
                        Err(TrackError::Expired) if already_expired == 0 => { already_expired += 1; inc_retry_only(state, job_id, &bvid, cid)?; continue 'resolve; }
                        Err(TrackError::Expired) => { terminal_part(state, job_id, &bvid, cid, "failed", "媒体地址重新解析后仍被拒绝（HTTP 403）")?; return Ok(PartOutcome::Continue); }
                        Err(TrackError::Risk(m)) => { set_part_status(state, job_id, &bvid, cid, "paused", Some("媒体请求受限，等待继续"))?; state.broadcast(job_id)?; return Ok(PartOutcome::RiskPause(m)); }
                        Err(TrackError::Transient(m)) => { terminal_part(state, job_id, &bvid, cid, "failed", &m)?; return Ok(PartOutcome::Continue); }
                        Err(e) => { terminal_part(state, job_id, &bvid, cid, "failed", &format!("无法读取视频流大小：{e:?}"))?; return Ok(PartOutcome::Continue); }
                    }
                };
                let a_total: u64 = if let (Some(a), Some(urls)) = (audio.as_ref(), a_urls.as_ref()) {
                    match cur.audio_total_bytes {
                        Some(t) if t > 0 => t as u64,
                        _ => match probe_track_total(http, urls, &referer, &control).await {
                            Ok(t) => { set_track_totals(state, job_id, &bvid, cid, None, Some(t))?; t }
                            Err(TrackError::Expired) if already_expired == 0 => { already_expired += 1; inc_retry_only(state, job_id, &bvid, cid)?; continue 'resolve; }
                            Err(TrackError::Expired) => { terminal_part(state, job_id, &bvid, cid, "failed", "音轨地址重新解析后仍被拒绝（HTTP 403）")?; return Ok(PartOutcome::Continue); }
                            Err(TrackError::Risk(m)) => { set_part_status(state, job_id, &bvid, cid, "paused", Some("媒体请求受限，等待继续"))?; state.broadcast(job_id)?; return Ok(PartOutcome::RiskPause(m)); }
                            Err(TrackError::Transient(m)) => { terminal_part(state, job_id, &bvid, cid, "failed", &m)?; return Ok(PartOutcome::Continue); }
                            Err(e) => { terminal_part(state, job_id, &bvid, cid, "failed", &format!("无法读取音轨大小：{e:?}"))?; return Ok(PartOutcome::Continue); }
                        }
                    }
                } else { 0 };
                set_track_totals(state, job_id, &bvid, cid, Some(v_total), Some(a_total))?;
                let already = file_len_capped(&video_path, v_total) + file_len_capped(&audio_path, a_total);
                let remaining = (v_total + a_total).saturating_sub(already);
                let free = fs2::available_space(temp_dir).unwrap_or(u64::MAX);
                if free < remaining.saturating_add(SAFE_FREE_BYTES) {
                    set_part_status(state, job_id, &bvid, cid, "paused", Some("等待磁盘空间"))?;
                    state.broadcast(job_id)?;
                    return Ok(PartOutcome::DiskPause(format!("磁盘可用空间不足：至少还需要 {} 字节（已预留安全余量）。请释放空间后继续下载。", remaining + SAFE_FREE_BYTES)));
                }
                let mut tracker = ProgressTracker::new(
                    state.clone(), job_id, &bvid, cid, video_path.clone(), audio_path.clone(), v_total, a_total, control.clone(),
                );
                tracker.record(true)?;
                match download_track(state, http, &v_urls, &video_path, v_total, &referer, &mut tracker).await {
                    Ok(TrackEnd::Complete) => {}
                    Ok(TrackEnd::Paused) => { set_part_status(state, job_id, &bvid, cid, "paused", None)?; state.broadcast(job_id)?; return Ok(PartOutcome::Pause); }
                    Ok(TrackEnd::Cancelled) => return Ok(PartOutcome::Cancel),
                    Err(TrackError::Risk(m)) => { set_part_status(state, job_id, &bvid, cid, "paused", Some("媒体请求受限，等待继续"))?; state.broadcast(job_id)?; return Ok(PartOutcome::RiskPause(m)); }
                    Err(TrackError::DiskFull(m)) => { set_part_status(state, job_id, &bvid, cid, "paused", Some("等待磁盘空间"))?; state.broadcast(job_id)?; return Ok(PartOutcome::DiskPause(m)); }
                    Err(TrackError::Expired) if already_expired == 0 => { already_expired += 1; inc_retry_only(state, job_id, &bvid, cid)?; continue 'resolve; }
                    Err(TrackError::RangeMismatch) if already_expired == 0 => {
                        already_expired += 1;
                        let _ = fs::remove_file(&video_path); let _ = fs::remove_file(&audio_path); let _ = fs::remove_file(&merged_path);
                        let conn = state.lock_db()?;
                        conn.execute("UPDATE parts SET video_track_id=NULL, audio_track_id=NULL, video_total_bytes=NULL, audio_total_bytes=NULL, total_bytes=0, received_bytes=0, updated_at=?4 WHERE job_id=?1 AND bvid=?2 AND cid=?3", params![job_id, bvid, cid, db::now_ts()]).map_err(db_err)?;
                        drop(conn);
                        continue 'resolve;
                    }
                    Err(e) => {
                        let (status, reason) = match e {
                            TrackError::Expired => ("failed", "媒体地址重新解析后仍被拒绝（HTTP 403）".to_string()),
                            TrackError::RangeMismatch => ("failed", "媒体服务器返回了不一致的分段范围".to_string()),
                            TrackError::Transient(m) => ("failed", m),
                            TrackError::Io(m) => ("failed", m),
                            TrackError::Fatal(m) => return Err(m),
                            TrackError::Risk(m) => ("failed", m),
                            TrackError::DiskFull(m) => ("failed", m),
                        };
                        terminal_part(state, job_id, &bvid, cid, status, &reason)?;
                        return Ok(PartOutcome::Continue);
                    }
                }
                if let (Some(a), Some(urls)) = (audio.as_ref(), a_urls.as_ref()) {
                    let _ = a;
                    match download_track(state, http, urls, &audio_path, a_total, &referer, &mut tracker).await {
                        Ok(TrackEnd::Complete) => {}
                        Ok(TrackEnd::Paused) => { set_part_status(state, job_id, &bvid, cid, "paused", None)?; state.broadcast(job_id)?; return Ok(PartOutcome::Pause); }
                        Ok(TrackEnd::Cancelled) => return Ok(PartOutcome::Cancel),
                        Err(TrackError::Risk(m)) => { set_part_status(state, job_id, &bvid, cid, "paused", Some("媒体请求受限，等待继续"))?; state.broadcast(job_id)?; return Ok(PartOutcome::RiskPause(m)); }
                        Err(TrackError::DiskFull(m)) => { set_part_status(state, job_id, &bvid, cid, "paused", Some("等待磁盘空间"))?; state.broadcast(job_id)?; return Ok(PartOutcome::DiskPause(m)); }
                        Err(TrackError::Expired) if already_expired == 0 => { already_expired += 1; inc_retry_only(state, job_id, &bvid, cid)?; continue 'resolve; }
                        Err(TrackError::RangeMismatch) if already_expired == 0 => {
                            already_expired += 1;
                            let _ = fs::remove_file(&video_path); let _ = fs::remove_file(&audio_path); let _ = fs::remove_file(&merged_path);
                            let conn = state.lock_db()?;
                            conn.execute("UPDATE parts SET video_track_id=NULL, audio_track_id=NULL, video_total_bytes=NULL, audio_total_bytes=NULL, total_bytes=0, received_bytes=0, updated_at=?4 WHERE job_id=?1 AND bvid=?2 AND cid=?3", params![job_id, bvid, cid, db::now_ts()]).map_err(db_err)?;
                            drop(conn);
                            continue 'resolve;
                        }
                        Err(e) => {
                            let (status, reason) = match e {
                                TrackError::Expired => ("failed", "音轨地址重新解析后仍被拒绝（HTTP 403）".to_string()),
                                TrackError::RangeMismatch => ("failed", "媒体服务器返回了不一致的分段范围".to_string()),
                                TrackError::Transient(m) => ("failed", m),
                                TrackError::Io(m) => ("failed", m),
                                TrackError::Fatal(m) => return Err(m),
                                TrackError::Risk(m) => ("failed", m),
                                TrackError::DiskFull(m) => ("failed", m),
                            };
                            terminal_part(state, job_id, &bvid, cid, status, &reason)?;
                            return Ok(PartOutcome::Continue);
                        }
                    }
                }
                if control.is_cancel() { return Ok(PartOutcome::Cancel); }
                set_part_status(state, job_id, &bvid, cid, "verifying", None)?;
                state.broadcast(job_id)?;
                let vp = video_path.clone(); let ap = audio_path.clone(); let mp = merged_path.clone(); let tl = tools.clone();
                let merged = tokio::task::spawn_blocking(move || -> Result<MediaProbe, String> {
                    ffmpeg::merge_dash(&tl, &vp, &ap, &mp)?;
                    ffmpeg::probe_file(&tl, &mp)
                }).await.map_err(|e| format!("媒体处理任务异常：{e}"))?;
                let probe = match merged {
                    Ok(p) => p,
                    Err(e) => {
                        let _ = fs::remove_file(&merged_path);
                        terminal_part(state, job_id, &bvid, cid, "failed", &e)?;
                        return Ok(PartOutcome::Continue);
                    }
                };
                let expected_duration = if duration_ms > 0 { duration_ms as f64 / 1000.0 } else { part.duration as f64 };
                if let Err(reason) = validate_probe(&probe, Some(audio.is_some()), expected_duration) {
                    let _ = fs::remove_file(&merged_path);
                    terminal_part(state, job_id, &bvid, cid, "failed", &reason)?;
                    return Ok(PartOutcome::Continue);
                }
                record_probe_specs(state, job_id, &bvid, cid, &probe, job.min_quality)?;
                if let Some(o) = check_ctrl(&control) {
                    if matches!(o, PartOutcome::Pause) {
                        set_part_status(state, job_id, &bvid, cid, "paused", None)?;
                        state.broadcast(job_id)?;
                    }
                    return Ok(o);
                }
                let cur = get_part(state, job_id, &bvid, cid)?;
                let outcome = finalize_validated_temp(state, job, &cur, &merged_path, upgrade_old.as_ref()).await?;
                return Ok(outcome);
            }
            SelectedMedia::Progressive { urls, size, duration_ms, quality } => {
                // Fresh setup or resume of a progressive MP4 (durl).
                let fresh_part = get_part(state, job_id, &bvid, cid)?;
                let sentinel = progressive_track_id(quality);
                let same = fresh_part.video_track_id == Some(sentinel) || fresh_part.video_track_id == Some(-1);
                if !same {
                    let _ = fs::remove_file(&video_path);
                    let _ = fs::remove_file(&audio_path);
                    let _ = fs::remove_file(&merged_path);
                    let conn = state.lock_db()?;
                    conn.execute(
                        "UPDATE parts SET video_track_id=?4, audio_track_id=NULL, video_total_bytes=NULL, audio_total_bytes=0, total_bytes=0, received_bytes=0, error=NULL, media_quality=NULL, updated_at=?5 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
                        params![job_id, bvid, cid, sentinel, db::now_ts()],
                    ).map_err(db_err)?;
                }
                let cur = get_part(state, job_id, &bvid, cid)?;
                let total = match cur.video_total_bytes {
                    Some(t) if t > 0 => t as u64,
                    _ => {
                        if size > 0 { size } else {
                            match probe_track_total(http, &urls, &referer, &control).await {
                                Ok(t) => t,
                                Err(TrackError::Expired) if already_expired == 0 => { already_expired += 1; continue 'resolve; }
                                Err(TrackError::Risk(m)) => { set_part_status(state, job_id, &bvid, cid, "paused", Some("媒体请求受限，等待继续"))?; state.broadcast(job_id)?; return Ok(PartOutcome::RiskPause(m)); }
                                Err(e) => { terminal_part(state, job_id, &bvid, cid, "failed", &format!("无法读取单文件媒体大小：{e:?}"))?; return Ok(PartOutcome::Continue); }
                            }
                        }
                    }
                };
                set_track_totals(state, job_id, &bvid, cid, Some(total), Some(0))?;
                let remaining = total.saturating_sub(file_len_capped(&merged_path, total));
                let free = fs2::available_space(temp_dir).unwrap_or(u64::MAX);
                if free < remaining.saturating_add(SAFE_FREE_BYTES) {
                    set_part_status(state, job_id, &bvid, cid, "paused", Some("等待磁盘空间"))?;
                    state.broadcast(job_id)?;
                    return Ok(PartOutcome::DiskPause(format!("磁盘可用空间不足：至少还需要 {} 字节。请释放空间后继续下载。", remaining + SAFE_FREE_BYTES)));
                }
                let mut tracker = ProgressTracker::new(state.clone(), job_id, &bvid, cid, merged_path.clone(), audio_path.clone(), total, 0, control.clone());
                tracker.record(true)?;
                match download_track(state, http, &urls, &merged_path, total, &referer, &mut tracker).await {
                    Ok(TrackEnd::Complete) => {}
                    Ok(TrackEnd::Paused) => { set_part_status(state, job_id, &bvid, cid, "paused", None)?; state.broadcast(job_id)?; return Ok(PartOutcome::Pause); }
                    Ok(TrackEnd::Cancelled) => return Ok(PartOutcome::Cancel),
                    Err(TrackError::Risk(m)) => { set_part_status(state, job_id, &bvid, cid, "paused", Some("媒体请求受限，等待继续"))?; state.broadcast(job_id)?; return Ok(PartOutcome::RiskPause(m)); }
                    Err(TrackError::DiskFull(m)) => { set_part_status(state, job_id, &bvid, cid, "paused", Some("等待磁盘空间"))?; state.broadcast(job_id)?; return Ok(PartOutcome::DiskPause(m)); }
                    Err(TrackError::Expired) if already_expired == 0 => { already_expired += 1; inc_retry_only(state, job_id, &bvid, cid)?; continue 'resolve; }
                    Err(TrackError::RangeMismatch) if already_expired == 0 => {
                        already_expired += 1;
                        let _ = fs::remove_file(&merged_path);
                        let conn = state.lock_db()?;
                        conn.execute("UPDATE parts SET video_track_id=NULL, video_total_bytes=NULL, audio_total_bytes=NULL, total_bytes=0, received_bytes=0, updated_at=?4 WHERE job_id=?1 AND bvid=?2 AND cid=?3", params![job_id, bvid, cid, db::now_ts()]).map_err(db_err)?;
                        drop(conn);
                        continue 'resolve;
                    }
                    Err(TrackError::Fatal(m)) => return Err(m),
                    Err(e) => { terminal_part(state, job_id, &bvid, cid, "failed", &format!("单文件媒体下载失败：{e:?}"))?; return Ok(PartOutcome::Continue); }
                }
                if control.is_cancel() { return Ok(PartOutcome::Cancel); }
                set_part_status(state, job_id, &bvid, cid, "verifying", None)?;
                state.broadcast(job_id)?;
                let mp = merged_path.clone(); let tl = tools.clone();
                let probe_res = tokio::task::spawn_blocking(move || ffmpeg::probe_file(&tl, &mp)).await.map_err(|e| format!("校验任务异常：{e}"))?;
                let probe = match probe_res {
                    Ok(p) => p,
                    Err(e) => { terminal_part(state, job_id, &bvid, cid, "failed", &e)?; return Ok(PartOutcome::Continue); }
                };
                let expected_duration = if duration_ms > 0 { duration_ms as f64 / 1000.0 } else { part.duration as f64 };
                if let Err(reason) = validate_probe(&probe, None, expected_duration) {
                    let _ = fs::remove_file(&merged_path);
                    terminal_part(state, job_id, &bvid, cid, "failed", &reason)?;
                    return Ok(PartOutcome::Continue);
                }
                record_probe_specs(state, job_id, &bvid, cid, &probe, job.min_quality)?;
                if let Some(o) = check_ctrl(&control) {
                    if matches!(o, PartOutcome::Pause) {
                        set_part_status(state, job_id, &bvid, cid, "paused", None)?;
                        state.broadcast(job_id)?;
                    }
                    return Ok(o);
                }
                let cur = get_part(state, job_id, &bvid, cid)?;
                let outcome = finalize_validated_temp(state, job, &cur, &merged_path, upgrade_old.as_ref()).await?;
                return Ok(outcome);
            }
        }
    }
}

fn describe_spec(quality: Option<&str>, width: Option<u32>, height: Option<u32>, fps: Option<f64>) -> String {
    let mut text = match quality {
        Some(q) if !q.is_empty() => q.to_string(),
        _ => match (width, height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => format!("{w}×{h}"),
            _ => "规格未知".into(),
        },
    };
    if let Some(fps) = fps {
        text.push_str(&format!(" @ {fps:.2} fps"));
    }
    text
}

/// The v0.3 safe-upgrade rule for upgrade candidates: a clear improvement is
/// either a higher resolution without lowering frame rate, or the same
/// resolution with a higher frame rate. Unknown specs never justify a replace.
fn clear_quality_improvement(
    old_width: Option<u32>, old_height: Option<u32>, old_fps: Option<f64>, old_has_audio: bool,
    new_width: Option<u32>, new_height: Option<u32>, new_fps: Option<f64>, new_has_audio: bool,
) -> bool {
    if old_has_audio && !new_has_audio {
        return false;
    }
    let (Some(os), Some(ns), Some(of), Some(nf)) = (
        short_side(old_width, old_height), short_side(new_width, new_height), old_fps, new_fps,
    ) else {
        return false;
    };
    if ns > os {
        nf + 0.75 >= of
    } else if ns == os {
        nf > of + 0.75
    } else {
        false
    }
}

fn remove_upgrade_temp(job: &Job, bvid: &str, cid: u64, temp_mp4: &Path) {
    let temp_dir = naming::job_temp_dir(Path::new(&job.root), &job.job_id);
    let _ = fs::remove_file(temp_mp4);
    let _ = fs::remove_file(temp_dir.join(naming::track_file_name(bvid, cid, "video", "m4s")));
    let _ = fs::remove_file(temp_dir.join(naming::track_file_name(bvid, cid, "audio", "m4s")));
}

async fn finalize_validated_temp(
    state: &AppState, job: &Job, part: &PartRecord, temp_mp4: &Path, upgrade_old: Option<&UpgradeOldSpec>,
) -> Result<PartOutcome, String> {
    let job_id = &job.job_id;
    let bvid = &part.bvid;
    let cid = part.cid;
    let Some(raw_old) = upgrade_old else {
        return match commit_temp_file(state, job_id, bvid, cid, temp_mp4) {
            Ok(()) => { state.broadcast(job_id)?; Ok(PartOutcome::Continue) }
            Err(e) => { terminal_part(state, job_id, bvid, cid, "failed", &e)?; Ok(PartOutcome::Continue) }
        };
    };

    let root = PathBuf::from(&job.root);
    let mut old = raw_old.clone();
    // Old files written by pre-v0.3 builds may lack FPS/bitrate records. Read
    // the old file itself before comparing; never guess missing specs.
    if old.video_fps.is_none() || old.width.is_none() || old.height.is_none() || old.audio_codec.is_none() {
        let old_path = root.join(&old.rel_path);
        let tools = state.inner.tools.clone().map_err(|e| e.to_string())?;
        if let Ok(Ok(p)) = tokio::task::spawn_blocking(move || ffmpeg::probe_file(&tools, &old_path)).await {
            if p.width.is_some() { old.width = p.width; }
            if p.height.is_some() { old.height = p.height; }
            if p.video_fps.is_some() { old.video_fps = p.video_fps; }
            if p.audio_codec.is_some() { old.audio_codec = p.audio_codec; }
            if p.video_codec.is_some() && old.quality.is_none() {
                old.quality = Some(format!("{}×{} · {}", p.width.unwrap_or(0), p.height.unwrap_or(0), codec_label(p.video_codec.as_deref().unwrap_or(""), true)));
            }
        }
    }
    let old_has_audio = old.audio_codec.as_deref().map(|c| !c.is_empty() && c != "无音轨").unwrap_or(false);
    let new_has_audio = part.audio_codec.as_deref().map(|c| !c.is_empty() && c != "无音轨").unwrap_or(false);
    let old_desc = describe_spec(old.quality.as_deref(), old.width, old.height, old.video_fps);
    let new_desc = describe_spec(part.media_quality.as_deref(), part.media_width, part.media_height, part.video_fps);
    let improve = clear_quality_improvement(
        old.width, old.height, old.video_fps, old_has_audio,
        part.media_width, part.media_height, part.video_fps, new_has_audio,
    );

    if !improve {
        remove_upgrade_temp(job, bvid, cid, temp_mp4);
        let note = format!("{}；保留原版（新候选 {} 无明确提升）", part.quality_note.clone().unwrap_or_default(), new_desc);
        {
            let conn = state.lock_db()?;
            conn.execute(
                "UPDATE parts SET status='reused', error=NULL, retry_count=0, received_bytes=?4, total_bytes=?4, target_rel_path=?5, media_quality=?6, media_width=?7, media_height=?8, video_codec=?9, audio_codec=?10, file_size=?4, sha256=?11, video_track_id=NULL, audio_track_id=NULL, video_total_bytes=?4, audio_total_bytes=0, source_kind=?12, quality_note=?13, upgrade_result=?14, video_fps=?15, video_bitrate=?16, audio_bitrate=?17, upgrade_candidate=0, upgrade_old_json=NULL, upgrade_backup_path=NULL, updated_at=?18 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
                params![
                    job_id, bvid, cid, old.size, old.rel_path, old.quality, old.width.map(|v| v as i64),
                    old.height.map(|v| v as i64), old.video_codec, old.audio_codec, old.sha256,
                    old.source_kind.clone().unwrap_or_else(|| "reused".into()), note,
                    format!("保留原版：{} → {} 无明确提升", old_desc, new_desc),
                    old.video_fps, old.video_bitrate, old.audio_bitrate, db::now_ts()
                ],
            ).map_err(db_err)?;
        }
        state.broadcast(job_id)?;
        return Ok(PartOutcome::Continue);
    }

    match commit_temp_file(state, job_id, bvid, cid, temp_mp4) {
        Ok(()) => {
            let committed = get_part(state, job_id, bvid, cid)?;
            // The new file has already been validated by ffprobe and moved
            // without overwriting anything. The old file has stayed intact
            // until here; remove it only if it is still the registered digest.
            let old_path = root.join(&old.rel_path);
            let same_target = committed.target_rel_path.as_deref() == Some(old.rel_path.as_str());
            if !same_target && old_path.is_file()
                && sha256_file(&old_path).map(|sha| sha == old.sha256).unwrap_or(false)
            {
                let _ = fs::remove_file(&old_path);
            }
            {
                let conn = state.lock_db()?;
                conn.execute(
                    "UPDATE parts SET upgrade_candidate=0, upgrade_old_json=NULL, upgrade_result=?4, quality_note=COALESCE(quality_note,'') || ?5, updated_at=?6 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
                    params![
                        job_id, bvid, cid, format!("已升级：{old_desc} → {new_desc}"),
                        if same_target { "；规格提升并已提交" } else { "；已升级旧版文件" }, db::now_ts()
                    ],
                ).map_err(db_err)?;
            }
            state.broadcast(job_id)?;
            Ok(PartOutcome::Continue)
        }
        Err(e) => {
            let _ = state.lock_db().map(|conn| conn.execute(
                "UPDATE parts SET upgrade_result=?4, updated_at=?5 WHERE job_id=?1 AND bvid=?2 AND cid=?3",
                params![job_id, bvid, cid, "升级失败，旧版保留", db::now_ts()],
            ));
            terminal_part(state, job_id, bvid, cid, "failed", &format!("升级失败，旧版仍保留：{e}"))?;
            Ok(PartOutcome::Continue)
        }
    }
}

// ---------------------------------------------------------------------------
// Tauri command backends
// ---------------------------------------------------------------------------

pub async fn start_job(
    state: &AppState,
    job_id: &str,
    mode: &str,
    min_quality: u32,
    upgrade_existing: bool,
) -> Result<JobSnapshot, String> {
    if !matches!(mode, "download" | "export_only") {
        return Err("未知的启动模式".into());
    }
    {
        let job = load_job(state, job_id)?;
        if job.state == "incomplete" || !job.scan_complete {
            return Err("清单不完整，已锁定自动下载。请重新扫描后再开始。".into());
        }
        if job.state != "preview" {
            return Err("该任务已经开始或结束，不能重复启动；请从保存根目录的历史任务继续。".into());
        }
    }
    if mode == "download" {
        if let Err(e) = &state.inner.tools {
            return Err(format!("{e} 当前无法开始下载；可以先「仅导出清单」。"));
        }
    }
    let min_quality = if mode == "download" { min_quality } else { 0 };
    let upgrade_existing = if mode == "download" { upgrade_existing } else { false };
    let control = state.try_begin_active(job_id)?;
    match begin_job(state, job_id, mode, &control, min_quality, upgrade_existing).await {
        Ok(snapshot) => {
            if mode == "download" {
                let st = state.clone();
                let jid = job_id.to_string();
                let ctl = control.clone();
                tauri::async_runtime::spawn(async move { run_job(st, jid, ctl).await; });
            } else {
                state.clear_active(job_id);
            }
            Ok(snapshot)
        }
        Err(e) => {
            state.clear_active(job_id);
            Err(e)
        }
    }
}

async fn begin_job(
    state: &AppState,
    job_id: &str,
    mode: &str,
    _control: &Arc<JobControl>,
    min_quality: u32,
    upgrade_existing: bool,
) -> Result<JobSnapshot, String> {
    let (root, root_id, base) = {
        let conn = state.lock_db()?;
        let job = db::get_job(&conn, job_id)?;
        let root = PathBuf::from(&job.root);
        let root_id = job.root_id.ok_or_else(|| "任务缺少根目录索引，请重新扫描".to_string())?;
        let base = naming::manifest_base_name(&job.creator_name, job.uid, job.year, job.month);
        (root, root_id, base)
    };
    {
        let conn = state.lock_db()?;
        conn.execute(
            "UPDATE jobs SET min_quality=?2, upgrade_existing=?3, updated_at=?4 WHERE job_id=?1",
            params![job_id, min_quality as i64, upgrade_existing as i64, db::now_ts()],
        ).map_err(db_err)?;
    }
    plan_initial_paths(state, job_id)?;
    let manifest_path = {
        let conn = state.lock_db()?;
        choose_manifest_path(&conn, &root, &base)
    };
    let manifest_str = manifest_path.to_string_lossy().to_string();
    {
        let conn = state.lock_db()?;
        conn.execute(
            "UPDATE jobs SET root_id=?2, state='running', mode=?3, manifest_path=?4, manifest_version=0, manifest_pending=0, last_error=NULL, updated_at=?5 WHERE job_id=?1",
            params![job_id, root_id, mode, manifest_str, db::now_ts()],
        ).map_err(db_err)?;
    }
    let snapshot = state.snapshot(job_id)?;
    if let Err(e) = workbook::write_workbook(&manifest_path, &snapshot) {
        let conn = state.lock_db()?;
        let _ = conn.execute(
            "UPDATE jobs SET state='preview', mode=NULL, manifest_path=NULL, manifest_pending=0, last_error=?2, updated_at=?3 WHERE job_id=?1",
            params![job_id, format!("首次清单写入失败：{e}"), db::now_ts()],
        );
        drop(conn);
        state.broadcast(job_id).ok();
        return Err(format!("首次清单写入失败，未开始任何下载：{e}"));
    }
    {
        let conn = state.lock_db()?;
        conn.execute(
            "UPDATE jobs SET manifest_version=1, manifest_pending=0, updated_at=?2 WHERE job_id=?1",
            params![job_id, db::now_ts()],
        ).map_err(db_err)?;
        if mode == "export_only" {
            conn.execute("UPDATE jobs SET state='exported', updated_at=?2 WHERE job_id=?1", params![job_id, db::now_ts()]).map_err(db_err)?;
        }
    }
    state.broadcast(job_id)
}

pub fn pause_job(state: &AppState, job_id: &str) -> Result<(), String> {
    if let Some(c) = state.current_active(job_id) {
        c.request_pause();
        return Ok(());
    }
    let job = load_job(state, job_id)?;
    if matches!(job.state.as_str(), "paused" | "waiting_resume") {
        return Ok(());
    }
    Err("任务当前没有在下载，无法暂停".into())
}

pub fn resume_job(state: &AppState, job_id: &str) -> Result<(), String> {
    let job = load_job(state, job_id)?;
    if !matches!(job.state.as_str(), "paused" | "waiting_resume") {
        return Err("只有已暂停或等待恢复的任务可以继续".into());
    }
    if let Err(e) = &state.inner.tools {
        return Err(format!("{e} 无法继续下载。"));
    }
    let control = state.try_begin_active(job_id)?;
    let update = (|| -> Result<(), String> {
        let conn = state.lock_db()?;
        conn.execute("UPDATE jobs SET state='running', last_error=NULL, updated_at=?2 WHERE job_id=?1", params![job_id, db::now_ts()]).map_err(db_err)?;
        Ok(())
    })();
    if let Err(e) = update {
        state.clear_active(job_id);
        return Err(e);
    }
    state.broadcast(job_id).ok();
    let st = state.clone();
    let jid = job_id.to_string();
    tauri::async_runtime::spawn(async move { run_job(st, jid, control).await; });
    Ok(())
}

pub fn retry_failed_job(state: &AppState, job_id: &str) -> Result<(), String> {
    let job = load_job(state, job_id)?;
    if !matches!(job.state.as_str(), "partial" | "failed") {
        return Err("只有存在失败项且已停止的任务可以重试失败项".into());
    }
    if let Err(e) = &state.inner.tools {
        return Err(format!("{e} 无法重试下载。"));
    }
    let control = state.try_begin_active(job_id)?;
    let update = (|| -> Result<(), String> {
        let conn = state.lock_db()?;
        let changed = conn.execute(
            "UPDATE parts SET status='pending', error=NULL, updated_at=?2 WHERE job_id=?1 AND status='failed'",
            params![job_id, db::now_ts()],
        ).map_err(db_err)?;
        if changed == 0 {
            return Err("没有失败的文件可重试；待核实分 P 的投稿需要重新扫描。".into());
        }
        conn.execute("UPDATE jobs SET state='running', last_error=NULL, updated_at=?2 WHERE job_id=?1", params![job_id, db::now_ts()]).map_err(db_err)?;
        Ok(())
    })();
    if let Err(e) = update {
        state.clear_active(job_id);
        return Err(e);
    }
    state.broadcast(job_id).ok();
    let st = state.clone();
    let jid = job_id.to_string();
    tauri::async_runtime::spawn(async move { run_job(st, jid, control).await; });
    Ok(())
}

pub fn cancel_job(state: &AppState, job_id: &str) -> Result<(), String> {
    if let Some(c) = state.current_active(job_id) {
        c.request_cancel();
        return Ok(());
    }
    let job = load_job(state, job_id)?;
    if !matches!(job.state.as_str(), "paused" | "waiting_resume") {
        return Err("任务当前不在可取消状态".into());
    }
    {
        let conn = state.lock_db()?;
        conn.execute(
            "UPDATE parts SET status='cancelled', error=NULL, updated_at=?2 WHERE job_id=?1 AND status IN ('pending','paused','downloading','verifying')",
            params![job_id, db::now_ts()],
        ).map_err(db_err)?;
        conn.execute("UPDATE jobs SET state='cancelled', last_error=NULL, updated_at=?2 WHERE job_id=?1", params![job_id, db::now_ts()]).map_err(db_err)?;
    }
    cleanup_job_temp(Path::new(&job.root), job_id);
    let _ = flush_manifest_file(state, job_id);
    state.broadcast(job_id).ok();
    Ok(())
}

pub fn sync_manifest_job(state: &AppState, job_id: &str) -> Result<JobSnapshot, String> {
    if state.current_active(job_id).is_some() {
        return Err("任务正在下载，清单会自动更新，请稍候".into());
    }
    load_job(state, job_id)?;
    match flush_manifest_file(state, job_id) {
        Ok(()) => {}
        Err(e) => {
            state.broadcast(job_id).ok();
            return Err(format!("清单仍待更新：{e}。如 Excel 正在占用该文件，请关闭后重试。"));
        }
    }
    {
        let conn = state.lock_db()?;
        let job = db::get_job(&conn, job_id)?;
        if job.state == "manifest_pending" {
            let (terminal, err, _complete) = terminal_state_from_conn(&conn, job_id)?;
            let new_state = if terminal == "completed" { "completed" } else { terminal.as_str() };
            conn.execute(
                "UPDATE jobs SET state=?2, last_error=?3, manifest_pending=0, updated_at=?4 WHERE job_id=?1",
                params![job_id, new_state, err, db::now_ts()],
            ).map_err(db_err)?;
            if new_state == "completed" || new_state == "below_target" {
                cleanup_job_temp(Path::new(&job.root), job_id);
            }
        } else if job.manifest_pending {
            conn.execute("UPDATE jobs SET manifest_pending=0, updated_at=?2 WHERE job_id=?1", params![job_id, db::now_ts()]).map_err(db_err)?;
        }
    }
    state.broadcast(job_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progressive_sentinel_encodes_quality_and_keeps_legacy_marker() {
        let hd = progressive_track_id(80);
        let uhd = progressive_track_id(120);
        assert_eq!(hd, -1080);
        assert_ne!(hd, uhd);
        assert!(is_progressive_track_id(hd));
        assert!(is_progressive_track_id(uhd));
        assert!(is_progressive_track_id(-1)); // old paused tasks from v0.1.0
        assert!(!is_progressive_track_id(32));
        assert!(!is_progressive_track_id(30280));
    }

    #[test]
    fn upgrade_requires_clear_resolution_or_fps_gain_without_audio_loss() {
        // 480P30 -> 1080P30: clearly better.
        assert!(clear_quality_improvement(Some(852), Some(480), Some(30.0), true, Some(1920), Some(1080), Some(30.0), true));
        // 1080P60 -> 1080P30: resolution improved but frame rate dropped.
        assert!(!clear_quality_improvement(Some(1920), Some(1080), Some(60.0), true, Some(3840), Some(2160), Some(30.0), true));
        // Same resolution, real frame-rate increase.
        assert!(clear_quality_improvement(Some(1280), Some(720), Some(30.0), true, Some(1280), Some(720), Some(60.0), true));
        // 59.94 and 60 are treated as the same tier; no speculative replace.
        assert!(!clear_quality_improvement(Some(1920), Some(1080), Some(59.94), true, Some(1920), Some(1080), Some(60.0), true));
        // Lower resolution is never an upgrade, even at higher FPS.
        assert!(!clear_quality_improvement(Some(1920), Some(1080), Some(30.0), true, Some(1280), Some(720), Some(60.0), true));
        // Losing audio or unknown FPS blocks automatic replacement.
        assert!(!clear_quality_improvement(Some(852), Some(480), Some(30.0), true, Some(1920), Some(1080), Some(30.0), false));
        assert!(!clear_quality_improvement(Some(852), Some(480), None, true, Some(1920), Some(1080), Some(30.0), true));
        assert!(!clear_quality_improvement(Some(852), Some(480), Some(30.0), true, Some(1920), Some(1080), None, true));
        // Portrait and landscape of the same tier compare by short side.
        assert!(clear_quality_improvement(Some(480), Some(852), Some(30.0), true, Some(1080), Some(1920), Some(30.0), true));
    }

    #[test]
    fn quality_target_labels_are_explicit() {
        assert_eq!(quality_target_label(0), "最高可用");
        assert_eq!(quality_target_label(1080), "至少 1080P");
        assert_eq!(short_side(Some(1920), Some(1080)), Some(1080));
        assert_eq!(short_side(Some(1080), Some(1920)), Some(1080));
        assert_eq!(short_side(None, Some(1080)), None);
    }
}
