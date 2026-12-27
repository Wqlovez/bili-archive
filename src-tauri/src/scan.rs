//! Two-pass space scan, per-video detail verification and preview persistence.

use crate::bili::{BiliClient, BiliError, ErrorKind, SpaceItem, SpacePage, VideoDetail};
use crate::db;
use crate::model::{JobSnapshot, ScanPreviewEvent, ScanPreviewRow, ScanProgress};
use chrono::NaiveDate;
use futures_util::stream::{self, StreamExt};
use rusqlite::{params, Connection};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

const PAGE_SIZE: u32 = 40;
const BEIJING_OFFSET: i64 = 8 * 3600;
/// Space listing is the most rate-sensitive endpoint, so page pacing is kept
/// deliberately conservative. Speed comes from bounded detail concurrency and
/// pacing, never from skipping required detail verification or pagination.
const PAGE_DELAY_MS: u64 = 1300;
const DETAIL_WORKERS: usize = 3;
/// Error string returned to the UI when a scan was explicitly cancelled.
pub const SCAN_CANCELLED: &str = "SCAN_CANCELLED";

fn scan_api_error(e: BiliError) -> String {
    if e.kind == ErrorKind::Cancelled { SCAN_CANCELLED.to_string() } else { e.user_message() }
}

/// Sleep in short slices so cancelling a 30-second risk backoff does not make
/// the user wait for the full timer. Returns true when cancellation was seen.
async fn wait_or_scan_cancel(cancel: &AtomicBool, duration: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < duration {
        if cancel.load(Ordering::SeqCst) {
            return true;
        }
        let left = duration.saturating_sub(start.elapsed());
        tokio::time::sleep(left.min(Duration::from_millis(100))).await;
    }
    cancel.load(Ordering::SeqCst)
}

pub fn normalize_root(root_input: &str) -> Result<PathBuf, String> {
    let trimmed = root_input.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err("请先选择保存位置".into());
    }
    let p = PathBuf::from(trimmed);
    if !p.is_absolute() {
        return Err("请使用完整的绝对路径作为保存位置（例如 D:\\视频）".into());
    }
    fs::create_dir_all(&p).map_err(|e| format!("无法创建保存位置：{e}"))?;
    if !p.is_dir() {
        return Err("保存位置不是文件夹".into());
    }
    let canonical = dunce::canonicalize(&p).map_err(|e| format!("无法访问保存位置：{e}"))?;
    let probe = canonical.join(format!(".bili-archive-write-test-{}.tmp", uuid::Uuid::new_v4()));
    let write_ok = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&probe)?;
        use std::io::Write;
        f.write_all(b"bili-archive")?;
        f.sync_all()?;
        Ok(())
    })();
    if probe.exists() {
        let _ = fs::remove_file(&probe);
    }
    if let Err(e) = write_ok {
        return Err(format!("保存位置不可写：{e}。请选择有写权限的文件夹。"));
    }
    let free = fs2::available_space(&canonical).unwrap_or(u64::MAX);
    if free < 1024 * 1024 {
        return Err("保存位置所在磁盘可用空间不足 1 MB，请先释放空间或更换位置".into());
    }
    Ok(canonical)
}

pub fn beijing_range(year: i32, month: Option<u8>) -> Result<(i64, i64), String> {
    if !(2009..=2100).contains(&year) {
        return Err("发布年份需在 2009 至 2100 之间".into());
    }
    let (sm, em) = match month {
        Some(m) if (1..=12).contains(&m) => {
            if m == 12 { (m, 1) } else { (m, m + 1) }
        }
        None => (1, 1),
        _ => return Err("月份需为 1 至 12 或全年".into()),
    };
    let next_year = if month.is_none() || (month == Some(12)) { year + 1 } else { year };
    let start_naive = NaiveDate::from_ymd_opt(year, sm as u32, 1)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .ok_or_else(|| "无效的起始年份或月份".to_string())?;
    let end_naive = NaiveDate::from_ymd_opt(next_year, em as u32, 1)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .ok_or_else(|| "无效的结束年份或月份".to_string())?;
    let start_ts = start_naive.and_utc().timestamp() - BEIJING_OFFSET;
    let end_ts = end_naive.and_utc().timestamp() - BEIJING_OFFSET;
    Ok((start_ts, end_ts))
}

/// A validated page of the descending-by-created space listing. Page 1 may
/// start with pinned posts (an out-of-order prefix); they are filtered by
/// date separately and never participate in binary-search boundaries.
#[derive(Clone)]
struct PageView {
    pn: u32,
    ps: u32,
    count: u64,
    pinned: Vec<SpaceItem>,
    normal: Vec<SpaceItem>,
    order_ok: bool,
}

struct TargetListing {
    candidates: Vec<SpaceItem>,
    issues: Vec<String>,
    reported_total: u64,
    pages_read: u32,
}

