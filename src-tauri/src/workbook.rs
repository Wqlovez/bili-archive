//! Two-sheet Excel manifest generation with rust_xlsxwriter.

use crate::model::*;
use rust_xlsxwriter::{Color, ExcelDateTime, Format, FormatAlign, FormatBorder, Workbook};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

fn header_format() -> Format {
    Format::new()
        .set_bold()
        .set_font_name("Microsoft YaHei")
        .set_font_size(10.5)
        .set_font_color(Color::White)
        .set_background_color(Color::RGB(0x2F65E9))
        .set_align(FormatAlign::Center)
        .set_align(FormatAlign::VerticalCenter)
        .set_border_bottom(FormatBorder::Thin)
}
fn body_format() -> Format {
    Format::new()
        .set_font_name("Microsoft YaHei")
        .set_font_size(10)
        .set_align(FormatAlign::VerticalCenter)
}
fn wrap_format() -> Format {
    body_format().set_text_wrap().set_align(FormatAlign::VerticalCenter)
}
fn date_format() -> Format {
    body_format().set_num_format("yyyy-mm-dd").set_align(FormatAlign::Center)
}
fn center_format() -> Format {
    body_format().set_align(FormatAlign::Center)
}
fn link_format() -> Format {
    body_format()
        .set_font_color(Color::RGB(0x1F5FE0))
        .set_underline(rust_xlsxwriter::FormatUnderline::Single)
}
fn warning_format() -> Format {
    body_format().set_font_color(Color::RGB(0xB45309))
}

pub fn part_status_label(status: &str) -> &'static str {
    match status {
        "pending" => "等待中",
        "downloading" => "下载中",
        "verifying" => "校验中",
        "done" => "已完成",
        "reused" => "已存在",
        "failed" => "失败",
        "restricted" => "受限",
        "cancelled" => "已取消",
        "paused" => "已暂停",
        _ => "等待中",
    }
}

fn write_header(ws: &mut rust_xlsxwriter::Worksheet, labels: &[&str]) -> Result<(), String> {
    let fmt = header_format();
    for (c, label) in labels.iter().enumerate() {
        ws.write_string_with_format(0, c as u16, *label, &fmt).map_err(|e| e.to_string())?;
    }
    ws.set_row_height(0, 26).map_err(|e| e.to_string())?;
    Ok(())
}

