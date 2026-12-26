//! Windows-safe names, relative path allocation and manifest naming.

use chrono::{DateTime, Datelike, FixedOffset, Timelike, Utc};
use std::path::{Path, PathBuf};
use unicode_segmentation::UnicodeSegmentation;

/// Keep complete final paths safely below the classic Windows MAX_PATH limit
/// (260 UTF-16 code units including the terminating NUL and short suffixes).
const MAX_PATH_UNITS: usize = 244;

fn beijing(ts: i64) -> DateTime<FixedOffset> {
    let tz = FixedOffset::east_opt(8 * 3600).unwrap();
    DateTime::<Utc>::from_timestamp(ts, 0)
        .unwrap_or_else(|| DateTime::<Utc>::from_timestamp(0, 0).unwrap())
        .with_timezone(&tz)
}

pub fn date_parts_beijing(ts: i64) -> (i32, u32, u32, u32) {
    let d = beijing(ts);
    (d.year(), d.month(), d.day(), d.hour())
}

fn utf16_units(s: &str) -> usize {
    s.encode_utf16().count()
}

fn is_reserved_device(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((base.starts_with("COM") || base.starts_with("LPT"))
            && base.len() == 4
            && base.as_bytes()[3].is_ascii_digit()
            && base.as_bytes()[3] != b'0')
}

/// Replace characters Windows forbids in a single name component. Excel keeps
/// the untouched title; only the on-disk filename uses this transformation.
pub fn sanitize_component(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        match c {
            '\\' => out.push('＼'),
            '/' => out.push('／'),
            ':' => out.push('：'),
            '*' => out.push('＊'),
            '?' => out.push('？'),
            '"' => out.push('＂'),
            '<' => out.push('＜'),
            '>' => out.push('＞'),
            '|' => out.push('｜'),
            '\u{0000}'..='\u{001f}' | '\u{007f}' => {}
            _ => out.push(c),
        }
    }
    let mut out = out.trim_end_matches(|c| c == ' ' || c == '.').to_string();
    if out.is_empty() {
        out = fallback.to_string();
    }
    if is_reserved_device(&out) {
        out.insert(0, '_');
    }
    out
}

fn truncate_graphemes(s: &str, max_units: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for g in s.graphemes(true) {
        let n = utf16_units(g);
        if used + n > max_units {
            break;
        }
        out.push_str(g);
        used += n;
    }
    out.trim_end_matches(|c| c == ' ' || c == '.').to_string()
}

fn relative_path_for(
    root: &Path,
    pubdate: i64,
    bvid: &str,
    title: &str,
    part_index: u32,
    part_count: u32,
    attempt: u32,
) -> Result<String, String> {
    let (year, month, day, _) = date_parts_beijing(pubdate);
    let dir = format!("{year}\\{month}月");
    let prefix = format!("{month:02}{day:02}_");
    let fallback = sanitize_component(bvid, "video");
    let clean = sanitize_component(title, &fallback);
    let disambig = match attempt {
        0 => String::new(),
        1 => format!("_{fallback}"),
        n => format!("_{fallback}_{n}"),
    };
    let p_suffix = if part_count > 1 { format!("_P{part_index:02}") } else { String::new() };
    let ext = ".mp4";
    let root_str = root.to_string_lossy();
    let fixed_units = utf16_units(&root_str)
        + 1
        + utf16_units(&dir)
        + 1
        + utf16_units(&prefix)
        + utf16_units(&disambig)
        + utf16_units(&p_suffix)
        + utf16_units(ext);
    if fixed_units >= MAX_PATH_UNITS {
        return Err(format!(
            "保存路径过长，请选择层级更浅或名称更短的文件夹（当前根目录：{root_str}）"
        ));
    }
    let title_budget = MAX_PATH_UNITS - fixed_units;
    let mut shortened = truncate_graphemes(&clean, title_budget);
    if shortened.is_empty() {
        shortened = truncate_graphemes(&fallback, title_budget);
    }
    if shortened.is_empty() {
        return Err("保存路径过长，无法为标题保留有效字符，请缩短根目录".into());
    }
    let filename = format!("{prefix}{shortened}{disambig}{p_suffix}{ext}");
    if utf16_units(&filename) > 255 {
        return Err("文件名超过 Windows 限制，请缩短标题或根目录".into());
    }
    Ok(format!("{dir}\\{filename}"))
}

/// Allocate the first non-conflicting relative path. `taken` must check both
/// already reserved names in this batch and existing files in the root (case
/// insensitively on Windows).
pub fn allocate_rel_path<F>(
    root: &Path,
    pubdate: i64,
    bvid: &str,
    title: &str,
    part_index: u32,
    part_count: u32,
    taken: F,
) -> Result<String, String>
where
    F: Fn(&str) -> bool,
{
    for attempt in 0..2000u32 {
        let rel = relative_path_for(root, pubdate, bvid, title, part_index, part_count, attempt)?;
        if !taken(&rel) {
            return Ok(rel);
        }
    }
    Err("同名文件过多，无法分配唯一文件名".into())
}

pub fn manifest_base_name(creator_name: &str, uid: u64, year: i32, month: Option<u8>) -> String {
    let raw = sanitize_component(creator_name, &format!("UID{uid}"));
    let capped = truncate_graphemes(&raw, 48);
    let period = match month {
        Some(m) => format!("{year}-{m:02}"),
        None => format!("{year}"),
    };
    format!("{capped}_UID{uid}_{period}_视频清单.xlsx")
}