struct DetailEntry {
    detail: VideoDetail,
    list_created: i64,
}

fn detail_in_range(pubdate: i64, start_ts: i64, end_ts: i64) -> bool {
    pubdate >= start_ts && pubdate < end_ts
}

fn video_page_url(bvid: &str) -> String {
    format!("https://www.bilibili.com/video/{bvid}/")
}

#[derive(Clone)]
struct ScanPreviewEmitter {
    app: AppHandle,
    scan_id: String,
    seq: Arc<AtomicU64>,
    emit_lock: Arc<Mutex<()>>,
}

impl ScanPreviewEmitter {
    fn new(app: &AppHandle, scan_id: &str) -> Self {
        Self { app: app.clone(), scan_id: scan_id.to_string(), seq: Arc::new(AtomicU64::new(0)), emit_lock: Arc::new(Mutex::new(())) }
    }

    fn emit(&self, source: &str, verified_at: Option<i64>, rows: Vec<ScanPreviewRow>) {
        if rows.is_empty() {
            return;
        }
        let _guard = self.emit_lock.lock().unwrap_or_else(|e| e.into_inner());
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let event = ScanPreviewEvent {
            scan_id: self.scan_id.clone(),
            seq,
            source: source.to_string(),
            verified_at,
            rows,
        };
        let _ = self.app.emit("scan-preview", &event);
    }
}

fn cached_preview_row(cached: &db::CachedPreview, now: i64) -> ScanPreviewRow {
    ScanPreviewRow {
        bvid: cached.bvid.clone(),
        title: if cached.title.is_empty() { cached.bvid.clone() } else { cached.title.clone() },
        pubdate: cached.pubdate,
        page_url: video_page_url(&cached.bvid),
        part_count: cached.part_count,
        verified_at: Some(cached.fetched_at),
        state: "cached".into(),
        stale: now.saturating_sub(cached.fetched_at) > 24 * 3600,
        reason: None,
    }
}

fn list_preview_row(item: &SpaceItem) -> ScanPreviewRow {
    ScanPreviewRow {
        bvid: item.bvid.clone(),
        title: if item.title.is_empty() { format!("{}（标题待核实）", item.bvid) } else { item.title.clone() },
        pubdate: item.created,
        page_url: video_page_url(&item.bvid),
        part_count: 0,
        verified_at: None,
        state: "pending".into(),
        stale: false,
        reason: None,
    }
}

fn detail_preview_row(detail: &VideoDetail, state: &str, reason: Option<String>, now: i64) -> ScanPreviewRow {
    ScanPreviewRow {
        bvid: detail.bvid.clone(),
        title: if detail.title.is_empty() { format!("{}（标题待核实）", detail.bvid) } else { detail.title.clone() },
        pubdate: detail.pubdate,
        page_url: video_page_url(&detail.bvid),
        part_count: detail.pages.len() as u32,
        verified_at: Some(now),
        state: state.to_string(),
        stale: false,
        reason,
    }
}

#[derive(Clone)]
struct DetailProgress {
    app: AppHandle,
    scan_id: String,
    pages_scanned: u32,
    reported_total: u64,
    raw_count: u64,
    verified: Arc<AtomicU64>,
    to_verify: Arc<AtomicU64>,
    included: Arc<AtomicU64>,
}

impl DetailProgress {
    fn new(app: &AppHandle, base: &ScanProgress, initial_total: u64) -> Self {
        Self {
            app: app.clone(),
            scan_id: base.scan_id.clone(),
            pages_scanned: base.pages_scanned,
            reported_total: base.reported_total,
            raw_count: base.raw_count,
            verified: Arc::new(AtomicU64::new(0)),
            to_verify: Arc::new(AtomicU64::new(initial_total)),
            included: Arc::new(AtomicU64::new(0)),
        }
    }

    fn add_scheduled(&self, count: u64) {
        self.to_verify.fetch_add(count, Ordering::SeqCst);
    }

    fn snapshot(&self, stage: &str, message: String) -> ScanProgress {
        ScanProgress {
            scan_id: self.scan_id.clone(),
            stage: stage.to_string(),
            message,
            pages_scanned: self.pages_scanned,
            reported_total: self.reported_total,
            raw_count: self.raw_count,
            verified: self.verified.load(Ordering::SeqCst),
            to_verify: self.to_verify.load(Ordering::SeqCst),
            included: self.included.load(Ordering::SeqCst),
        }
    }

    fn emit(&self, stage: &str, message: String) {
        let _ = self.app.emit("scan-progress", &self.snapshot(stage, message));
    }

    fn emit_progress(&self, prefix: &str) {
        let verified = self.verified.load(Ordering::SeqCst);
        let total = self.to_verify.load(Ordering::SeqCst);
        self.emit("details", format!("{prefix}（{verified}/{total}）…"));
    }
}

