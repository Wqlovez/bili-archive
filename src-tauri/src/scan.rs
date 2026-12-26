//! Two-pass space scan, per-video detail verification and preview persistence.

use crate::bili::{BiliClient, BiliError, SpaceItem, VideoDetail};
use crate::db;
use crate::model::{JobSnapshot, ScanProgress};
use chrono::NaiveDate;
use futures_util::stream::{self, StreamExt};
use rusqlite::{params, Connection};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

const PAGE_SIZE: u32 = 40;
const BEIJING_OFFSET: i64 = 8 * 3600;
/// Space listing is the most rate-sensitive endpoint, so page pacing is kept
/// deliberately conservative. Speed comes from bounded detail concurrency and
/// pacing, never from skipping required detail verification or pagination.
const PAGE_DELAY_MS: u64 = 1300;
const ROUND_DELAY_MS: u64 = 1200;
const DETAIL_WORKERS: usize = 3;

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

struct ListingRound {
    pages: u32,
    count: u64,
    items: BTreeMap<String, SpaceItem>,
    issues: Vec<String>,
}

struct DetailEntry {
    detail: VideoDetail,
    list_created: i64,
}

fn detail_in_range(pubdate: i64, start_ts: i64, end_ts: i64) -> bool {
    pubdate >= start_ts && pubdate < end_ts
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
    stop: &AtomicBool,
) -> Vec<DetailOutcome> {
    let jobs = indices.into_iter().map(|idx| {
        let bvid = candidates[idx].bvid.clone();
        let detail_progress = detail_progress.clone();
        async move {
            if stop.load(Ordering::SeqCst) {
                return DetailOutcome { idx, result: None, skipped: true };
            }
            // The cache is written for future preview use only; it never
            // replaces the mandatory detail verification in this scan.
            let mut retry = 0usize;
            let detail_result: Result<VideoDetail, BiliError> = loop {
                if stop.load(Ordering::SeqCst) {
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
                        tokio::time::sleep(Duration::from_secs(wait)).await;
                    }
                }
            };
            if let Ok(detail) = &detail_result {
                detail_progress.verified.fetch_add(1, Ordering::SeqCst);
                if detail.owner_mid == uid && detail_in_range(detail.pubdate, start_ts, end_ts) {
                    detail_progress.included.fetch_add(1, Ordering::SeqCst);
                }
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
    mut op: F,
) -> Result<T, BiliError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, BiliError>>,
{
    let mut retry = 0usize;
    loop {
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
                tokio::time::sleep(Duration::from_secs(wait)).await;
            }
        }
    }
}

async fn listing_round(
    app: &AppHandle,
    bili: &BiliClient,
    progress: &mut ScanProgress,
    uid: u64,
    round: u32,
) -> Result<ListingRound, BiliError> {
    let mut issues = Vec::new();
    progress.stage = "pages".into();
    progress.message = if round == 1 { "读取投稿第 1 页…".into() } else { "复查：重新读取投稿第 1 页…".into() };
    emit(app, progress);
    let first = retry_api(app, progress, || bili.space_page(uid, 1, PAGE_SIZE)).await?;
    let count = first.count;
    let total_pages = if count == 0 { 1 } else { ((count + PAGE_SIZE as u64 - 1) / PAGE_SIZE as u64) as u32 };
    if first.pn != 1 {
        issues.push(format!("首页页码异常（返回 {}）", first.pn));
    }
    if first.ps != PAGE_SIZE && first.ps != 0 {
        issues.push(format!("每页数量被平台改为 {}（期望 {PAGE_SIZE}）", first.ps));
    }
    let mut items: BTreeMap<String, SpaceItem> = BTreeMap::new();
    let mut duplicates = 0u32;
    for pn in 1..=total_pages {
        let page = if pn == 1 {
            first.clone()
        } else {
            progress.stage = "pages".into();
            progress.message = format!(
                "{}：读取投稿第 {pn}/{total_pages} 页（已读 {} 条）…",
                if round == 1 { "扫描" } else { "复查" },
                items.len()
            );
            emit(app, progress);
            tokio::time::sleep(Duration::from_millis(PAGE_DELAY_MS)).await;
            retry_api(app, progress, || bili.space_page(uid, pn, PAGE_SIZE)).await?
        };
        if page.pn != pn {
            issues.push(format!("第 {pn} 页页码不符（返回 {}）", page.pn));
        }
        if page.count != count {
            issues.push(format!("第 {pn} 页总数发生变化（{count} → {}）", page.count));
        }
        if page.items.is_empty() && pn < total_pages {
            issues.push(format!("第 {pn} 页异常为空，但平台报告共 {count} 条"));
        }
        for item in page.items {
            if items.contains_key(&item.bvid) {
                duplicates += 1;
            } else {
                items.insert(item.bvid.clone(), item);
            }
        }
        progress.pages_scanned = progress.pages_scanned.max(if round == 1 { pn } else { pn });
        progress.raw_count = items.len() as u64;
        progress.reported_total = count;
        emit(app, progress);
    }
    if items.len() as u64 != count {
        issues.push(format!(
            "平台报告 {count} 条，逐页去重后得到 {} 条（相差 {} 条）",
            items.len(),
            count as i64 - items.len() as i64
        ));
    }
    if duplicates > 0 {
        issues.push(format!("列表中出现 {duplicates} 条重复 BVID"));
    }
    progress.pages_scanned = total_pages;
    progress.raw_count = items.len() as u64;
    progress.reported_total = count;
    Ok(ListingRound { pages: total_pages, count, items, issues })
}

/// Scan all visible uploads (including collaborative submissions where the
/// target UID is only a participant), then verify owner, original pubdate and
/// pages via /view for every candidate. The list timestamp is only an ordering
/// hint. Persist posts by the authoritative Beijing pubdate in the half-open range.
pub async fn scan_creator(
    app: &AppHandle,
    db: &Mutex<Connection>,
    bili: &BiliClient,
    uid: u64,
    year: i32,
    month: Option<u8>,
    root_input: &str,
) -> Result<JobSnapshot, String> {
    if uid == 0 {
        return Err("UID 必须大于 0".into());
    }
    let (start_ts, end_ts) = beijing_range(year, month)?;
    let root = normalize_root(root_input)?;
    let root_text = root.to_string_lossy().to_string();
    let job_id = uuid::Uuid::new_v4().to_string();
    let mut progress = ScanProgress {
        scan_id: job_id.clone(),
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
    let creator = retry_api(app, &mut progress, || bili.resolve_creator(uid))
        .await
        .map_err(|e| e.user_message())?;

    // Round 1: read every page to an explicit end.
    let round1 = listing_round(app, bili, &mut progress, uid, 1)
        .await
        .map_err(|e| e.user_message())?;
    let mut issues: Vec<String> = Vec::new();
    issues.extend(round1.issues.iter().cloned());

    // Round 2: without a server snapshot, compare the complete deduplicated ID set.
    tokio::time::sleep(Duration::from_millis(ROUND_DELAY_MS)).await;
    let round2_result = listing_round(app, bili, &mut progress, uid, 2).await;
    let mut all_items: BTreeMap<String, SpaceItem> = round1.items.clone();
    match round2_result {
        Ok(round2) => {
            issues.extend(round2.issues.iter().cloned());
            if round2.count != round1.count {
                issues.push(format!("两轮扫描总数不一致（{} → {}）", round1.count, round2.count));
            }
            let set1: BTreeSet<&String> = round1.items.keys().collect();
            let set2: BTreeSet<&String> = round2.items.keys().collect();
            let only1: Vec<&String> = set1.difference(&set2).copied().collect();
            let only2: Vec<&String> = set2.difference(&set1).copied().collect();
            if !only1.is_empty() || !only2.is_empty() {
                issues.push(format!(
                    "两轮投稿 ID 集合不一致（首轮独有 {} 条，复查独有 {} 条）",
                    only1.len(), only2.len()
                ));
                if let Some(b) = only1.first() {
                    issues.push(format!("首轮独有示例：{b}"));
                }
                if let Some(b) = only2.first() {
                    issues.push(format!("复查独有示例：{b}"));
                }
            }
            for (b, item) in round2.items {
                all_items.entry(b).or_insert(item);
            }
        }
        Err(e) => issues.push(format!("复查轮未完成：{}", e.user_message())),
    }

    // Own uploads only. `mid` in vlist is the uploader; rows belonging to other
    // uploaders are collaborations and are intentionally not downloaded.
    let mut own_candidates: Vec<SpaceItem> = all_items
        .values()
        .filter(|i| i.mid == uid || i.mid == 0)
        .cloned()
        .collect();
    own_candidates.sort_by(|a, b| b.created.cmp(&a.created).then(a.bvid.cmp(&b.bvid)));
    let mut collab_excluded = all_items.len() as i64 - own_candidates.len() as i64;
    let mut own_count = own_candidates.iter().filter(|item| item.mid == uid).count() as i64;

    // v0.3 technical plan: the list `created` field has no equivalence
    // guarantee for the original pubdate. It may order work, but every
    // candidate must be verified via details before it can be classified.
    let initial_indices: Vec<usize> = (0..own_candidates.len()).collect();
    let detail_progress = DetailProgress::new(app, &progress, initial_indices.len() as u64);
    detail_progress.emit_progress("逐条核实详情与分 P");
    let stop = AtomicBool::new(false);
    let mut details_by_idx: Vec<Option<VideoDetail>> = vec![None; own_candidates.len()];
    let mut attempted = vec![false; own_candidates.len()];

    let outcomes = fetch_detail_batch(
        bili, db, &own_candidates, initial_indices, uid, start_ts, end_ts, &detail_progress, &stop,
    ).await;
    ingest_detail_outcomes(outcomes, &own_candidates, &mut details_by_idx, &mut attempted, &mut issues);

    let mut included: Vec<DetailEntry> = Vec::new();
    for (item, detail) in own_candidates.iter().zip(details_by_idx.iter()) {
        let Some(detail) = detail else {
            // A missing detail means an issue was recorded above; this item
            // remains unclassified and the scan is marked incomplete.
            continue;
        };
        if detail.owner_mid != uid {
            if item.mid == uid {
                own_count -= 1;
            }
            collab_excluded += 1;
            continue;
        }
        if item.mid == 0 {
            own_count += 1;
        }
        if detail.pubdate <= 0 || detail.title.is_empty() {
            issues.push(format!("{} 的详情缺少关键字段（发布时间或标题），已标为待核实", item.bvid));
            continue;
        }
        if detail_in_range(detail.pubdate, start_ts, end_ts) {
            included.push(DetailEntry { detail: detail.clone(), list_created: item.created });
        }
    }
    own_count = own_count.max(0);
    collab_excluded = collab_excluded.max(0);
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
        let mut guard = db.lock().map_err(|_| "数据库锁异常".to_string())?;
        let root_id = db::put_root(&guard, &root_text)?;
        let tx = guard.transaction().map_err(db::db_err)?;
        tx.execute(
            "INSERT INTO jobs(job_id,uid,creator_name,creator_face,year,month,start_ts,end_ts,root,root_id,state,scan_complete,issues,reported_total,raw_count,own_count,collab_excluded,pages_scanned,created_at,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?19)",
            params![
                job_id, uid, creator.name, creator.avatar, year, month.map(|m| m as i64), start_ts, end_ts,
                root_text, root_id, state, scan_complete as i64, issues_text,
                round1.count as i64, round1.items.len() as i64, own_count, collab_excluded,
                round1.pages as i64, now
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
}