fn build_workbook(snapshot: &JobSnapshot) -> Result<Workbook, String> {
    let mut workbook = Workbook::new();
    let job = &snapshot.job;
    let body = body_format();
    let wrap = wrap_format();
    let date_fmt = date_format();
    let center = center_format();
    let link = link_format();
    let warning = warning_format();

    // -------- Sheet 1: 视频清单 --------
    {
        let ws = workbook.add_worksheet();
        ws.set_name("视频清单").map_err(|e| e.to_string())?;
        write_header(
            ws,
            &[
                "视频名称", "发布日期", "视频链接", "下载状态", "BVID", "UP 主昵称", "UID",
                "北京时间（精确到秒）", "分 P 数", "结果说明",
            ],
        )?;
        for (i, v) in snapshot.videos.iter().enumerate() {
            let r = (i + 1) as u32;
            ws.write_string_with_format(r, 0, &v.title, &wrap).map_err(|e| e.to_string())?;
            let dp: Vec<u32> = v.date_text.split('-').filter_map(|x| x.parse::<u32>().ok()).collect();
            if dp.len() == 3 {
                if let Ok(dt) = ExcelDateTime::from_ymd(dp[0] as u16, dp[1] as u8, dp[2] as u8) {
                    ws.write_datetime_with_format(r, 1, &dt, &date_fmt).map_err(|e| e.to_string())?;
                } else {
                    ws.write_string_with_format(r, 1, &v.date_text, &center).map_err(|e| e.to_string())?;
                }
            } else {
                ws.write_string_with_format(r, 1, &v.date_text, &center).map_err(|e| e.to_string())?;
            }
            ws.write_url_with_format(r, 2, v.page_url.as_str(), &link).map_err(|e| e.to_string())?;
            let status_fmt = if matches!(v.state.as_str(), "failed" | "restricted" | "partial" | "parse_error") { &warning } else { &center };
            ws.write_string_with_format(r, 3, &v.status_label, status_fmt).map_err(|e| e.to_string())?;
            ws.write_string_with_format(r, 4, &v.bvid, &center).map_err(|e| e.to_string())?;
            ws.write_string_with_format(r, 5, &job.creator_name, &body).map_err(|e| e.to_string())?;
            ws.write_string_with_format(r, 6, &job.uid.to_string(), &center).map_err(|e| e.to_string())?;
            ws.write_string_with_format(r, 7, &v.datetime_text, &center).map_err(|e| e.to_string())?;
            ws.write_number_with_format(r, 8, v.part_count as f64, &center).map_err(|e| e.to_string())?;
            ws.write_string_with_format(r, 9, &v.explanation, &wrap).map_err(|e| e.to_string())?;
            // A generous row height keeps wrapped long titles readable.
            if v.title.encode_utf16().count() > 54 || v.explanation.encode_utf16().count() > 48 {
                ws.set_row_height(r, 32).map_err(|e| e.to_string())?;
            }
        }
        let widths = [52.0, 14.0, 48.0, 17.0, 17.0, 22.0, 12.0, 24.0, 9.0, 44.0];
        for (c, w) in widths.iter().enumerate() {
            ws.set_column_width(c as u16, *w).map_err(|e| e.to_string())?;
        }
        ws.set_freeze_panes(1, 0).map_err(|e| e.to_string())?;
        ws.autofilter(0, 0, snapshot.videos.len() as u32, 9).map_err(|e| e.to_string())?;
    }

    // -------- Sheet 2: 文件明细 --------
    {
        let ws = workbook.add_worksheet();
        ws.set_name("文件明细").map_err(|e| e.to_string())?;
        write_header(
            ws,
            &[
                "BVID", "CID", "P 序号", "分 P 标题", "分 P 页面链接", "实际画质", "相对路径",
                "状态", "重试次数", "失败原因", "目标画质", "来源", "实测帧率", "视频码率", "画质说明", "升级结果",
            ],
        )?;
        let mut r: u32 = 1;
        for v in &snapshot.videos {
            for p in &v.parts {
                ws.write_string_with_format(r, 0, &v.bvid, &center).map_err(|e| e.to_string())?;
                ws.write_string_with_format(r, 1, &p.cid.to_string(), &center).map_err(|e| e.to_string())?;
                ws.write_number_with_format(r, 2, p.p_index as f64, &center).map_err(|e| e.to_string())?;
                ws.write_string_with_format(r, 3, &p.part_title, &wrap).map_err(|e| e.to_string())?;
                ws.write_url_with_format(r, 4, p.page_url.as_str(), &link).map_err(|e| e.to_string())?;
                ws.write_string_with_format(r, 5, p.quality.as_deref().unwrap_or("待解析"), &wrap).map_err(|e| e.to_string())?;
                ws.write_string_with_format(r, 6, p.relative_path.as_deref().unwrap_or(""), &wrap).map_err(|e| e.to_string())?;
                let stfmt = if matches!(p.status.as_str(), "failed" | "restricted") { &warning } else { &center };
                ws.write_string_with_format(r, 7, part_status_label(&p.status), stfmt).map_err(|e| e.to_string())?;
                ws.write_number_with_format(r, 8, p.retry_count as f64, &center).map_err(|e| e.to_string())?;
                ws.write_string_with_format(r, 9, p.error.as_deref().unwrap_or(""), &wrap).map_err(|e| e.to_string())?;
                ws.write_string_with_format(r, 10, p.target_quality.as_deref().unwrap_or("最高可用"), &center).map_err(|e| e.to_string())?;
                ws.write_string_with_format(r, 11, source_label(p.source.as_deref()), &center).map_err(|e| e.to_string())?;
                match p.video_fps {
                    Some(fps) => ws.write_number_with_format(r, 12, (fps * 100.0).round() / 100.0, &center).map_err(|e| e.to_string())?,
                    None => ws.write_string_with_format(r, 12, "未检测", &center).map_err(|e| e.to_string())?,
                };
                match p.video_bitrate {
                    Some(bps) if bps > 0 => ws.write_number_with_format(r, 13, (bps as f64 / 1000.0 * 10.0).round() / 10.0, &center).map_err(|e| e.to_string())?,
                    _ => ws.write_string_with_format(r, 13, "未检测", &center).map_err(|e| e.to_string())?,
                };
                ws.write_string_with_format(r, 14, p.quality_note.as_deref().unwrap_or(""), &wrap).map_err(|e| e.to_string())?;
                ws.write_string_with_format(r, 15, p.upgrade_result.as_deref().unwrap_or(""), &wrap).map_err(|e| e.to_string())?;
                r += 1;
            }
        }
        let widths = [17.0, 16.0, 8.0, 32.0, 50.0, 29.0, 54.0, 12.0, 10.0, 48.0, 16.0, 20.0, 11.0, 14.0, 58.0, 42.0];
        for (c, w) in widths.iter().enumerate() {
            ws.set_column_width(c as u16, *w).map_err(|e| e.to_string())?;
        }
        ws.set_freeze_panes(1, 0).map_err(|e| e.to_string())?;
        ws.autofilter(0, 0, r.saturating_sub(1), 15).map_err(|e| e.to_string())?;
    }
    Ok(workbook)
}

