"""Live, reproducible verification of Bilibili public interfaces used by the app.

Checks (all anonymous, no CAPTCHA/risk-control bypass):
  1. username search (non-fatal when the platform returns a v_voucher),
  2. creator card/UID resolution,
  3. a two-round, full space listing to its reported count,
  4. detail/pages verification and Beijing-time filtering,
  5. playurl DASH selection, bounded-range media download,
  6. FFmpeg remux + ffprobe validation.

Outputs a URL-free summary to artifacts/api-probe/live_verification_summary.json.
Run from the repository root with the bundled Python.
"""
from __future__ import annotations

import datetime as dt
import hashlib
import json
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from api_probe import Client  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "artifacts" / "api-probe"
MEDIA = ROOT / "artifacts" / "verify-media"
MEDIA.mkdir(parents=True, exist_ok=True)
FFMPEG = ROOT / "src-tauri" / "binaries" / "ffmpeg-x86_64-pc-windows-msvc.exe"
FFPROBE = ROOT / "src-tauri" / "binaries" / "ffprobe-x86_64-pc-windows-msvc.exe"
UA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
TZ = dt.timezone(dt.timedelta(hours=8))
TARGET = {"uid": 5141526, "year": 2022, "month": 7}


def retry_space(c: Client, uid: int) -> dict:
    for attempt, wait in enumerate((0, 5, 15, 30)):
        if wait:
            time.sleep(wait)
        body, status, _ = c.space_arc(uid, 1, 40)
        if status == 200 and body.get("code") == 0:
            return body["data"]
        print(f"  space listing returned HTTP {status} code={body.get('code')}; backoff {attempt}")
    raise RuntimeError(f"space listing failed after backoff: HTTP {status} {body.get('code')}")


def retry_view(c: Client, bvid: str) -> dict:
    for attempt, wait in enumerate((0, 5, 15, 30)):
        if wait:
            time.sleep(wait)
        body, status, _ = c.request(
            "GET", "https://api.bilibili.com/x/web-interface/view", {"bvid": bvid},
            referer=f"https://www.bilibili.com/video/{bvid}/",
        )
        if status == 200 and body.get("code") == 0:
            return body["data"]
        print(f"  view {bvid} returned HTTP {status} code={body.get('code')}; backoff {attempt}")
    raise RuntimeError(f"view failed for {bvid}")


def playurl(c: Client, bvid: str, cid: int) -> dict:
    for attempt, wait in enumerate((0, 5, 15, 30)):
        if wait:
            time.sleep(wait)
        body, status, _ = c.request(
            "GET", "https://api.bilibili.com/x/player/wbi/playurl",
            {"bvid": bvid, "cid": cid, "qn": 127, "fnval": 4048, "fnver": 0, "fourk": 1},
            signed=True, referer=f"https://www.bilibili.com/video/{bvid}/",
        )
        if status == 200 and body.get("code") == 0:
            return body["data"]
        print(f"  playurl {bvid} returned HTTP {status} code={body.get('code')}; backoff {attempt}")
    raise RuntimeError(f"playurl failed for {bvid}")


def download_ranges(urls: list[str], dest: Path, referer: str) -> tuple[int, str]:
    hdrs = {"User-Agent": UA, "Referer": referer, "Origin": "https://www.bilibili.com", "Accept": "*/*", "Accept-Language": "zh-CN,zh;q=0.9"}
    total = None
    last_err = None
    for url in urls:
        try:
            req = urllib.request.Request(url, headers={**hdrs, "Range": "bytes=0-65535"})
            with urllib.request.urlopen(req, timeout=30) as r:
                first = r.read()
                if r.status != 206:
                    raise RuntimeError(f"expected 206, got {r.status}")
                total = int(r.headers["Content-Range"].split("/")[-1])
            h = hashlib.sha256(first)
            with open(dest, "wb") as f:
                f.write(first)
                pos = len(first)
                chunk = 1024 * 1024
                while pos < total:
                    end = min(pos + chunk - 1, total - 1)
                    req = urllib.request.Request(url, headers={**hdrs, "Range": f"bytes={pos}-{end}"})
                    with urllib.request.urlopen(req, timeout=30) as rr:
                        if rr.status != 206:
                            raise RuntimeError(f"expected 206, got {rr.status}")
                        cr = rr.headers.get("Content-Range", "")
                        if not cr.startswith(f"bytes {pos}-{end}/"):
                            raise RuntimeError(f"unexpected Content-Range {cr}")
                        data = rr.read()
                    if not data:
                        raise RuntimeError("empty range")
                    f.write(data)
                    h.update(data)
                    pos += len(data)
            if pos != total:
                raise RuntimeError("short download")
            return total, h.hexdigest()
        except Exception as e:  # try the next backup CDN
            last_err = e
    raise RuntimeError(f"all CDNs failed: {last_err}")


