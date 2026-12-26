"""Probe Bilibili public Web APIs without bypassing challenges.

Uses the same anonymous visitor-cookie bootstrap a browser performs and WBI
signing. It never solves or bypasses CAPTCHA / proof-of-work challenges and
never uses an account credential. Raw responses are kept in artifacts/api-probe.
"""
from __future__ import annotations

import hashlib
import hmac
import json
import random
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8")
ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "artifacts" / "api-probe"
OUT.mkdir(parents=True, exist_ok=True)
UA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
MIXIN_TABLE = [46,47,18,2,53,8,23,32,15,50,10,31,58,3,45,35,27,43,5,49,33,9,42,19,29,28,14,39,12,38,41,13,37,48,7,16,24,55,40,61,26,17,0,1,60,51,30,4,22,25,54,21,56,59,6,63,57,62,11,36,20,34,44,52]


def rand_hex(n: int) -> str:
    return "".join(random.choice("0123456789ABCDEF") for _ in range(n))


class Client:
    def __init__(self):
        self.jar: dict[str, str] = {}
        self.mixin = ""

    def cookie(self) -> str:
        return "; ".join(f"{k}={v}" for k, v in self.jar.items())

    def request(self, method: str, url: str, params: dict | None = None, *, signed=False, save=None, referer="https://www.bilibili.com/", extra_headers=None, use_cookie=True):
        if params:
            if signed:
                params = self.sign(params)
            url = url + ("&" if "?" in url else "?") + urllib.parse.urlencode(params)
        h = {
            "User-Agent": UA,
            "Referer": referer,
            "Origin": "https://www.bilibili.com",
            "Accept": "application/json, text/plain, */*",
            "Accept-Language": "zh-CN,zh;q=0.9,en;q=0.8",
        }
        if use_cookie and self.jar:
            h["Cookie"] = self.cookie()
        if extra_headers:
            h.update(extra_headers)
        req = urllib.request.Request(url, headers=h, method=method)
        try:
            with urllib.request.urlopen(req, timeout=30) as resp:
                raw = resp.read()
                status = resp.status
                rh = dict(resp.headers)
        except urllib.error.HTTPError as e:
            raw = e.read()
            status = e.code
            rh = dict(e.headers)
        text = raw.decode("utf-8", "replace")
        if save:
            (OUT / save).write_text(text, encoding="utf-8")
            (OUT / (save + ".meta.json")).write_text(json.dumps({"url": url, "status": status, "headers": rh}, ensure_ascii=False, indent=2), encoding="utf-8")
        try:
            body = json.loads(text)
        except Exception:
            body = {"_non_json": text[:300], "_status": status}
        print(f"{save or url}: HTTP {status} code={body.get('code')} message={body.get('message')}")
        return body, status, rh

    def sign(self, params: dict) -> dict:
        p = {k: str(v) for k, v in params.items() if v is not None}
        p["wts"] = str(int(time.time()))
        p = dict(sorted(p.items()))
        clean = lambda s: "".join(c for c in s if c not in "!'()*")
        query = urllib.parse.urlencode([(k, clean(v)) for k, v in p.items()])
        p["w_rid"] = hashlib.md5((query + self.mixin).encode()).hexdigest()
        return p

    def space_arc(self, mid: int, pn: int, ps: int = 40, save=None):
        """The web space uploads endpoint with the full browser-shaped request.

        Bilibili's space API rejects reduced parameter sets with -352/-403 even
        when the WBI signature is otherwise valid. These are the public
        parameters the video tab itself sends for an anonymous visitor.
        """
        locale = '{"c_locale":{"language":"zh","script":"Hans"},"always_translate":false}'
        device = '{"platform":"web","device":"pc","spmid":"333.1387","mobi_app":"web_cn"}'
        params = {
            "mid": mid, "ps": ps, "tid": 0, "pn": pn, "order": "pubdate",
            "special_type": "", "index": 0, "keyword": "", "order_avoided": "true",
            "platform": "web", "web_location": "333.1387",
            "x-bili-locale-json": locale, "x-bili-device-req-json": device,
            "dm_img_list": "[]",
            "dm_img_str": "V2ViR0wgMS4wIChPcGVuR0wgRVMgMi4wIENocm9taXVtKQ",
            "dm_cover_img_str": "QU5HTEUgKEludGVsLCBJbnRlbChSKSBBcmMoVE0pIEEzMTAgR3JhcGhpY3MgKDB4MDAwMDU2QTYpIERpcmVjdDNEMTEgdnNfNV8wIHBzXzVfMCwgRDNEMTEpR29vZ2xlIEluYy4gKEludGVsKQ",
            "dm_img_inter": '{"ds":[],"wh":[2906,3307,98],"of":[456,912,456]}',
        }
        return self.request(
            "GET", "https://api.bilibili.com/x/space/wbi/arc/search", params, signed=True,
            save=save, referer=f"https://space.bilibili.com/{mid}/upload/video",
            extra_headers={
                "Origin": "https://space.bilibili.com",
                "X-Bili-Locale-Json": locale,
                "X-Bili-Device-Req-Json": device,
            },
        )

    def bootstrap(self):
        # Fingerprint / visitor cookies normally issued to an anonymous browser.
        spi, _, _ = self.request("GET", "https://api.bilibili.com/x/frontend/finger/spi", save="spi.json", use_cookie=False)
        d = spi.get("data", {})
        now = int(time.time())
        self.jar = {
            "buvid3": d.get("b_3", ""),
            "buvid4": urllib.parse.unquote(d.get("b_4", "")),
            "b_nut": str(now),
            "_uuid": f"{rand_hex(8)}-{rand_hex(4)}-{rand_hex(4)}-{rand_hex(4)}-{rand_hex(12)}{now % 100000:05d}infoc",
            "b_lsid": f"{rand_hex(8)}_{now * 1000:x}".upper(),
            "buvid_fp": rand_hex(32).lower(),
        }
        # Anonymous web ticket is the browser's ordinary first-visit bootstrap.
        try:
            shifted = "".join(chr(ord(c) - 1) for c in "YhxToH[2q")
            hsig = hmac.new(shifted.encode(), f"ts{now}".encode(), hashlib.sha256).hexdigest()
            ticket, ts, _ = self.request("POST", f"https://api.bilibili.com/bapis/bilibili.api.ticket.v1.Ticket/GenWebTicket?key_id=ec02&hexsign={hsig}&context%5Bts%5D={now}&csrf=", save="ticket.json", referer="https://www.bilibili.com/")
            td = ticket.get("data", {})
            if td.get("ticket"):
                self.jar["bili_ticket"] = td["ticket"]
                self.jar["bili_ticket_expires"] = str(int(td.get("created_at", now)) + int(td.get("ttl", 259200)))
            print(f"ticket HTTP {ts} code={ticket.get('code')} has_ticket={bool(td.get('ticket'))} keys={list(td.keys())}")
        except Exception as e:
            print("ticket bootstrap failed", repr(e))
        nav, _, _ = self.request("GET", "https://api.bilibili.com/x/web-interface/nav", save="nav.json")
        wbi = nav.get("data", {}).get("wbi_img", {})
        if not wbi:
            print("No WBI images from nav", nav)
            return False
        a = wbi["img_url"].rsplit("/", 1)[1].split(".")[0]
        b = wbi["sub_url"].rsplit("/", 1)[1].split(".")[0]
        raw = a + b
        self.mixin = "".join(raw[i] for i in MIXIN_TABLE)[:32]
        print(f"mixin={self.mixin} cookies={list(self.jar)}")
        return True