fn source_label(source: Option<&str>) -> &str {
    match source {
        Some("html5_mp4") => "直连 MP4（HTML5）",
        Some("dash") => "DASH 音视频轨",
        Some("reused") => "复用已有文件",
        Some(_) => "其他来源",
        None => "未检测",
    }
}

fn validate_xlsx(path: &Path) -> Result<(), String> {
    let f = File::open(path).map_err(|e| format!("无法重新打开临时清单校验：{e}"))?;
    let mut zip = zip::ZipArchive::new(f).map_err(|e| format!("临时清单不是有效的 xlsx：{e}"))?;
    let mut names = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| format!("读取临时清单失败：{e}"))?;
        names.push(entry.name().to_string());
        if entry.name() == "xl/workbook.xml" {
            let mut content = String::new();
            entry.read_to_string(&mut content).map_err(|e| format!("读取工作簿结构失败：{e}"))?;
            if !content.contains("视频清单") || !content.contains("文件明细") {
                return Err("临时清单缺少预期的工作表".into());
            }
        }
    }
    for need in ["[Content_Types].xml", "xl/workbook.xml", "xl/worksheets/sheet1.xml", "xl/worksheets/sheet2.xml"] {
        if !names.iter().any(|n| n == need) {
            return Err(format!("临时清单结构不完整：缺少 {need}"));
        }
    }
    Ok(())
}