struct DetailOutcome {
    idx: usize,
    result: Option<Result<VideoDetail, BiliError>>,
    skipped: bool,
}

/// Fetch detail/pages for a batch with bounded concurrency. The BiliClient's
/// shared pacer still enforces at most one request start per 300 ms; workers
/// merely overlap request latency. Every candidate is fetched from /view;
/// the local cache is not trusted as proof that details are unchanged.
async fn fetch_detail_batch(
    bili: &BiliClient,
    db: &Mutex<Connection>,
    candidates: &[SpaceItem],
    indices: Vec<usize>,
    uid: u64,
    start_ts: i64,
    end_ts: i64,
    detail_progress: &DetailProgress,
    preview: &ScanPreviewEmitter,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Vec<DetailOutcome> {
    let jobs = indices.into_iter().map(|idx| {
        let bvid = candidates[idx].bvid.clone();
        let detail_progress = detail_progress.clone();
        let preview = preview.clone();
        async move {
            if stop.load(Ordering::SeqCst) || cancel.load(Ordering::SeqCst) {
                return DetailOutcome { idx, result: None, skipped: true };
            }
            // The cache is written for future preview use only; it never
            // replaces the mandatory detail verification in this scan.
            let mut retry = 0usize;
            let detail_result: Result<VideoDetail, BiliError> = loop {
                if stop.load(Ordering::SeqCst) || cancel.load(Ordering::SeqCst) {
                    return DetailOutcome { idx, result: None, skipped: true };
                }
                match bili.view(&bvid).await {
                    Ok(detail) => {
                        if let Ok(conn) = db.lock() {
                            let _ = db::put_cached_video_detail(&conn, &bvid, &detail, db::now_ts());
                        }
                        break Ok(detail);
                    }
                    Err(e) => {
                        let risk = e.is_risk();
                        let transient = e.is_transient();
                        if (!risk && !transient) || retry >= 3 {
                            if risk || transient {
                                // Stop issuing new detail requests; other
                                // in-flight workers finish naturally.
                                stop.store(true, Ordering::SeqCst);
                            }
                            break Err(e);
                        }
                        let base: u64 = if risk {
                            match retry { 0 => 5, 1 => 15, _ => 30 }
                        } else {
                            match retry { 0 => 2, 1 => 5, _ => 15 }
                        };
                        let wait = e.wait_secs.unwrap_or(0).clamp(0, 120).max(base);
                        retry += 1;
                        detail_progress.emit(
                            "wait",
                            if risk {
                                format!("B 站暂时限制了请求（未绕过验证），{} 秒后重试 {retry}/3…", wait)
                            } else {
                                format!("网络或服务暂时异常，{} 秒后重试 {retry}/3…", wait)
                            },
                        );
                        if wait_or_scan_cancel(cancel, Duration::from_secs(wait)).await {
                            return DetailOutcome { idx, result: None, skipped: true };
                        }
                    }
                }
            };
            if let Ok(detail) = &detail_result {
                detail_progress.verified.fetch_add(1, Ordering::SeqCst);
                let in_scope = detail.owner_mid == uid && detail_in_range(detail.pubdate, start_ts, end_ts);
                if in_scope {
                    detail_progress.included.fetch_add(1, Ordering::SeqCst);
                }
                let (state, reason) = if detail.owner_mid != uid {
                    ("removed", Some("详情发布者为其他 UID".to_string()))
                } else if detail.pubdate <= 0 || detail.title.is_empty() {
                    ("pending", Some("详情关键字段不足，待核实".to_string()))
                } else if in_scope {
                    ("confirmed", None)
                } else {
                    ("removed", Some("详情原始发布时间不在本期".to_string()))
                };
                preview.emit("detail", Some(db::now_ts()), vec![detail_preview_row(detail, state, reason, db::now_ts())]);
                detail_progress.emit_progress("逐条核实详情与分 P");
            }
            DetailOutcome { idx, result: Some(detail_result), skipped: false }
        }
    });
    let mut stream = stream::iter(jobs).buffer_unordered(DETAIL_WORKERS);
    let mut outcomes = Vec::new();
    while let Some(outcome) = stream.next().await {
        outcomes.push(outcome);
    }
    outcomes
}

fn ingest_detail_outcomes(
    outcomes: Vec<DetailOutcome>,
    candidates: &[SpaceItem],
    details_by_idx: &mut [Option<VideoDetail>],
    attempted: &mut [bool],
    issues: &mut Vec<String>,
) {
    for outcome in outcomes {
        if outcome.skipped {
            continue;
        }
        attempted[outcome.idx] = true;
        match outcome.result {
            Some(Ok(detail)) => {
                details_by_idx[outcome.idx] = Some(detail);
            }
            Some(Err(e)) => {
                let bvid = &candidates[outcome.idx].bvid;
                if e.is_risk() || e.is_transient() {
                    issues.push(format!("详情核实中断于 {}：{}", bvid, e.user_message()));
                } else {
                    issues.push(format!("详情核实失败：{}（{}）", bvid, e.user_message()));
                }
            }
            None => {}
        }
    }
}

fn emit(app: &AppHandle, p: &ScanProgress) {
    let _ = app.emit("scan-progress", p);
}

async fn retry_api<T, F, Fut>(
    app: &AppHandle,
    progress: &mut ScanProgress,
    cancel: &AtomicBool,
    mut op: F,
) -> Result<T, BiliError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, BiliError>>,
{
    let mut retry = 0usize;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(BiliError::cancelled());
        }
        match op().await {
            Ok(v) => return Ok(v),
            Err(e) => {
                let risk = e.is_risk();
                let transient = e.is_transient();
                if (!risk && !transient) || retry >= 3 {
                    return Err(e);
                }
                let base: u64 = if risk {
                    match retry { 0 => 5, 1 => 15, _ => 30 }
                } else {
                    match retry { 0 => 2, 1 => 5, _ => 15 }
                };
                let wait = e.wait_secs.unwrap_or(0).clamp(0, 120).max(base);
                retry += 1;
                progress.stage = "wait".into();
                progress.message = if risk {
                    format!(
                        "B 站暂时限制了请求（未绕过验证），{} 秒后重试 {retry}/3…",
                        wait
                    )
                } else {
                    format!("网络或服务暂时异常，{} 秒后重试 {retry}/3…", wait)
                };
                emit(app, progress);
                if wait_or_scan_cancel(cancel, Duration::from_secs(wait)).await {
                    return Err(BiliError::cancelled());
                }
            }
        }
    }
}