def main() -> int:
    c = Client()
    assert c.bootstrap()
    summary: dict = {
        "verifiedAt": dt.datetime.now(TZ).isoformat(timespec="seconds"),
        "mode": "anonymous public Web API; no login cookies; no CAPTCHA/risk-control bypass",
        "target": {"uid": TARGET["uid"], "year": TARGET["year"], "month": TARGET["month"]},
    }

    # 1. Username search is an independent capability and may be rate-limited.
    search_body, _, _ = c.request(
        "GET", "https://api.bilibili.com/x/web-interface/wbi/search/type",
        {"search_type": "bili_user", "keyword": "影视飓风", "page": 1}, signed=True,
        referer="https://search.bilibili.com/",
    )
    sd = search_body.get("data") or {}
    if sd.get("result"):
        sample = sd["result"][0]
        summary["usernameSearch"] = {"ok": True, "numResults": sd.get("numResults"), "topResult": {"mid": sample.get("mid"), "uname": sample.get("uname")}}
    else:
        summary["usernameSearch"] = {"ok": False, "limited": True, "note": "平台返回验证凭证 v_voucher；应用会提示改用 UID/空间链接"}
    time.sleep(2)

    # 2. UID resolution via public card endpoint.
    card, _, _ = c.request("GET", "https://api.bilibili.com/x/web-interface/card", {"mid": TARGET["uid"], "photo": "true"}, referer=f"https://space.bilibili.com/{TARGET['uid']}/")
    cdata = card.get("data") or {}
    creator = cdata.get("card") or {}
    summary["uidResolution"] = {"ok": card.get("code") == 0 and bool(creator.get("name")), "uid": TARGET["uid"], "name": creator.get("name"), "archiveCount": cdata.get("archive_count")}
    time.sleep(2)

    # 3. Two full listing rounds (the space endpoint also lists collaborated uploads from other owners).
    r1 = retry_space(c, TARGET["uid"])
    time.sleep(2)
    r2 = retry_space(c, TARGET["uid"])
    v1 = r1["list"]["vlist"]
    v2 = r2["list"]["vlist"]
    ids1 = [x["bvid"] for x in v1]
    ids2 = [x["bvid"] for x in v2]
    count1, count2 = r1["page"]["count"], r2["page"]["count"]
    summary["spaceListing"] = {
        "ok": len(set(ids1)) == count1 == count2 and set(ids1) == set(ids2),
        "reportedCount": count1, "rowsRound1": len(v1), "rowsRound2": len(v2),
        "uniqueRound1": len(set(ids1)), "twoRoundsEqual": set(ids1) == set(ids2),
        "rows": [{"bvid": x["bvid"], "ownerMid": x.get("mid"), "author": x.get("author"), "created": x.get("created")} for x in v1],
    }
    time.sleep(1)

    # 4. Verify every listed item via detail endpoint; filter on detail pubdate in Beijing.
    details = []
    for item in v1:
        d = retry_view(c, item["bvid"])
        details.append(d)
        time.sleep(1.0)
    start_ts = int(dt.datetime(TARGET["year"], TARGET["month"], 1, tzinfo=TZ).timestamp())
    end_ts = int(dt.datetime(TARGET["year"] + (TARGET["month"] == 12), (TARGET["month"] % 12) + 1, 1, tzinfo=TZ).timestamp())
    included = [d for d in details if d["owner"]["mid"] == TARGET["uid"] and start_ts <= d["pubdate"] < end_ts]
    summary["detailVerification"] = {
        "ok": all(d["owner"]["mid"] == TARGET["uid"] for d in details),
        "ownerMatched": sum(1 for d in details if d["owner"]["mid"] == TARGET["uid"]),
        "spanBeijing": [dt.datetime.fromtimestamp(start_ts, TZ).isoformat(), dt.datetime.fromtimestamp(end_ts, TZ).isoformat()],
        "includedCount": len(included),
        "included": [{"bvid": d["bvid"], "title": d["title"], "pubdate": d["pubdate"], "pubdateBeijing": dt.datetime.fromtimestamp(d["pubdate"], TZ).isoformat(), "pages": [{"cid": p["cid"], "page": p["page"], "part": p["part"], "duration": p["duration"]} for p in d.get("pages", [])]} for d in included],
        "allItems": [{"bvid": d["bvid"], "ownerMid": d["owner"]["mid"], "pubdate": d["pubdate"], "pubdateBeijing": dt.datetime.fromtimestamp(d["pubdate"], TZ).isoformat(), "pages": len(d.get("pages", []))} for d in details],
    }
    if not included:
        summary["ok"] = False
        print("No video in target month; nothing to download")
        (OUT / "live_verification_summary.json").write_text(json.dumps(summary, ensure_ascii=False, indent=2), encoding="utf-8")
        return 1
    chosen = included[0]
    bvid = chosen["bvid"]
    cid = chosen["pages"][0]["cid"]
    # 5. Resolve DASH tracks.
    play = playurl(c, bvid, cid)
    dash = play.get("dash") or {}
    videos = [v for v in dash.get("video", []) if str(v.get("codecs", "")).startswith("avc1")]
    videos.sort(key=lambda v: (v.get("height", 0), v.get("bandwidth", 0)), reverse=True)
    audios = [a for a in dash.get("audio", []) if str(a.get("codecs", "")).startswith("mp4a")]
    audios.sort(key=lambda a: (a.get("bandwidth", 0), a.get("id", 0)), reverse=True)
    video, audio = videos[0], audios[0]
    referer = f"https://www.bilibili.com/video/{bvid}/"
    v_size, v_sha = download_ranges([video["baseUrl"]] + list(video.get("backupUrl") or []), MEDIA / "video.m4s", referer)
    a_size, a_sha = download_ranges([audio["baseUrl"]] + list(audio.get("backupUrl") or []), MEDIA / "audio.m4s", referer)
    merged = MEDIA / "verified.mp4"
    subprocess.run([str(FFMPEG), "-hide_banner", "-nostdin", "-loglevel", "error", "-y", "-i", str(MEDIA / "video.m4s"), "-i", str(MEDIA / "audio.m4s"), "-map", "0:v:0", "-map", "1:a:0", "-c", "copy", "-movflags", "+faststart", "-f", "mp4", str(merged)], check=True)
    probe = json.loads(subprocess.check_output([str(FFPROBE), "-v", "error", "-print_format", "json", "-show_format", "-show_streams", str(merged)], text=True, encoding="utf-8"))
    summary["media"] = {
        "ok": True,
        "bvid": bvid, "cid": cid, "title": chosen["title"],
        "selectedVideo": {"id": video["id"], "width": video["width"], "height": video["height"], "codecs": video["codecs"], "bandwidth": video["bandwidth"], "bytes": v_size, "sha256": v_sha},
        "selectedAudio": {"id": audio["id"], "codecs": audio["codecs"], "bandwidth": audio["bandwidth"], "bytes": a_size, "sha256": a_sha},
        "merged": {"format": probe["format"]["format_name"], "duration": float(probe["format"]["duration"]), "size": int(probe["format"]["size"]), "streams": [{"type": s["codec_type"], "codec": s["codec_name"], "width": s.get("width"), "height": s.get("height")} for s in probe["streams"]]},
    }
    summary["ok"] = all([summary["uidResolution"]["ok"], summary["spaceListing"]["ok"], summary["detailVerification"]["ok"], summary["media"]["ok"]])
    out_path = OUT / "live_verification_summary.json"
    out_path.write_text(json.dumps(summary, ensure_ascii=False, indent=2), encoding="utf-8")
    print(json.dumps({"ok": summary["ok"], "search": summary["usernameSearch"].get("ok"), "listing": summary["spaceListing"], "included": len(included), "media": summary["media"]["merged"]}, ensure_ascii=False, indent=2))
    print("summary:", out_path)
    return 0 if summary["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