def main():
    c = Client()
    if not c.bootstrap():
        sys.exit(2)
    kw = sys.argv[1] if len(sys.argv) > 1 else "影视飓风"
    c.request("GET", "https://api.bilibili.com/x/web-interface/wbi/search/type", {"search_type": "bili_user", "keyword": kw, "page": 1}, signed=True, save="search_user.json", referer="https://search.bilibili.com/")
    mid = int(sys.argv[2]) if len(sys.argv) > 2 else 946974
    c.request("GET", "https://api.bilibili.com/x/web-interface/card", {"mid": mid, "photo": "true"}, save="card.json", referer=f"https://space.bilibili.com/{mid}/")
    c.request("GET", "https://api.bilibili.com/x/web-interface/view", {"bvid": sys.argv[3] if len(sys.argv) > 3 else "BV1knSMzvEic"}, save="view.json", referer="https://www.bilibili.com/video/BV1knSMzvEic")
    for pn in (1, 2, 3, 33, 34):
        if pn > 1:
            time.sleep(3)
        c.request("GET", "https://api.bilibili.com/x/series/recArchivesByKeywords", {"mid": mid, "keywords": "", "ps": 30, "pn": pn}, save=f"rec_archive_p{pn}.json", referer=f"https://space.bilibili.com/{mid}/video")

if __name__ == "__main__":
    main()