/// Write a complete workbook to a temp file, validate it, then replace the
/// formal manifest atomically. On any failure the previous manifest remains.
pub fn write_workbook(manifest_path: &Path, snapshot: &JobSnapshot) -> Result<(), String> {
    let parent = manifest_path.parent().ok_or_else(|| "清单路径没有父目录".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| format!("无法创建清单目录：{e}"))?;
    let file_name = manifest_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "bili-archive.xlsx".into());
    let temp_path: PathBuf = parent.join(format!(".{file_name}.tmp-{}.xlsx", uuid::Uuid::new_v4()));
    let result = (|| -> Result<(), String> {
        if manifest_path.exists() && manifest_path.is_dir() {
            return Err("清单路径被同名文件夹占用".into());
        }
        let mut wb = build_workbook(snapshot)?;
        wb.save(&temp_path).map_err(|e| format!("生成 Excel 失败：{e}"))?;
        validate_xlsx(&temp_path)?;
        // The destination may be open in Excel. A failed replace must leave it untouched.
        let mut last_err = String::new();
        for attempt in 0..4 {
            match std::fs::rename(&temp_path, manifest_path) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last_err = e.to_string();
                    std::thread::sleep(std::time::Duration::from_millis(120 * (attempt + 1) as u64));
                }
            }
        }
        Err(format!("清单被占用或无法替换，清单待更新：{last_err}"))
    })();
    if temp_path.exists() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn sample_snapshot() -> JobSnapshot {
        let p = std::env::temp_dir().join(format!("bili-wb-test-{}.db", uuid::Uuid::new_v4()));
        let conn = db::open_db(&p).unwrap();
        let job_id = "test-job";
        let root = std::env::temp_dir().join(format!("bili-wb-root-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let root_s = root.to_string_lossy().to_string();
        conn.execute(
            "INSERT INTO jobs(job_id,uid,creator_name,year,month,start_ts,end_ts,root,state,scan_complete,created_at,updated_at) VALUES (?1,10086,'山野放映室',2026,12,1796054400,1798732800,?2,'preview',1,1,1)",
            rusqlite::params![job_id, root_s],
        ).unwrap();
        conn.execute(
            "INSERT INTO videos(job_id,bvid,title,pubdate,owner_uid,owner_name,page_url,part_count) VALUES (?1,'BV1one','=冬至：海边 / 山间',1796284800,10086,'山野放映室','https://www.bilibili.com/video/BV1one/',2)",
            rusqlite::params![job_id],
        ).unwrap();
        for (cid, idx, part, st, path, err) in [
            (1001i64, 1i64, "上", "done", Some("2026\\12月\\1203_冬至：海边 ／ 山间_P01.mp4"), None::<&str>),
            (1002i64, 2i64, "下", "failed", Some("2026\\12月\\1203_冬至：海边 ／ 山间_P02.mp4"), Some("网络中断")),
        ] {
            conn.execute(
                "INSERT INTO parts(job_id,bvid,cid,p_index,part_title,page_url,duration,status,error,retry_count,received_bytes,total_bytes,target_rel_path,media_quality,media_width,media_height,file_size,sha256,updated_at) VALUES (?1,'BV1one',?2,?3,?4,'https://www.bilibili.com/video/BV1one/?p='||?3,2,?5,?6,3,100,100,?7,'852×480 · H.264 · AAC',852,480,100000,'abc',1)",
                rusqlite::params![job_id,cid,idx,part,st,err,path],
            ).unwrap();
        }
        db::snapshot(&conn, job_id).unwrap()
    }

    #[test]
    fn workbook_has_two_sheets_and_valid_date() {
        let snap = sample_snapshot();
        let root = std::path::PathBuf::from(&snap.job.root);
        let out = root.join("山野放映室_UID10086_2026-12_视频清单.xlsx");
        write_workbook(&out, &snap).unwrap();
        assert!(out.exists());
        let file = std::fs::File::open(&out).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        let mut wb = String::new();
        zip.by_name("xl/workbook.xml").unwrap().read_to_string(&mut wb).unwrap();
        assert!(wb.contains("视频清单"));
        assert!(wb.contains("文件明细"));
        let mut sheet1 = String::new();
        zip.by_name("xl/worksheets/sheet1.xml").unwrap().read_to_string(&mut sheet1).unwrap();
        // Plain string cells are stored in sharedStrings; a title beginning with
        // '=' must remain literal text rather than becoming a formula (<f>).
        let mut shared = String::new();
        zip.by_name("xl/sharedStrings.xml").unwrap().read_to_string(&mut shared).unwrap();
        assert!(shared.contains("=冬至：海边 / 山间"));
        assert!(!sheet1.contains("<f>"));
        assert!(sheet1.contains("<hyperlinks>") || sheet1.contains("hyperlink"));
        assert!(sheet1.contains("state=\"frozen\""));
        let mut sheet2 = String::new();
        zip.by_name("xl/worksheets/sheet2.xml").unwrap().read_to_string(&mut sheet2).unwrap();
        assert!(shared.contains("网络中断"));
        assert!(sheet2.contains("state=\"frozen\"") && sheet2.contains("autoFilter"));
        assert!(sheet2.contains("部分完成 1/2") == false); // sheet2 stores part status, not video aggregate
        let _ = std::fs::remove_dir_all(root);
    }
}