fn analyze_page(raw: &SpacePage, is_first: bool) -> PageView {
    let mut normal = raw.items.clone();
    let mut pinned = Vec::new();
    if is_first && normal.len() >= 2 {
        // The API has no explicit pin flag in vlist. A pinned old post appears
        // as an out-of-order prefix on page 1; keep a small prefix separate.
        let n = normal.len();
        let mut k = n - 1;
        while k > 0 && normal[k - 1].created >= normal[k].created {
            k -= 1;
        }
        if k > 0 && k <= 3 {
            pinned = normal[..k].to_vec();
            normal = normal[k..].to_vec();
        }
    }
    let mut order_ok = true;
    if normal.iter().any(|i| i.created <= 0) || pinned.iter().any(|i| i.created <= 0) {
        order_ok = false;
    }
    if normal.windows(2).any(|w| w[0].created < w[1].created) {
        order_ok = false;
    }
    PageView { pn: raw.pn, ps: raw.ps, count: raw.count, pinned, normal, order_ok }
}

fn page_bounds(page: &PageView) -> Option<(i64, i64)> {
    let newest = page.normal.first()?.created;
    let oldest = page.normal.last()?.created;
    Some((oldest, newest))
}

fn validate_target_page(page: &PageView, pn: u32, count: u64, expected_ps: u32, issues: &mut Vec<String>) -> bool {
    let mut ok = true;
    if page.pn != pn {
        issues.push(format!("第 {pn} 页页码不符（返回 {}）", page.pn));
        ok = false;
    }
    if page.count != count {
        issues.push(format!("定位期间总数变化：第 {pn} 页 {count} → {}", page.count));
        ok = false;
    }
    if expected_ps > 0 && page.ps > 0 && page.ps != expected_ps {
        issues.push(format!("第 {pn} 页容量变化：{expected_ps} → {}", page.ps));
        ok = false;
    }
    if !page.order_ok {
        issues.push(format!("第 {pn} 页日期缺失或乱序，无法确认本期范围"));
        ok = false;
    }
    if page.normal.is_empty() && count > 0 {
        issues.push(format!("第 {pn} 页缺少普通投稿记录，无法确认本期范围"));
        ok = false;
    }
    ok
}

