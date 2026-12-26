//! FFmpeg / ffprobe discovery and synchronous, argument-array-only invocation.

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use tauri::{AppHandle, Manager};

#[derive(Clone, Debug)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub source: String,
}

#[derive(Debug, Clone, Default)]
pub struct MediaProbe {
    pub format_names: String,
    pub duration: f64,
    pub size: u64,
    pub video_streams: u32,
    pub audio_streams: u32,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub video_fps: Option<f64>,
    pub video_bitrate: Option<u64>,
    pub audio_bitrate: Option<u64>,
}

fn exe_names(base: &str) -> Vec<String> {
    vec![
        format!("{base}.exe"),
        format!("{base}-x86_64-pc-windows-msvc.exe"),
    ]
}

fn find_pair_in(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    for ff in exe_names("ffmpeg") {
        let f = dir.join(&ff);
        if !f.is_file() {
            continue;
        }
        for fp in exe_names("ffprobe") {
            let p = dir.join(&fp);
            if p.is_file() {
                return Some((f, p));
            }
        }
    }
    None
}

fn tools_at(ffmpeg: PathBuf, ffprobe: PathBuf, source: &str) -> Tools {
    Tools { ffmpeg, ffprobe, source: source.to_string() }
}

/// Locate bundled sidecars. Tauri places externalBin beside the app executable
/// (or in the resource directory depending on installer mode); both layouts
/// and the repository's dev binaries directory are checked.
pub fn locate_tools(app: &AppHandle) -> Result<Tools, String> {
    if let Ok(dir) = std::env::var("BILI_ARCHIVE_FFMPEG_DIR") {
        let d = PathBuf::from(dir);
        if let Some((f, p)) = find_pair_in(&d) {
            return Ok(tools_at(f, p, "BILI_ARCHIVE_FFMPEG_DIR"));
        }
    }
    let mut dirs: Vec<(PathBuf, &'static str)> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push((parent.to_path_buf(), "程序旁"));
            dirs.push((parent.join("binaries"), "程序旁 binaries"));
        }
    }
    if let Ok(res) = app.path().resource_dir() {
        dirs.push((res.clone(), "资源目录"));
        dirs.push((res.join("binaries"), "资源目录 binaries"));
    }
    dirs.push((PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("binaries"), "开发目录"));
    for (dir, source) in dirs {
        if let Some((f, p)) = find_pair_in(&dir) {
            return Ok(tools_at(f, p, source));
        }
    }
    Err("未找到 FFmpeg 与 ffprobe。安装包应随附这两个程序；开发环境可把它们放在 src-tauri/binaries 下。".into())
}

fn hidden_command(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

pub fn version_line(path: &Path) -> Option<String> {
    let out = hidden_command(path).arg("-version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).lines().next().map(|s| s.trim().to_string())
}

/// Copy the DASH video/audio tracks into an MP4 container without re-encoding.
pub fn merge_dash(tools: &Tools, video: &Path, audio: &Path, output: &Path) -> Result<(), String> {
    if output.exists() {
        let _ = std::fs::remove_file(output);
    }
    let out = hidden_command(&tools.ffmpeg)
        .args([
            "-hide_banner", "-nostdin", "-loglevel", "error", "-y",
            "-i",
        ])
        .arg(video)
        .arg("-i")
        .arg(audio)
        .args([
            "-map", "0:v:0", "-map", "1:a:0", "-c", "copy", "-movflags", "+faststart", "-f", "mp4",
        ])
        .arg(output)
        .output()
        .map_err(|e| format!("无法启动 FFmpeg：{e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: String = err.chars().rev().take(600).collect::<String>().chars().rev().collect();
        return Err(format!("FFmpeg 封装失败（未重编码）：{}", tail.trim()));
    }
    if !output.is_file() {
        return Err("FFmpeg 未生成输出文件".into());
    }
    Ok(())
}

#[derive(Deserialize)]
struct RawProbe {
    #[serde(default)]
    streams: Vec<RawStream>,
    format: Option<RawFormat>,
}
#[derive(Deserialize)]
struct RawStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    bit_rate: Option<String>,
}
#[derive(Deserialize)]
struct RawFormat {
    format_name: Option<String>,
    duration: Option<String>,
    size: Option<String>,
}

pub fn probe_file(tools: &Tools, path: &Path) -> Result<MediaProbe, String> {
    let out = hidden_command(&tools.ffprobe)
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(path)
        .output()
        .map_err(|e| format!("无法启动 ffprobe：{e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("ffprobe 无法读取输出文件：{}", err.trim()));
    }
    let raw: RawProbe = serde_json::from_slice(&out.stdout).map_err(|e| format!("ffprobe 输出无法解析：{e}"))?;
    let fmt = raw.format.ok_or_else(|| "ffprobe 输出缺少 format".to_string())?;
    let mut probe = MediaProbe {
        format_names: fmt.format_name.unwrap_or_default(),
        duration: fmt.duration.and_then(|s| s.parse().ok()).unwrap_or(0.0),
        size: fmt.size.and_then(|s| s.parse().ok()).unwrap_or(0),
        ..Default::default()
    };
    for s in raw.streams {
        match s.codec_type.as_deref() {
            Some("video") => {
                probe.video_streams += 1;
                if probe.video_codec.is_none() {
                    probe.video_codec = s.codec_name;
                    probe.width = s.width;
                    probe.height = s.height;
                    probe.video_fps = s
                        .avg_frame_rate
                        .as_deref()
                        .and_then(parse_frame_rate)
                        .or_else(|| s.r_frame_rate.as_deref().and_then(parse_frame_rate));
                    probe.video_bitrate = s.bit_rate.as_deref().and_then(|v| v.parse::<u64>().ok());
                }
            }
            Some("audio") => {
                probe.audio_streams += 1;
                if probe.audio_codec.is_none() {
                    probe.audio_codec = s.codec_name;
                    probe.audio_bitrate = s.bit_rate.as_deref().and_then(|v| v.parse::<u64>().ok());
                }
            }
            _ => {}
        }
    }
    Ok(probe)
}

fn parse_frame_rate(text: &str) -> Option<f64> {
    let (num, den) = text.split_once('/').unwrap_or((text, "1"));
    let num: f64 = num.trim().parse().ok()?;
    let den: f64 = den.trim().parse().ok()?;
    if num <= 0.0 || den <= 0.0 {
        return None;
    }
    let fps = num / den;
    if fps.is_finite() && fps > 0.0 { Some(fps) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_tools_exist_and_report_versions() {
        let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("binaries");
        let (f, p) = find_pair_in(&d).expect("bundled dev ffmpeg pair");
        assert!(version_line(&f).unwrap_or_default().contains("ffmpeg"));
        assert!(version_line(&p).unwrap_or_default().contains("ffprobe"));
    }

    #[test]
    fn parses_rational_frame_rates_without_guessing() {
        assert_eq!(parse_frame_rate("30/1"), Some(30.0));
        assert!((parse_frame_rate("30000/1001").unwrap() - 29.97003).abs() < 0.001);
        assert_eq!(parse_frame_rate("0/0"), None);
        assert_eq!(parse_frame_rate("garbage"), None);
    }
}