pub fn choose_manifest_path(root: &Path, base_name: &str) -> PathBuf {
    let candidate = root.join(base_name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = base_name.strip_suffix(".xlsx").unwrap_or(base_name);
    for n in 2..10000u32 {
        let p = root.join(format!("{stem}_{n}.xlsx"));
        if !p.exists() {
            return p;
        }
    }
    root.join(format!("{stem}_{}.xlsx", uuid::Uuid::new_v4()))
}

pub fn temp_root(root: &Path) -> PathBuf {
    root.join(".bili-archive-tmp")
}

pub fn job_temp_dir(root: &Path, job_id: &str) -> PathBuf {
    temp_root(root).join(job_id)
}

pub fn track_file_name(bvid: &str, cid: u64, kind: &str, ext: &str) -> String {
    let safe_bvid: String = bvid.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    format!("{safe_bvid}_{cid}.{kind}.{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_windows_forbidden_characters_and_reserved_names() {
        assert_eq!(sanitize_component("冬至：海边 / 山间", "BV1"), "冬至：海边 ／ 山间");
        assert_eq!(sanitize_component("a\\b/c:d*e?f\"g<h>i|j", "BV1"), "a＼b／c：d＊e？f＂g＜h＞i｜j");
        assert_eq!(sanitize_component("CON", "BV1"), "_CON");
        assert_eq!(sanitize_component("nul.txt", "BV1"), "_nul.txt");
        assert_eq!(sanitize_component("title. . ", "BV1"), "title");
        assert_eq!(sanitize_component("  ", "BV1"), "BV1");
        assert_eq!(sanitize_component("a\u{0001}b", "BV1"), "ab");
    }

    #[test]
    fn path_uses_month_without_zero_padding_and_mmdd_prefix() {
        // 2026-01-05 09:00:00 Beijing
        let ts = 1767574800;
        let p = allocate_rel_path(Path::new("D:\\视频"), ts, "BV1test", "新年的第一次徒步", 1, 1, |_| false).unwrap();
        assert_eq!(p, "2026\\1月\\0105_新年的第一次徒步.mp4");
        let p2 = allocate_rel_path(Path::new("D:\\视频"), 1798189200, "BV1test", "冬至：海边 / 山间", 1, 1, |_| false).unwrap();
        assert_eq!(p2, "2026\\12月\\1225_冬至：海边 ／ 山间.mp4");
    }

    #[test]
    fn collisions_follow_bvid_and_counter_rules_before_part_suffix() {
        let root = Path::new("D:\\视频");
        let ts = 1798189200;
        let reserved = std::cell::RefCell::new(std::collections::HashSet::<String>::new());
        let taken = |p: &str| reserved.borrow().contains(&p.to_lowercase());
        let a = allocate_rel_path(root, ts, "BV1aaaa", "同名", 1, 2, taken).unwrap();
        reserved.borrow_mut().insert(a.to_lowercase());
        let b = allocate_rel_path(root, ts, "BV1bbbb", "同名", 1, 2, taken).unwrap();
        reserved.borrow_mut().insert(b.to_lowercase());
        let c = allocate_rel_path(root, ts, "BV1bbbb", "同名", 1, 2, taken).unwrap();
        reserved.borrow_mut().insert(c.to_lowercase());
        assert_eq!(a, "2026\\12月\\1225_同名_P01.mp4");
        assert_eq!(b, "2026\\12月\\1225_同名_BV1bbbb_P01.mp4");
        assert_eq!(c, "2026\\12月\\1225_同名_BV1bbbb_2_P01.mp4");
    }

    #[test]
    fn truncates_long_titles_as_graphemes_and_keeps_extension_bvid_and_p() {
        let root = Path::new("D:\\very\\long\\archive\\root\\folder");
        let title = "😀".repeat(200) + "尾";
        let rel = allocate_rel_path(root, 1798189200, "BV1longtitle", &title, 12, 12, |_| false).unwrap();
        assert!(rel.ends_with("_BV1longtitle_P12.mp4") || rel.ends_with("_P12.mp4") || rel.contains("_P12.mp4"));
        assert!(root.to_string_lossy().encode_utf16().count() + 1 + rel.encode_utf16().count() <= MAX_PATH_UNITS);
        assert!(rel.ends_with("_P12.mp4"));
        assert!(!rel.contains('\u{fffd}'));
        // emoji must not be broken
        let filename = rel.rsplit('\\').next().unwrap();
        let before = filename.strip_prefix("1225_").unwrap().strip_suffix("_P12.mp4").unwrap();
        assert!(before.chars().all(|c| c == '😀'), "unexpected truncated content: {before:?}");
    }

    #[test]
    fn manifest_names_match_spec_examples() {
        assert_eq!(manifest_base_name("山野放映室", 10086, 2026, Some(12)), "山野放映室_UID10086_2026-12_视频清单.xlsx");
        assert_eq!(manifest_base_name("山野放映室", 10086, 2026, None), "山野放映室_UID10086_2026_视频清单.xlsx");
        assert_eq!(manifest_base_name("a/b", 7, 2026, Some(1)), "a／b_UID7_2026-01_视频清单.xlsx");
    }

    #[test]
    fn rejects_overlong_root_cleanly() {
        let long = "a".repeat(245);
        let root = Path::new(&long);
        let err = allocate_rel_path(root, 1798189200, "BV1x", "t", 1, 1, |_| false).unwrap_err();
        assert!(err.contains("保存路径过长"));
    }
}