async fn get_target_page(
    app: &AppHandle,
    bili: &BiliClient,
    progress: &mut ScanProgress,
    uid: u64,
    pn: u32,
    ps: u32,
    cache: &mut BTreeMap<u32, PageView>,
    last_request: &mut Option<Instant>,
    preview: &ScanPreviewEmitter,
    cached_bvids: &BTreeSet<String>,
    start_ts: i64,
    end_ts: i64,
    cancel: &AtomicBool,
    label: &str,
) -> Result<PageView, BiliError> {
    if let Some(page) = cache.get(&pn) {
        return Ok(page.clone());
    }
    if let Some(last) = *last_request {
        let gap = Duration::from_millis(PAGE_DELAY_MS).saturating_sub(last.elapsed());
        if !gap.is_zero() && wait_or_scan_cancel(cancel, gap).await {
            return Err(BiliError::cancelled());
        }
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(BiliError::cancelled());
    }
    progress.stage = "locate".into();
    progress.message = label.to_string();
    emit(app, progress);
    let raw = retry_api(app, progress, cancel, || bili.space_page(uid, pn, ps)).await?;
    *last_request = Some(Instant::now());
    let page = analyze_page(&raw, pn == 1);
    cache.insert(pn, page.clone());
    progress.pages_scanned = cache.len() as u32;
    progress.reported_total = raw.count;
    emit(app, progress);
    let rows: Vec<ScanPreviewRow> = page
        .pinned
        .iter()
        .chain(page.normal.iter())
        .filter(|item| detail_in_range(item.created, start_ts, end_ts) && !cached_bvids.contains(&item.bvid))
        .map(list_preview_row)
        .collect();
    preview.emit("list", None, rows);
    Ok(page)
}

async fn target_date_listing(
    app: &AppHandle,
    bili: &BiliClient,
    progress: &mut ScanProgress,
    uid: u64,
    start_ts: i64,
    end_ts: i64,
    preview: &ScanPreviewEmitter,
    cached_bvids: &BTreeSet<String>,
    cancel: &AtomicBool,
) -> Result<TargetListing, BiliError> {
    let mut issues = Vec::new();
    let mut cache: BTreeMap<u32, PageView> = BTreeMap::new();
    let mut last_request: Option<Instant> = None;
    progress.stage = "locate".into();
    progress.message = "定位目标日期：读取投稿首页…".into();
    emit(app, progress);
    let first = get_target_page(
        app, bili, progress, uid, 1, PAGE_SIZE, &mut cache, &mut last_request, preview, cached_bvids, start_ts, end_ts, cancel,
        "定位目标日期：读取投稿首页…",
    ).await?;
    let count = first.count;
    let actual_ps = if first.ps > 0 { first.ps } else { PAGE_SIZE };
    let mut located_ok = validate_target_page(&first, 1, count, actual_ps, &mut issues);
    if first.ps != PAGE_SIZE && first.ps != 0 {
        issues.push(format!("实际每页容量为 {}（请求 {PAGE_SIZE}），按实际容量定位", first.ps));
    }
    let total_pages: u32 = if count == 0 { 0 } else { ((count + actual_ps as u64 - 1) / actual_ps as u64) as u32 };
    if count == 0 && !(first.normal.is_empty() && first.pinned.is_empty()) {
        issues.push("平台报告 0 条但首页仍有记录，本期范围未确认".into());
        located_ok = false;
    }
    let mut start_page: Option<u32> = None;
    let mut end_page: Option<u32> = None;
    if located_ok && total_pages > 0 {
        // First page whose oldest normal timestamp is < end_ts.
        let mut lo = 1u32;
        let mut hi = total_pages;
        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let label = format!("定位起始页：读取第 {mid}/{total_pages} 页…");
            let page = get_target_page(
                app, bili, progress, uid, mid, actual_ps, &mut cache, &mut last_request, preview, cached_bvids, start_ts, end_ts, cancel, &label,
            ).await?;
            if !validate_target_page(&page, mid, count, actual_ps, &mut issues) { located_ok = false; break; }
            let Some((oldest, _)) = page_bounds(&page) else { located_ok = false; break; };
            if oldest < end_ts {
                start_page = Some(mid);
                if mid == 1 { break; }
                hi = mid - 1;
            } else {
                lo = mid + 1;
            }
        }
        if located_ok {
            // Last page whose newest normal timestamp is >= start_ts.
            let mut lo = 1u32;
            let mut hi = total_pages;
            while lo <= hi {
                let mid = lo + (hi - lo) / 2;
                let label = format!("定位结束页：读取第 {mid}/{total_pages} 页…");
                let page = get_target_page(
                    app, bili, progress, uid, mid, actual_ps, &mut cache, &mut last_request, preview, cached_bvids, start_ts, end_ts, cancel, &label,
                ).await?;
                if !validate_target_page(&page, mid, count, actual_ps, &mut issues) { located_ok = false; break; }
                let Some((_, newest)) = page_bounds(&page) else { located_ok = false; break; };
                if newest >= start_ts {
                    end_page = Some(mid);
                    lo = mid + 1;
                } else {
                    hi = mid - 1;
                }
            }
        }
        if located_ok {
            if let (Some(s), Some(e)) = (start_page, end_page) {
                if s <= e {
                    for pn in s..=e {
                        let label = format!("读取本期候选页：第 {pn} 页（范围 {s}–{e}）…");
                        let page = get_target_page(
                            app, bili, progress, uid, pn, actual_ps, &mut cache, &mut last_request, preview, cached_bvids, start_ts, end_ts, cancel, &label,
                        ).await?;
                        if !validate_target_page(&page, pn, count, actual_ps, &mut issues) { located_ok = false; break; }
                    }
                }
            }
        }
    }
    let mut candidates_by_bvid: BTreeMap<String, SpaceItem> = BTreeMap::new();
    for page in cache.values() {
        for item in page.pinned.iter().chain(page.normal.iter()) {
            if detail_in_range(item.created, start_ts, end_ts) {
                candidates_by_bvid.entry(item.bvid.clone()).or_insert_with(|| item.clone());
            }
        }
    }
    let mut candidates: Vec<SpaceItem> = candidates_by_bvid.into_values().collect();
    candidates.sort_by(|a, b| b.created.cmp(&a.created).then(a.bvid.cmp(&b.bvid)));
    let pages_read = cache.len() as u32;
    progress.stage = "pages".into();
    progress.pages_scanned = pages_read;
    progress.reported_total = count;
    progress.raw_count = candidates.len() as u64;
    progress.message = format!(
        "定位完成：本期候选 {} 条（目标页 {:?}–{:?}，实际读取 {} 个列表页）…",
        candidates.len(), start_page, end_page, pages_read
    );
    emit(app, progress);
    if !located_ok && issues.is_empty() {
        issues.push("本期范围未确认".into());
    }
    Ok(TargetListing { candidates, issues, reported_total: count, pages_read })
}

