use crate::bili::VideoDetail;
use crate::model::*;
use chrono::{DateTime, FixedOffset, Utc};
use rusqlite::{params, Connection, OptionalExtension};

pub fn db_err(e: rusqlite::Error) -> String {
    format!("本地数据库错误：{e}")
}

pub fn now_ts() -> i64 {
    Utc::now().timestamp()
}

pub fn open_db(path: &std::path::Path) -> Result<Connection, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("无法创建数据目录：{e}"))?;
    }
    let conn = Connection::open(path).map_err(db_err)?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(db_err)?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL;")
        .map_err(db_err)?;
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS roots (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            path TEXT NOT NULL UNIQUE COLLATE NOCASE,
            created_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS jobs (
            job_id TEXT PRIMARY KEY,
            uid INTEGER NOT NULL,
            creator_name TEXT NOT NULL,
            creator_face TEXT NOT NULL DEFAULT '',
            year INTEGER NOT NULL,
            month INTEGER,
            start_ts INTEGER NOT NULL,
            end_ts INTEGER NOT NULL,
            root TEXT NOT NULL DEFAULT '',
            root_id INTEGER,
            state TEXT NOT NULL,
            scan_complete INTEGER NOT NULL DEFAULT 0,
            issues TEXT,
            mode TEXT,
            min_quality INTEGER NOT NULL DEFAULT 0,
            upgrade_existing INTEGER NOT NULL DEFAULT 0,
            manifest_path TEXT,
            manifest_version INTEGER NOT NULL DEFAULT 0,
            manifest_pending INTEGER NOT NULL DEFAULT 0,
            last_error TEXT,
            reported_total INTEGER NOT NULL DEFAULT 0,
            raw_count INTEGER NOT NULL DEFAULT 0,
            own_count INTEGER NOT NULL DEFAULT 0,
            collab_excluded INTEGER NOT NULL DEFAULT 0,
            pages_scanned INTEGER NOT NULL DEFAULT 0,
            revision INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS videos (
            job_id TEXT NOT NULL,
            bvid TEXT NOT NULL,
            title TEXT NOT NULL,
            pubdate INTEGER NOT NULL,
            owner_uid INTEGER NOT NULL,
            owner_name TEXT NOT NULL,
            page_url TEXT NOT NULL,
            part_count INTEGER NOT NULL DEFAULT 0,
            parse_error TEXT,
            aid INTEGER NOT NULL DEFAULT 0,
            cover TEXT NOT NULL DEFAULT '',
            duration INTEGER NOT NULL DEFAULT 0,
            list_created INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (job_id, bvid),
            FOREIGN KEY (job_id) REFERENCES jobs(job_id) ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS parts (
            job_id TEXT NOT NULL,
            bvid TEXT NOT NULL,
            cid INTEGER NOT NULL,
            p_index INTEGER NOT NULL,
            part_title TEXT NOT NULL,
            page_url TEXT NOT NULL,
            duration INTEGER NOT NULL DEFAULT 0,
            status TEXT NOT NULL DEFAULT 'pending',
            error TEXT,
            retry_count INTEGER NOT NULL DEFAULT 0,
            received_bytes INTEGER NOT NULL DEFAULT 0,
            total_bytes INTEGER NOT NULL DEFAULT 0,
            target_rel_path TEXT,
            media_quality TEXT,
            media_width INTEGER,
            media_height INTEGER,
            video_codec TEXT,
            audio_codec TEXT,
            file_size INTEGER,
            sha256 TEXT,
            video_track_id INTEGER,
            audio_track_id INTEGER,
            video_total_bytes INTEGER,
            audio_total_bytes INTEGER,
            target_quality TEXT,
            source_kind TEXT,
            quality_note TEXT,
            upgrade_result TEXT,
            video_fps REAL,
            video_bitrate INTEGER,
            audio_bitrate INTEGER,
            upgrade_candidate INTEGER NOT NULL DEFAULT 0,
            upgrade_old_json TEXT,
            upgrade_backup_path TEXT,
            updated_at INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (job_id, bvid, cid),
            FOREIGN KEY (job_id) REFERENCES jobs(job_id) ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS files (
            root_id INTEGER NOT NULL,
            bvid TEXT NOT NULL,
            cid INTEGER NOT NULL,
            rel_path TEXT NOT NULL COLLATE NOCASE,
            size INTEGER NOT NULL,
            sha256 TEXT NOT NULL,
            media_quality TEXT,
            media_width INTEGER,
            media_height INTEGER,
            video_codec TEXT,
            audio_codec TEXT,
            duration INTEGER,
            video_fps REAL,
            video_bitrate INTEGER,
            audio_bitrate INTEGER,
            source_kind TEXT,
            verified_at INTEGER NOT NULL,
            PRIMARY KEY (root_id, bvid, cid),
            UNIQUE (root_id, rel_path),
            FOREIGN KEY (root_id) REFERENCES roots(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_parts_job ON parts(job_id, bvid, cid);
        CREATE INDEX IF NOT EXISTS idx_jobs_created ON jobs(created_at DESC);
        CREATE TABLE IF NOT EXISTS video_detail_cache (
            bvid TEXT PRIMARY KEY,
            detail_json TEXT NOT NULL,
            fetched_at INTEGER NOT NULL,
            identity TEXT NOT NULL DEFAULT 'anonymous',
            owner_mid INTEGER,
            pubdate INTEGER,
            data_version INTEGER NOT NULL DEFAULT 0,
            schema_version INTEGER NOT NULL DEFAULT 1
        );
        "#,
    )
    .map_err(db_err)?;
    // Additive migrations for databases created by earlier v0.1 builds.
    ensure_column(&conn, "jobs", "min_quality", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(&conn, "jobs", "upgrade_existing", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(&conn, "jobs", "revision", "INTEGER NOT NULL DEFAULT 1")?;
    ensure_column(&conn, "parts", "target_quality", "TEXT")?;
    ensure_column(&conn, "parts", "source_kind", "TEXT")?;
    ensure_column(&conn, "parts", "quality_note", "TEXT")?;
    ensure_column(&conn, "parts", "upgrade_result", "TEXT")?;
    ensure_column(&conn, "parts", "video_fps", "REAL")?;
    ensure_column(&conn, "parts", "video_bitrate", "INTEGER")?;
    ensure_column(&conn, "parts", "audio_bitrate", "INTEGER")?;
    ensure_column(&conn, "parts", "upgrade_candidate", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(&conn, "parts", "upgrade_old_json", "TEXT")?;
    ensure_column(&conn, "parts", "upgrade_backup_path", "TEXT")?;
    ensure_column(&conn, "files", "video_fps", "REAL")?;
    ensure_column(&conn, "files", "video_bitrate", "INTEGER")?;
    ensure_column(&conn, "files", "audio_bitrate", "INTEGER")?;
    ensure_column(&conn, "files", "source_kind", "TEXT")?;
    ensure_column(&conn, "video_detail_cache", "identity", "TEXT NOT NULL DEFAULT 'anonymous'")?;
    ensure_column(&conn, "video_detail_cache", "owner_mid", "INTEGER")?;
    ensure_column(&conn, "video_detail_cache", "pubdate", "INTEGER")?;
    ensure_column(&conn, "video_detail_cache", "data_version", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(&conn, "video_detail_cache", "schema_version", "INTEGER NOT NULL DEFAULT 1")?;
    backfill_video_detail_cache(&conn)?;
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_video_detail_cache_scope ON video_detail_cache(identity, owner_mid, pubdate);",
    ).map_err(db_err)?;
    // Every write to a job (state, manifest, recovery marker, policy, etc.)
    // bumps its optimistic revision. The revision-only inner UPDATE does not
    // re-fire the trigger because NEW.revision = OLD.revision is then false.
    conn.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS trg_jobs_revision AFTER UPDATE ON jobs
         WHEN NEW.revision = OLD.revision
         BEGIN
             UPDATE jobs SET revision = OLD.revision + 1 WHERE job_id = NEW.job_id;
         END;",
    ).map_err(db_err)?;
    Ok(conn)
}

/// v0.4 cache scope/columns are additive. Old v0.1-v0.3 rows were only ever
/// written from the anonymous session, so reclaim their publisher/time fields
/// from detail_json and keep their original fetched_at. Unparseable rows are
/// left with NULL owner and therefore never shown across accounts.
fn backfill_video_detail_cache(conn: &Connection) -> Result<(), String> {
    let mut stmt = conn
        .prepare("SELECT bvid, detail_json FROM video_detail_cache WHERE owner_mid IS NULL OR pubdate IS NULL")
        .map_err(db_err)?;
    let rows: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    for (bvid, json) in rows {
        if let Ok(detail) = serde_json::from_str::<VideoDetail>(&json) {
            conn.execute(
                "UPDATE video_detail_cache SET identity='anonymous', owner_mid=?2, pubdate=?3, data_version=COALESCE(data_version,0), schema_version=COALESCE(schema_version,1) WHERE bvid=?1 AND owner_mid IS NULL",
                params![bvid, detail.owner_mid as i64, detail.pubdate],
            ).map_err(db_err)?;
        }
    }
    Ok(())
}

fn ensure_column(conn: &Connection, table: &str, column: &str, ddl: &str) -> Result<(), String> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})")).map_err(db_err)?;
    let exists = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(db_err)?
        .filter_map(Result::ok)
        .any(|name| name == column);
    if !exists {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} {ddl}"), [])
            .map_err(db_err)?;
    }
    Ok(())
}

pub fn recover_on_startup(conn: &Connection) -> Result<(), String> {
    let now = now_ts();
    conn.execute(
        "UPDATE jobs SET state='waiting_resume', last_error=COALESCE(last_error, '上次运行被中断，已保留断点，等待恢复'), updated_at=?1 WHERE state IN ('running','pausing')",
        params![now],
    )
    .map_err(db_err)?;
    conn.execute(
        "UPDATE parts SET status='paused', updated_at=?1 WHERE status IN ('downloading','verifying')",
        params![now],
    )
    .map_err(db_err)?;
    Ok(())
}

pub fn put_root(conn: &Connection, root: &str) -> Result<i64, String> {
    conn.execute(
        "INSERT OR IGNORE INTO roots(path, created_at) VALUES (?1, ?2)",
        params![root, now_ts()],
    )
    .map_err(db_err)?;
    conn.query_row("SELECT id FROM roots WHERE path=?1", params![root], |r| r.get(0))
        .map_err(db_err)
}

/// A cached public detail response avoids repeating the same /view request
/// when scanning overlapping months/years again. Entries expire quickly.
pub fn get_cached_video_detail(conn: &Connection, bvid: &str, now: i64, ttl_secs: i64) -> Option<VideoDetail> {
    let (json, fetched_at): (String, i64) = conn
        .query_row(
            "SELECT detail_json, fetched_at FROM video_detail_cache WHERE bvid=?1",
            params![bvid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()??;
    if fetched_at > now + 300 || now.saturating_sub(fetched_at) > ttl_secs {
        return None;
    }
    serde_json::from_str::<VideoDetail>(&json).ok()
}

pub fn put_cached_video_detail(conn: &Connection, bvid: &str, detail: &VideoDetail, now: i64) -> Result<(), String> {
    let json = serde_json::to_string(detail).map_err(|e| format!("详情缓存序列化失败：{e}"))?;
    conn.execute(
        "INSERT INTO video_detail_cache(bvid, detail_json, fetched_at, identity, owner_mid, pubdate, data_version, schema_version)
         VALUES (?1,?2,?3,'anonymous',?4,?5,0,1)
         ON CONFLICT(bvid) DO UPDATE SET detail_json=excluded.detail_json, fetched_at=excluded.fetched_at, identity='anonymous', owner_mid=excluded.owner_mid, pubdate=excluded.pubdate, data_version=0, schema_version=1",
        params![bvid, json, now, detail.owner_mid as i64, detail.pubdate],
    )
    .map_err(db_err)?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct CachedPreview {
    pub bvid: String,
    pub title: String,
    pub pubdate: i64,
    pub part_count: u32,
    pub fetched_at: i64,
}

/// v0.4 first-screen cache preview: same anonymous scope, publisher UID and
/// Beijing half-open interval, ordered by pubdate then BVID. This is only a
/// local preview; every row still goes through /view during this scan.
pub fn list_cached_previews(
    conn: &Connection, identity: &str, uid: u64, start_ts: i64, end_ts: i64,
) -> Result<Vec<CachedPreview>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT bvid, detail_json, fetched_at FROM video_detail_cache
             WHERE identity=?1 AND owner_mid=?2 AND pubdate>=?3 AND pubdate<?4
             ORDER BY pubdate ASC, bvid ASC",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![identity, uid as i64, start_ts, end_ts], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
        })
        .map_err(db_err)?;
    let mut out = Vec::new();
    for row in rows {
        let (bvid, json, fetched_at) = row.map_err(db_err)?;
        let Ok(detail) = serde_json::from_str::<VideoDetail>(&json) else { continue; };
        if detail.owner_mid != uid || detail.pubdate < start_ts || detail.pubdate >= end_ts {
            continue;
        }
        out.push(CachedPreview {
            bvid,
            title: detail.title.clone(),
            pubdate: detail.pubdate,
            part_count: detail.pages.len() as u32,
            fetched_at,
        });
    }
    Ok(out)
}

fn job_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Job> {
    Ok(Job {
        job_id: row.get("job_id")?,
        uid: row.get::<_, i64>("uid")? as u64,
        creator_name: row.get("creator_name")?,
        creator_face: row.get("creator_face")?,
        year: row.get("year")?,
        month: row.get::<_, Option<i64>>("month")?.map(|m| m as u8),
        start_ts: row.get("start_ts")?,
        end_ts: row.get("end_ts")?,
        root: row.get("root")?,
        root_id: row.get("root_id")?,
        state: row.get("state")?,
        scan_complete: row.get::<_, i64>("scan_complete")? != 0,
        issues: row.get("issues")?,
        mode: row.get("mode")?,
        min_quality: row.get::<_, i64>("min_quality")? as u32,
        upgrade_existing: row.get::<_, i64>("upgrade_existing")? != 0,
        manifest_path: row.get("manifest_path")?,
        manifest_version: row.get("manifest_version")?,
        manifest_pending: row.get::<_, i64>("manifest_pending")? != 0,
        last_error: row.get("last_error")?,
        reported_total: row.get::<_, i64>("reported_total")? as u64,
        raw_count: row.get::<_, i64>("raw_count")? as u64,
        own_count: row.get::<_, i64>("own_count")? as u64,
        collab_excluded: row.get::<_, i64>("collab_excluded")? as u64,
        pages_scanned: row.get::<_, i64>("pages_scanned")? as u32,
        revision: row.get::<_, i64>("revision")?,
        can_delete: false,
        blocked_reason: None,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

pub fn get_job(conn: &Connection, job_id: &str) -> Result<Job, String> {
    conn.query_row("SELECT * FROM jobs WHERE job_id=?1", params![job_id], job_from_row)
        .optional()
        .map_err(db_err)?
        .ok_or_else(|| "任务不存在或已被移除".to_string())
}

fn get_parts_conn(conn: &Connection, job_id: &str) -> Result<Vec<PartRecord>, String> {
    let mut stmt = conn
        .prepare(
            r#"SELECT p.job_id, p.bvid, p.cid, p.p_index, p.part_title, p.page_url, p.duration,
                      p.status, p.error, p.retry_count, p.received_bytes, p.total_bytes,
                      p.target_rel_path, p.media_quality, p.media_width, p.media_height,
                      p.video_codec, p.audio_codec, p.file_size, p.sha256,
                      p.video_track_id, p.audio_track_id, p.video_total_bytes, p.audio_total_bytes,
                      p.target_quality, p.source_kind, p.quality_note, p.upgrade_result,
                      p.video_fps, p.video_bitrate, p.audio_bitrate, p.upgrade_candidate,
                      p.upgrade_old_json, p.upgrade_backup_path,
                      v.title, v.pubdate, v.part_count
               FROM parts p JOIN videos v ON v.job_id=p.job_id AND v.bvid=p.bvid
               WHERE p.job_id=?1
               ORDER BY v.pubdate ASC, p.bvid ASC, p.p_index ASC"#,
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![job_id], |row| {
            Ok(PartRecord {
                job_id: row.get(0)?,
                bvid: row.get(1)?,
                cid: row.get::<_, i64>(2)? as u64,
                p_index: row.get::<_, i64>(3)? as u32,
                part_title: row.get(4)?,
                page_url: row.get(5)?,
                duration: row.get::<_, i64>(6)? as u64,
                status: row.get(7)?,
                error: row.get(8)?,
                retry_count: row.get(9)?,
                received_bytes: row.get(10)?,
                total_bytes: row.get(11)?,
                target_rel_path: row.get(12)?,
                media_quality: row.get(13)?,
                media_width: row.get::<_, Option<i64>>(14)?.map(|n| n as u32),
                media_height: row.get::<_, Option<i64>>(15)?.map(|n| n as u32),
                video_codec: row.get(16)?,
                audio_codec: row.get(17)?,
                file_size: row.get(18)?,
                sha256: row.get(19)?,
                video_track_id: row.get(20)?,
                audio_track_id: row.get(21)?,
                video_total_bytes: row.get(22)?,
                audio_total_bytes: row.get(23)?,
                target_quality: row.get(24)?,
                source_kind: row.get(25)?,
                quality_note: row.get(26)?,
                upgrade_result: row.get(27)?,
                video_fps: row.get(28)?,
                video_bitrate: row.get(29)?,
                audio_bitrate: row.get(30)?,
                upgrade_candidate: row.get::<_, i64>(31)? != 0,
                upgrade_old_json: row.get(32)?,
                upgrade_backup_path: row.get(33)?,
                title: row.get(34)?,
                pubdate: row.get(35)?,
                part_count: row.get::<_, i64>(36)? as u32,
            })
        })
        .map_err(db_err)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(db_err)?);
    }
    Ok(out)
}

pub fn get_parts(conn: &Connection, job_id: &str) -> Result<Vec<PartRecord>, String> {
    get_parts_conn(conn, job_id)
}

pub fn get_video_record(conn: &Connection, job_id: &str, bvid: &str) -> Result<VideoRecord, String> {
    conn.query_row(
        "SELECT job_id,bvid,title,pubdate,owner_uid,owner_name,page_url,part_count,parse_error,aid,cover,duration FROM videos WHERE job_id=?1 AND bvid=?2",
        params![job_id, bvid],
        |r| {
            Ok(VideoRecord {
                job_id: r.get(0)?,
                bvid: r.get(1)?,
                title: r.get(2)?,
                pubdate: r.get(3)?,
                owner_uid: r.get::<_, i64>(4)? as u64,
                owner_name: r.get(5)?,
                page_url: r.get(6)?,
                part_count: r.get::<_, i64>(7)? as u32,
                parse_error: r.get(8)?,
                aid: r.get::<_, i64>(9)? as u64,
                cover: r.get(10)?,
                duration: r.get::<_, i64>(11)? as u64,
            })
        },
    )
    .optional()
    .map_err(db_err)?
    .ok_or_else(|| "投稿记录不存在".to_string())
}

fn beijing(ts: i64, fmt: &str) -> String {
    let tz = FixedOffset::east_opt(8 * 3600).unwrap();
    match DateTime::<Utc>::from_timestamp(ts, 0) {
        Some(dt) => dt.with_timezone(&tz).format(fmt).to_string(),
        None => String::new(),
    }
}

pub fn date_text(ts: i64) -> String {
    beijing(ts, "%Y-%m-%d")
}
pub fn datetime_text(ts: i64) -> String {
    beijing(ts, "%Y-%m-%d %H:%M:%S")
}

fn part_view(rec: &PartRecord) -> PartView {
    PartView {
        cid: rec.cid,
        p_index: rec.p_index,
        part_title: rec.part_title.clone(),
        page_url: rec.page_url.clone(),
        duration: rec.duration,
        status: rec.status.clone(),
        error: rec.error.clone(),
        retry_count: rec.retry_count,
        received_bytes: rec.received_bytes,
        total_bytes: rec.total_bytes,
        relative_path: rec.target_rel_path.clone(),
        quality: rec.media_quality.clone(),
        media_width: rec.media_width,
        media_height: rec.media_height,
        video_codec: rec.video_codec.clone(),
        audio_codec: rec.audio_codec.clone(),
        file_size: rec.file_size,
        target_quality: rec.target_quality.clone(),
        source: rec.source_kind.clone(),
        quality_note: rec.quality_note.clone(),
        upgrade_result: rec.upgrade_result.clone(),
        video_fps: rec.video_fps,
        video_bitrate: rec.video_bitrate,
        audio_bitrate: rec.audio_bitrate,
    }
}

fn aggregate_video(video: &VideoRecord, parts: &[PartRecord]) -> VideoView {
    let total = parts.len() as u32;
    let mut success = 0u32;
    let mut reused = 0u32;
    let mut failed = 0u32;
    let mut restricted = 0u32;
    let mut cancelled = 0u32;
    let mut paused = 0u32;
    let mut pending = 0u32;
    let mut active = 0u32;
    let mut frac_sum = 0.0f64;
    let mut first_error: Option<String> = None;
    for p in parts {
        let frac = match p.status.as_str() {
            "done" => {
                success += 1;
                1.0
            }
            "reused" => {
                success += 1;
                reused += 1;
                1.0
            }
            "downloading" | "verifying" => {
                active += 1;
                if p.total_bytes > 0 {
                    (p.received_bytes as f64 / p.total_bytes as f64).clamp(0.0, 0.995)
                } else {
                    0.0
                }
            }
            "failed" => {
                failed += 1;
                if first_error.is_none() {
                    first_error = Some(p.error.clone().unwrap_or_else(|| "下载失败".into()));
                }
                if p.total_bytes > 0 {
                    (p.received_bytes as f64 / p.total_bytes as f64).clamp(0.0, 0.99)
                } else {
                    0.0
                }
            }
            "restricted" => {
                restricted += 1;
                if first_error.is_none() {
                    first_error = Some(p.error.clone().unwrap_or_else(|| "来源受限".into()));
                }
                0.0
            }
            "cancelled" => {
                cancelled += 1;
                0.0
            }
            "paused" => {
                paused += 1;
                if p.total_bytes > 0 {
                    (p.received_bytes as f64 / p.total_bytes as f64).clamp(0.0, 0.995)
                } else {
                    0.0
                }
            }
            _ => {
                pending += 1;
                0.0
            }
        };
        frac_sum += frac;
    }
    let all_success = total > 0 && success == total;
    let progress = if all_success {
        100.0
    } else if total == 0 {
        0.0
    } else {
        (frac_sum / total as f64 * 100.0).clamp(0.0, 99.9)
    };
    let mut state;
    let mut label;
    let mut explanation;
    if let Some(err) = &video.parse_error {
        state = "parse_error".into();
        label = "待核实".into();
        explanation = format!("无法列举分 P：{err}");
    } else if active > 0 {
        state = "downloading".into();
        label = "下载中".into();
        explanation = format!("已完成 {success}/{total} 个分 P");
    } else if all_success {
        state = "done".into();
        label = "已完成".into();
        explanation = if reused == total {
            "校验通过（校验复用已有文件）".into()
        } else if reused > 0 {
            format!("校验通过（其中 {reused} 个为校验复用）")
        } else {
            "全部文件校验通过".into()
        };
    } else if total == 0 {
        state = "pending".into();
        label = "等待中".into();
        explanation = String::new();
    } else if success > 0 {
        if failed > 0 || restricted > 0 || cancelled > 0 {
            state = "partial".into();
            label = format!("部分完成 {success}/{total}");
            explanation = first_error.unwrap_or_else(|| format!("已完成 {success}/{total} 个分 P"));
        } else {
            state = if paused > 0 { "paused".into() } else { "pending".into() };
            label = if paused > 0 { "已暂停".into() } else { "等待中".into() };
            explanation = format!("已完成 {success}/{total} 个分 P");
        }
    } else if failed > 0 && pending == 0 && paused == 0 && cancelled == 0 {
        state = "failed".into();
        label = "失败".into();
        explanation = first_error.unwrap_or_else(|| "下载失败".into());
    } else if restricted > 0 && failed == 0 && pending == 0 && paused == 0 && cancelled == 0 {
        state = "restricted".into();
        label = "受限".into();
        explanation = first_error.unwrap_or_else(|| "来源受限".into());
    } else if cancelled > 0 && pending == 0 && paused == 0 && failed == 0 && restricted == 0 {
        state = "cancelled".into();
        label = "已取消".into();
        explanation = "用户已取消".into();
    } else if paused > 0 {
        state = "paused".into();
        label = "已暂停".into();
        explanation = "已暂停，等待继续".into();
    } else if pending > 0 {
        state = "pending".into();
        label = "等待中".into();
        explanation = String::new();
    } else {
        state = "failed".into();
        label = "失败".into();
        explanation = first_error.unwrap_or_else(|| "下载失败".into());
    }
    VideoView {
        bvid: video.bvid.clone(),
        title: video.title.clone(),
        pubdate: video.pubdate,
        date_text: date_text(video.pubdate),
        datetime_text: datetime_text(video.pubdate),
        page_url: video.page_url.clone(),
        part_count: video.part_count,
        parse_error: video.parse_error.clone(),
        state,
        status_label: label,
        progress: (progress * 10.0).round() / 10.0,
        completed_parts: success,
        failed_parts: failed,
        restricted_parts: restricted,
        explanation,
        parts: parts.iter().map(part_view).collect(),
    }
}

pub fn summary_from(job: &Job, parts: &[PartRecord], speed_bps: u64) -> Summary {
    let mut s = Summary { speed_bps, ..Default::default() };
    s.total_parts = parts.len() as u32;
    for (i, p) in parts.iter().enumerate() {
        s.total_bytes += p.total_bytes;
        s.received_bytes += p.received_bytes;
        match p.status.as_str() {
            "done" => {
                s.done_parts += 1;
                s.processed_parts += 1;
            }
            "reused" => {
                s.reused_parts += 1;
                s.processed_parts += 1;
            }
            "failed" => {
                s.failed_parts += 1;
                s.processed_parts += 1;
            }
            "restricted" => {
                s.restricted_parts += 1;
                s.processed_parts += 1;
            }
            "cancelled" => {
                s.cancelled_parts += 1;
                s.processed_parts += 1;
            }
            _ => {}
        }
        let active = p.status == "downloading" || p.status == "verifying";
        if s.active_index.is_none() && active {
            s.active_index = Some((i + 1) as u32);
            s.active_bvid = Some(p.bvid.clone());
            s.active_cid = Some(p.cid);
        }
        if !matches!(p.status.as_str(), "done" | "reused" | "failed" | "restricted" | "cancelled") {
            s.pending_parts += 1;
        }
        if job.min_quality > 0
            && matches!(p.status.as_str(), "done" | "reused")
            && !part_meets_min_quality(p, job.min_quality)
        {
            s.below_target_parts += 1;
        }
    }
    s.total_videos = 0;
    s
}

/// Short side is rotation-independent: 1080×1920 and 1920×1080 both meet a
/// 1080P minimum. Unknown dimensions never count as meeting a minimum.
pub fn part_meets_min_quality(p: &PartRecord, min_quality: u32) -> bool {
    if min_quality == 0 {
        return true;
    }
    match (p.media_width, p.media_height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => w.min(h) >= min_quality,
        _ => false,
    }
}

pub fn snapshot_with_speed(conn: &Connection, job_id: &str, speed_bps: u64) -> Result<JobSnapshot, String> {
    let job = get_job(conn, job_id)?;
    let parts = get_parts_conn(conn, job_id)?;
    let mut vstmt = conn
        .prepare("SELECT job_id,bvid,title,pubdate,owner_uid,owner_name,page_url,part_count,parse_error,aid,cover,duration FROM videos WHERE job_id=?1 ORDER BY pubdate ASC, bvid ASC")
        .map_err(db_err)?;
    let mut videos: Vec<VideoRecord> = vstmt
        .query_map(params![job_id], |r| {
            Ok(VideoRecord {
                job_id: r.get(0)?,
                bvid: r.get(1)?,
                title: r.get(2)?,
                pubdate: r.get(3)?,
                owner_uid: r.get::<_, i64>(4)? as u64,
                owner_name: r.get(5)?,
                page_url: r.get(6)?,
                part_count: r.get::<_, i64>(7)? as u32,
                parse_error: r.get(8)?,
                aid: r.get::<_, i64>(9)? as u64,
                cover: r.get(10)?,
                duration: r.get::<_, i64>(11)? as u64,
            })
        })
        .map_err(db_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_err)?;
    let mut views = Vec::new();
    for v in &videos {
        let vp: Vec<PartRecord> = parts.iter().filter(|p| p.bvid == v.bvid).cloned().collect();
        views.push(aggregate_video(v, &vp));
    }
    let mut summary = summary_from(&job, &parts, speed_bps);
    summary.total_videos = videos.len() as u32;
    videos.clear();
    Ok(JobSnapshot { job, videos: views, summary })
}

pub fn snapshot(conn: &Connection, job_id: &str) -> Result<JobSnapshot, String> {
    snapshot_with_speed(conn, job_id, 0)
}

pub fn list_overviews(conn: &Connection) -> Result<Vec<JobOverview>, String> {
    let mut stmt = conn.prepare("SELECT * FROM jobs ORDER BY created_at DESC, job_id ASC").map_err(db_err)?;
    let jobs: Vec<Job> = stmt
        .query_map([], job_from_row)
        .map_err(db_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_err)?;
    let mut out = Vec::new();
    for job in jobs {
        let parts = get_parts_conn(conn, &job.job_id)?;
        let video_count: u32 = conn
            .query_row("SELECT COUNT(*) FROM videos WHERE job_id=?1", params![job.job_id], |r| r.get(0))
            .unwrap_or(0);
        let mut summary = summary_from(&job, &parts, 0);
        summary.total_videos = video_count;
        out.push(JobOverview { job, summary });
    }
    Ok(out)
}

/// v0.6: decide whether a task record may be deleted. Only the local job row
/// and its dependent videos/parts are removed; files, roots and history
/// caches are intentionally outside this check.
pub fn deletion_block_reason(state: &str, is_active: bool) -> Option<String> {
    if is_active {
        return Some("后台仍占用此任务，请等待结束或先取消任务".into());
    }
    match state {
        "running" => Some("任务正在运行或写入，请等待结束或先取消任务".into()),
        "paused" | "waiting_resume" => Some("任务已暂停或等待恢复，请先继续完成或明确取消任务".into()),
        "manifest_pending" => Some("清单待更新，请先同步清单、另存或恢复后再删除".into()),
        "completed" | "exported" | "cancelled" | "preview" | "incomplete"
        | "partial" | "failed" | "restricted" | "below_target" => None,
        _ => Some("此任务状态未知，暂不允许删除".into()),
    }
}

/// Delete explicitly selected task records atomically. Each item carries the
/// revision the user saw; any missing/changed/blocked item rolls back the
/// whole batch. Never accepts paths and never touches roots/files/cache or the
/// filesystem. `active_job_id` is the job currently holding the scheduler.
pub fn delete_job_records(
    conn: &mut Connection, items: &[DeleteJobRequest], active_job_id: Option<&str>,
) -> Result<DeleteJobResult, String> {
    if items.is_empty() {
        return Err("没有选择要删除的任务记录".into());
    }
    let mut unique: Vec<&DeleteJobRequest> = Vec::new();
    for item in items {
        if item.job_id.trim().is_empty() {
            return Err("任务记录编号为空".into());
        }
        if item.revision <= 0 {
            return Err("任务记录版本无效，请刷新列表后重新确认".into());
        }
        if let Some(existing) = unique.iter().find(|x| x.job_id == item.job_id) {
            if existing.revision != item.revision {
                return Err("同一任务出现了不同的记录版本，请刷新列表后重新确认".into());
            }
        } else {
            unique.push(item);
        }
    }
    let tx = conn.transaction().map_err(db_err)?;
    let mut deleted = Vec::with_capacity(unique.len());
    for item in unique {
        let row: Option<(i64, String)> = tx
            .query_row(
                "SELECT revision,state FROM jobs WHERE job_id=?1",
                params![item.job_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        let Some((revision, state)) = row else {
            return Err(format!("任务记录已不存在：{}。请刷新列表后重试。", short_job(item.job_id.as_str())));
        };
        if revision != item.revision {
            return Err(format!(
                "任务 {} 的记录已更新（版本 {} → {}），请刷新列表后重新确认",
                short_job(item.job_id.as_str()), item.revision, revision
            ));
        }
        if let Some(reason) = deletion_block_reason(&state, active_job_id == Some(item.job_id.as_str())) {
            return Err(format!("任务 {} 暂不能删除：{reason}", short_job(item.job_id.as_str())));
        }
        let affected = tx
            .execute("DELETE FROM jobs WHERE job_id=?1 AND revision=?2", params![item.job_id, item.revision])
            .map_err(db_err)?;
        if affected != 1 {
            return Err(format!("任务 {} 删除时记录已变化，整批未提交", short_job(item.job_id.as_str())));
        }
        deleted.push(item.job_id.clone());
    }
    tx.commit().map_err(db_err)?;
    Ok(DeleteJobResult { deleted_ids: deleted })
}

fn short_job(job_id: &str) -> String {
    job_id.chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timezone_format_is_beijing() {
        assert_eq!(date_text(1798189200), "2026-12-25");
        assert_eq!(datetime_text(1798189200), "2026-12-25 17:00:00");
    }

    #[test]
    fn empty_db_and_recovery_work() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        // open_db applies schema; emulate by creating an in-memory DB via temp file.
        drop(conn);
        let p = std::env::temp_dir().join(format!("bili-db-test-{}.db", uuid::Uuid::new_v4()));
        let conn = open_db(&p).unwrap();
        assert!(recover_on_startup(&conn).is_ok());
        drop(conn);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn video_detail_cache_roundtrips_and_expires() {
        let p = std::env::temp_dir().join(format!("bili-db-cache-test-{}.db", uuid::Uuid::new_v4()));
        let conn = open_db(&p).unwrap();
        let detail = VideoDetail {
            bvid: "BV1cache".into(),
            title: "缓存标题".into(),
            pubdate: 1_700_000_000,
            owner_mid: 10086,
            owner_name: "UP".into(),
            aid: 42,
            duration: 60,
            cover: "https://example.invalid/cover.jpg".into(),
            pages: vec![crate::bili::VideoPage {
                cid: 987654,
                page: 1,
                part: "P1".into(),
                duration: 60,
            }],
            pages_known: true,
        };
        put_cached_video_detail(&conn, &detail.bvid, &detail, 1_000).unwrap();
        let hit = get_cached_video_detail(&conn, &detail.bvid, 1_000 + 12 * 3600, 12 * 3600).expect("cache hit");
        assert_eq!(hit.bvid, "BV1cache");
        assert_eq!(hit.pages[0].cid, 987654);
        assert_eq!(hit.owner_mid, 10086);
        assert!(get_cached_video_detail(&conn, &detail.bvid, 1_001 + 12 * 3600, 12 * 3600).is_none());
        drop(conn);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn cached_preview_is_scoped_by_identity_uid_and_beijing_range() {
        let p = std::env::temp_dir().join(format!("bili-db-preview-test-{}.db", uuid::Uuid::new_v4()));
        let conn = open_db(&p).unwrap();
        let make = |bvid: &str, owner: u64, pubdate: i64| VideoDetail {
            bvid: bvid.into(), title: format!("标题 {bvid}"), pubdate, owner_mid: owner, owner_name: "UP".into(),
            aid: 1, duration: 10, cover: String::new(),
            pages: vec![crate::bili::VideoPage { cid: 1, page: 1, part: "P1".into(), duration: 10 }],
            pages_known: true,
        };
        put_cached_video_detail(&conn, "BV1b", &make("BV1b", 10086, 200), 1000).unwrap();
        put_cached_video_detail(&conn, "BV1a", &make("BV1a", 10086, 100), 1000).unwrap();
        put_cached_video_detail(&conn, "BV1out", &make("BV1out", 10086, 300), 1000).unwrap();
        put_cached_video_detail(&conn, "BV1other", &make("BV1other", 999, 200), 1000).unwrap();
        let rows = list_cached_previews(&conn, "anonymous", 10086, 100, 300).unwrap();
        assert_eq!(rows.iter().map(|r| r.bvid.as_str()).collect::<Vec<_>>(), vec!["BV1a", "BV1b"]);
        assert_eq!(rows[1].part_count, 1);
        assert!(list_cached_previews(&conn, "other-identity", 10086, 100, 300).unwrap().is_empty());
        // Half-open interval: pubdate 300 is excluded from [100,300) and included in [300,400).
        let next = list_cached_previews(&conn, "anonymous", 10086, 300, 400).unwrap();
        assert_eq!(next.iter().map(|r| r.bvid.as_str()).collect::<Vec<_>>(), vec!["BV1out"]);
        assert!(list_cached_previews(&conn, "anonymous", 10086, 301, 400).unwrap().is_empty());
        drop(conn);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn delete_job_records_is_atomic_cascades_and_preserves_files_cache() {
        let p = std::env::temp_dir().join(format!("bili-db-delete-test-{}.db", uuid::Uuid::new_v4()));
        let mut conn = open_db(&p).unwrap();
        let root = put_root(&conn, "D:\\FrameDock-delete-test-root").unwrap();
        conn.execute(
            "INSERT INTO files(root_id,bvid,cid,rel_path,size,sha256,verified_at) VALUES (?1,'BV1keep',1,'keep.mp4',10,'abc',1)",
            params![root],
        ).unwrap();
        let detail = VideoDetail {
            bvid: "BV1keep".into(), title: "保留缓存".into(), pubdate: 1, owner_mid: 100, owner_name: "UP".into(),
            aid: 1, duration: 1, cover: String::new(), pages: vec![], pages_known: true,
        };
        put_cached_video_detail(&conn, &detail.bvid, &detail, 1).unwrap();
        let make_job = |conn: &Connection, id: &str, state: &str| {
            conn.execute(
                "INSERT INTO jobs(job_id,uid,creator_name,year,month,start_ts,end_ts,state,root_id,scan_complete,created_at,updated_at) VALUES (?1,100,'UP',2026,12,1,2,?2,?3,1,1,1)",
                params![id, state, root],
            ).unwrap();
            conn.execute("INSERT INTO videos(job_id,bvid,title,pubdate,owner_uid,owner_name,page_url) VALUES (?1,'BVchild','t',1,100,'UP','p')", params![id]).unwrap();
            conn.execute("INSERT INTO parts(job_id,bvid,cid,p_index,part_title,page_url) VALUES (?1,'BVchild',1,1,'p1','p')", params![id]).unwrap();
        };
        make_job(&conn, "jobA", "completed");
        make_job(&conn, "jobB", "exported");
        make_job(&conn, "jobP", "paused");
        make_job(&conn, "jobE", "cancelled");
        let revision = |conn: &Connection, id: &str| -> i64 {
            conn.query_row("SELECT revision FROM jobs WHERE job_id=?1", params![id], |r| r.get(0)).unwrap()
        };
        assert_eq!(revision(&conn, "jobA"), 1);
        conn.execute("UPDATE jobs SET updated_at=99 WHERE job_id='jobA'", []).unwrap();
        assert_eq!(revision(&conn, "jobA"), 2);
        // The old revision of A conflicts and rolls back the whole batch.
        let stale = delete_job_records(&mut conn, &[
            DeleteJobRequest { job_id: "jobA".into(), revision: 1 },
            DeleteJobRequest { job_id: "jobB".into(), revision: 1 },
        ], None).unwrap_err();
        assert!(stale.contains("已更新"));
        assert_eq!(revision(&conn, "jobA"), 2);
        assert_eq!(revision(&conn, "jobB"), 1);
        // Valid batch removes only jobs and cascades videos/parts.
        let result = delete_job_records(&mut conn, &[
            DeleteJobRequest { job_id: "jobA".into(), revision: 2 },
            DeleteJobRequest { job_id: "jobB".into(), revision: 1 },
            DeleteJobRequest { job_id: "jobB".into(), revision: 1 }, // duplicate IDs are de-duplicated
        ], None).unwrap();
        assert_eq!(result.deleted_ids, vec!["jobA", "jobB"]);
        let count = |c: &Connection, sql: &str| -> i64 { c.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM jobs"), 2);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM videos"), 2);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM parts"), 2);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM files"), 1);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM roots"), 1);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM video_detail_cache"), 1);
        // Blocked paused job must roll back an otherwise deletable job.
        let blocked = delete_job_records(&mut conn, &[
            DeleteJobRequest { job_id: "jobE".into(), revision: 1 },
            DeleteJobRequest { job_id: "jobP".into(), revision: 1 },
        ], None).unwrap_err();
        assert!(blocked.contains("暂不能删除"));
        assert_eq!(revision(&conn, "jobE"), 1);
        assert_eq!(revision(&conn, "jobP"), 1);
        // An active scheduler slot blocks even an otherwise allowed state.
        let active = delete_job_records(&mut conn, &[DeleteJobRequest { job_id: "jobE".into(), revision: 1 }], Some("jobE")).unwrap_err();
        assert!(active.contains("后台仍占用"));
        assert_eq!(revision(&conn, "jobE"), 1);
        let ok = delete_job_records(&mut conn, &[DeleteJobRequest { job_id: "jobE".into(), revision: 1 }], None).unwrap();
        assert_eq!(ok.deleted_ids, vec!["jobE"]);
        assert!(delete_job_records(&mut conn, &[], None).is_err());
        assert!(delete_job_records(&mut conn, &[DeleteJobRequest { job_id: "missing".into(), revision: 1 }], None).is_err());
        assert_eq!(revision(&conn, "jobP"), 1);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM files"), 1);
        drop(conn);
        let _ = std::fs::remove_file(&p);
    }
}