/// v0.5 target-date scan: locate the requested Beijing interval by binary
/// searching the descending-by-created space pages, read only intersecting
/// pages (plus pinned posts), verify detail/pubdate only for list-date
/// candidates, then persist those whose authoritative pubdate is in range.
pub async fn scan_creator(
    app: &AppHandle,
    db: &Mutex<Connection>,
    bili: &BiliClient,
    scan_id: &str,
    cancel: &AtomicBool,
    uid: u64,
    year: i32,
    month: Option<u8>,
    root_input: &str,
) -> Result<JobSnapshot, String> {
    if uid == 0 {
        return Err("UID 必须大于 0".into());
    }
    let scan_id = if scan_id.trim().is_empty() { uuid::Uuid::new_v4().to_string() } else { scan_id.trim().to_string() };
    let (start_ts, end_ts) = beijing_range(year, month)?;
    if cancel.load(Ordering::SeqCst) {
        return Err(SCAN_CANCELLED.to_string());
    }
    let preview = ScanPreviewEmitter::new(app, &scan_id);
    let now = db::now_ts();
    // v0.4 first screen: query only local cache and emit before any directory
    // check, network request or full-scan preparation. Cached rows are only a
    // preview and are always re-verified below.
    let cached_previews = match db.lock() {
        Ok(conn) => db::list_cached_previews(&conn, "anonymous", uid, start_ts, end_ts).unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let cached_bvids: BTreeSet<String> = cached_previews.iter().map(|c| c.bvid.clone()).collect();
    preview.emit(
        "cache",
        Some(now),
        cached_previews.iter().map(|c| cached_preview_row(c, now)).collect(),
    );
    if cancel.load(Ordering::SeqCst) {
        return Err(SCAN_CANCELLED.to_string());
    }
    let root = normalize_root(root_input)?;
    let root_text = root.to_string_lossy().to_string();
    let job_id = uuid::Uuid::new_v4().to_string();
    let mut progress = ScanProgress {
        scan_id: scan_id.clone(),
        stage: "creator".into(),
        message: "确认 UP 主账号…".into(),
        pages_scanned: 0,
        reported_total: 0,
        raw_count: 0,
        verified: 0,
        to_verify: 0,
        included: 0,
    };
    emit(app, &progress);
    let creator = retry_api(app, &mut progress, cancel, || bili.resolve_creator(uid))
        .await
        .map_err(scan_api_error)?;
    if cancel.load(Ordering::SeqCst) {
        return Err(SCAN_CANCELLED.to_string());
    }

    let listing = target_date_listing(
        app, bili, &mut progress, uid, start_ts, end_ts, &preview, &cached_bvids, cancel,
    ).await.map_err(scan_api_error)?;
    if cancel.load(Ordering::SeqCst) {
        return Err(SCAN_CANCELLED.to_string());
    }
    let mut issues: Vec<String> = listing.issues;
    let own_candidates: Vec<SpaceItem> = listing.candidates;
    let mut collab_excluded = 0i64;
    let mut own_count = 0i64;

    // Only list-date candidates enter detail verification. No other page or
    // out-of-range item is requested through /view.
    let initial_indices: Vec<usize> = (0..own_candidates.len()).collect();
    let detail_progress = DetailProgress::new(app, &progress, initial_indices.len() as u64);
    if initial_indices.is_empty() {
        detail_progress.emit("details", "本期候选 0 条，无需请求详情…".into());
    } else {
        detail_progress.emit_progress("逐条核实本期候选详情与分 P");
    }
    let stop = AtomicBool::new(false);
    let mut details_by_idx: Vec<Option<VideoDetail>> = vec![None; own_candidates.len()];
    let mut attempted = vec![false; own_candidates.len()];

    let outcomes = fetch_detail_batch(
        bili, db, &own_candidates, initial_indices, uid, start_ts, end_ts, &detail_progress, &preview, &stop, cancel,
    ).await;
    ingest_detail_outcomes(outcomes, &own_candidates, &mut details_by_idx, &mut attempted, &mut issues);
    if cancel.load(Ordering::SeqCst) {
        return Err(SCAN_CANCELLED.to_string());
    }

    let mut included: Vec<DetailEntry> = Vec::new();
    for (item, detail) in own_candidates.iter().zip(details_by_idx.iter()) {
        let Some(detail) = detail else {
            // A missing detail means an issue was recorded above; this item
            // remains unclassified and the scan is marked incomplete.
            continue;
        };
        if detail.owner_mid != uid {
            collab_excluded += 1;
            continue;
        }
        own_count += 1;
        if detail.pubdate <= 0 || detail.title.is_empty() {
            issues.push(format!("{} 的详情缺少关键字段（发布时间或标题），已标为待核实", item.bvid));
            continue;
        }
        if detail_in_range(detail.pubdate, start_ts, end_ts) {
            included.push(DetailEntry { detail: detail.clone(), list_created: item.created });
        }
    }
    let verified_count = details_by_idx.iter().filter(|detail| detail.is_some()).count() as u64;
    let total_scheduled = detail_progress.to_verify.load(Ordering::SeqCst);
    included.sort_by(|a, b| a.detail.pubdate.cmp(&b.detail.pubdate).then(a.detail.bvid.cmp(&b.detail.bvid)));

    let scan_complete = issues.is_empty();
    let state = if scan_complete { "preview" } else { "incomplete" };
    let now = db::now_ts();
    let issues_text = if issues.is_empty() {
        None
    } else {
        let joined = issues.join("；");
        Some(if joined.chars().count() > 1500 { format!("{}…", joined.chars().take(1500).collect::<String>()) } else { joined })
    };
    {
        if cancel.load(Ordering::SeqCst) {
            return Err(SCAN_CANCELLED.to_string());
        }
        let mut guard = db.lock().map_err(|_| "数据库锁异常".to_string())?;
        let root_id = db::put_root(&guard, &root_text)?;
        let tx = guard.transaction().map_err(db::db_err)?;
        tx.execute(
            "INSERT INTO jobs(job_id,uid,creator_name,creator_face,year,month,start_ts,end_ts,root,root_id,state,scan_complete,issues,reported_total,raw_count,own_count,collab_excluded,pages_scanned,created_at,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?19)",
            params![
                job_id, uid, creator.name, creator.avatar, year, month.map(|m| m as i64), start_ts, end_ts,
                root_text, root_id, state, scan_complete as i64, issues_text,
                listing.reported_total as i64, own_candidates.len() as i64, own_count, collab_excluded,
                listing.pages_read as i64, now
            ],
        ).map_err(db::db_err)?;
        for entry in &included {
            let d = &entry.detail;
            let page_url = format!("https://www.bilibili.com/video/{}/", d.bvid);
            let parse_error: Option<String> = if !d.pages_known || d.pages.is_empty() {
                Some("稿件详情没有返回可用的分 P 列表".into())
            } else {
                None
            };
            let part_count = d.pages.len() as i64;
            tx.execute(
                "INSERT INTO videos(job_id,bvid,title,pubdate,owner_uid,owner_name,page_url,part_count,parse_error,aid,cover,duration,list_created)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                params![
                    job_id, d.bvid, d.title, d.pubdate, d.owner_mid as i64, d.owner_name, page_url,
                    part_count, parse_error, d.aid as i64, d.cover, d.duration as i64, entry.list_created
                ],
            ).map_err(db::db_err)?;
            if parse_error.is_none() {
                for p in &d.pages {
                    let p_url = if d.pages.len() > 1 {
                        format!("{page_url}?p={}", p.page)
                    } else {
                        page_url.clone()
                    };
                    tx.execute(
                        "INSERT INTO parts(job_id,bvid,cid,p_index,part_title,page_url,duration,status,updated_at)
                         VALUES (?1,?2,?3,?4,?5,?6,?7,'pending',?8)",
                        params![job_id, d.bvid, p.cid as i64, p.page as i64, if p.part.is_empty() { &d.title } else { &p.part }, p_url, p.duration as i64, now],
                    ).map_err(db::db_err)?;
                }
            }
        }
        tx.commit().map_err(db::db_err)?;
        progress.stage = "done".into();
        progress.verified = verified_count;
        progress.to_verify = total_scheduled;
        progress.included = included.len() as u64;
        progress.message = if scan_complete {
            format!(
                "扫描完成：本期 {} 条投稿，共 {} 个文件（核实详情 {} 条）",
                included.len(),
                included.iter().map(|e| e.detail.pages.len()).sum::<usize>(),
                verified_count
            )
        } else {
            "扫描完成，但清单不完整，自动下载已锁定，请重试".into()
        };
        emit(app, &progress);
        let speed = 0;
        db::snapshot_with_speed(&guard, &job_id, speed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beijing_boundaries_are_half_open_and_include_leap_day() {
        // 2026 full year: [2026-01-01 00:00 +08, 2027-01-01 00:00 +08)
        let (s, e) = beijing_range(2026, None).unwrap();
        assert_eq!(db::datetime_text(s), "2026-01-01 00:00:00");
        assert_eq!(db::datetime_text(e), "2027-01-01 00:00:00");
        let (s, e) = beijing_range(2026, Some(12)).unwrap();
        assert_eq!(db::datetime_text(s), "2026-12-01 00:00:00");
        assert_eq!(db::datetime_text(e), "2027-01-01 00:00:00");
        let (s, e) = beijing_range(2024, Some(2)).unwrap();
        assert_eq!(db::datetime_text(s), "2024-02-01 00:00:00");
        assert_eq!(db::datetime_text(e), "2024-03-01 00:00:00");
        // 2024-02-29 23:59:59 Beijing is inside; 2024-03-01 00:00:00 is outside.
        let t = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap().and_hms_opt(23, 59, 59).unwrap().and_utc().timestamp() - BEIJING_OFFSET;
        assert!(t >= s && t < e);
        assert_eq!(e, t + 1);
    }

    #[test]
    fn rejects_bad_ranges() {
        assert!(beijing_range(2008, None).is_err());
        assert!(beijing_range(2026, Some(0)).is_err());
        assert!(beijing_range(2026, Some(13)).is_err());
    }

    #[test]
    fn detail_range_is_half_open_in_beijing_seconds() {
        let (start, end) = beijing_range(2024, Some(2)).unwrap();
        assert!(!detail_in_range(start - 1, start, end));
        assert!(detail_in_range(start, start, end));
        assert!(detail_in_range(end - 1, start, end));
        assert!(!detail_in_range(end, start, end));
    }

    #[tokio::test]
    async fn cancellation_interrupts_scan_backoff_promptly() {
        let cancel = Arc::new(AtomicBool::new(false));
        let setter = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            setter.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        assert!(wait_or_scan_cancel(&cancel, Duration::from_secs(30)).await);
        assert!(started.elapsed() < Duration::from_secs(2));
        let already = AtomicBool::new(true);
        assert!(wait_or_scan_cancel(&already, Duration::from_secs(1)).await);
    }

    fn scan_item(bvid: &str, created: i64) -> SpaceItem {
        SpaceItem { bvid: bvid.into(), title: "t".into(), created, author: "a".into(), mid: 7, length: "0:01".into() }
    }

    #[test]
    fn pinned_prefix_is_separated_and_does_not_affect_page_bounds() {
        let raw = SpacePage {
            pn: 1, ps: 40, count: 4,
            items: vec![scan_item("pin", 100), scan_item("newest", 300), scan_item("middle", 200), scan_item("oldest", 150)],
        };
        let page = analyze_page(&raw, true);
        assert!(page.order_ok);
        assert_eq!(page.pinned.iter().map(|i| i.bvid.as_str()).collect::<Vec<_>>(), vec!["pin"]);
        assert_eq!(page.normal.iter().map(|i| i.bvid.as_str()).collect::<Vec<_>>(), vec!["newest", "middle", "oldest"]);
        assert_eq!(page_bounds(&page), Some((150, 300)));
    }

    #[test]
    fn missing_dates_and_out_of_order_normal_pages_are_flagged() {
        let reordered = SpacePage { pn: 2, ps: 40, count: 3, items: vec![scan_item("a", 100), scan_item("b", 200), scan_item("c", 50)] };
        assert!(!analyze_page(&reordered, false).order_ok);
        let missing = SpacePage { pn: 2, ps: 40, count: 3, items: vec![scan_item("a", 300), scan_item("b", 0), scan_item("c", 100)] };
        assert!(!analyze_page(&missing, false).order_ok);
        let equal_seconds = SpacePage { pn: 2, ps: 40, count: 2, items: vec![scan_item("a", 100), scan_item("b", 100)] };
        assert!(analyze_page(&equal_seconds, false).order_ok);
    }
}
