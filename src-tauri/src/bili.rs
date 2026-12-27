//! Bilibili public Web API adapter.
//!
//! Only anonymous, public endpoints are used. The client performs the normal
//! anonymous visitor bootstrap (device cookies + WBI keys), signs its own
//! requests, and surfaces platform risk-control responses instead of trying to
//! bypass them. No login cookies are read from a browser or persisted.

use hmac::{Hmac, Mac};
use md5::{Digest, Md5};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use rand::Rng;
use reqwest::{Client, Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex as AsyncMutex, RwLock};

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const MIXIN_TABLE: [usize; 64] = [
    46, 47, 18, 2, 53, 8, 23, 32, 15, 50, 10, 31, 58, 3, 45, 35, 27, 43, 5, 49, 33, 9, 42, 19,
    29, 28, 14, 39, 12, 38, 41, 13, 37, 48, 7, 16, 24, 55, 40, 61, 26, 17, 0, 1, 60, 51, 30, 4,
    22, 25, 54, 21, 56, 59, 6, 63, 57, 62, 11, 36, 20, 34, 44, 52,
];
const ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');
/// Start-to-start spacing for ordinary Web API calls. Detail workers share
/// this pacer, so increasing concurrency never exceeds this request rate.
const API_REQUEST_GAP_MS: u64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Risk,
    Network,
    Parse,
    Api,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct BiliError {
    pub kind: ErrorKind,
    pub message: String,
    pub code: Option<i64>,
    pub http: Option<u16>,
    pub wait_secs: Option<u64>,
}

impl BiliError {
    pub fn risk(code: Option<i64>, http: Option<u16>, message: impl Into<String>, wait_secs: Option<u64>) -> Self {
        Self { kind: ErrorKind::Risk, message: message.into(), code, http, wait_secs }
    }
    pub fn network(message: impl Into<String>) -> Self {
        Self { kind: ErrorKind::Network, message: message.into(), code: None, http: None, wait_secs: None }
    }
    pub fn parse(message: impl Into<String>) -> Self {
        Self { kind: ErrorKind::Parse, message: message.into(), code: None, http: None, wait_secs: None }
    }
    pub fn api(code: i64, message: impl Into<String>, http: Option<u16>) -> Self {
        Self { kind: ErrorKind::Api, message: message.into(), code: Some(code), http, wait_secs: None }
    }
    pub fn cancelled() -> Self {
        Self { kind: ErrorKind::Cancelled, message: "扫描已取消".into(), code: None, http: None, wait_secs: None }
    }
    pub fn is_risk(&self) -> bool {
        self.kind == ErrorKind::Risk
    }
    pub fn is_transient(&self) -> bool {
        self.kind == ErrorKind::Network || matches!(self.http, Some(500..=599))
    }
    pub fn is_not_found(&self) -> bool {
        matches!(self.code, Some(-404 | 62002 | 62004))
    }
    /// A safe, actionable message for the UI and logs. It never contains a URL.
    pub fn user_message(&self) -> String {
        match self.kind {
            ErrorKind::Risk => {
                let mut detail = String::new();
                if let Some(h) = self.http {
                    detail.push_str(&format!("HTTP {h}"));
                }
                if let Some(c) = self.code {
                    if !detail.is_empty() {
                        detail.push_str(" / ");
                    }
                    detail.push_str(&format!("错误码 {c}"));
                }
                if !detail.is_empty() {
                    format!("B 站暂时限制了请求（{detail}）。程序未绕过验证，请稍后重试；也可以直接在浏览器确认该 UP 主空间是否可正常打开。")
                } else {
                    format!("B 站暂时限制了请求。{}", self.message)
                }
            }
            ErrorKind::Network => format!("网络请求失败：{}。请检查网络或代理后重试。", self.message),
            ErrorKind::Parse => format!("B 站返回了无法识别的数据：{}。接口可能已调整，请稍后重试。", self.message),
            ErrorKind::Api => {
                if let Some(c) = self.code {
                    format!("B 站返回错误：{}（错误码 {c}）。", self.message)
                } else {
                    format!("B 站返回错误：{}。", self.message)
                }
            }
            ErrorKind::Cancelled => "扫描已取消".into(),
        }
    }
}

impl std::fmt::Display for BiliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.user_message())
    }
}

impl std::error::Error for BiliError {}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Creator {
    pub mid: u64,
    pub name: String,
    pub avatar: String,
    pub sign: String,
    pub fans: Option<u64>,
    pub videos: Option<u64>,
    pub official: String,
}

#[derive(Debug, Clone)]
pub struct SpaceItem {
    pub bvid: String,
    pub title: String,
    pub created: i64,
    pub author: String,
    pub mid: u64,
    pub length: String,
}

#[derive(Debug, Clone)]
pub struct SpacePage {
    pub pn: u32,
    pub ps: u32,
    pub count: u64,
    pub items: Vec<SpaceItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoPage {
    pub cid: u64,
    pub page: u32,
    pub part: String,
    pub duration: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoDetail {
    pub bvid: String,
    pub title: String,
    pub pubdate: i64,
    pub owner_mid: u64,
    pub owner_name: String,
    pub aid: u64,
    pub duration: u64,
    pub cover: String,
    pub pages: Vec<VideoPage>,
    pub pages_known: bool,
}

#[derive(Debug, Clone)]
pub struct DashTrack {
    pub id: i64,
    pub base_url: String,
    pub backup_urls: Vec<String>,
    pub bandwidth: u64,
    pub codecs: String,
    pub width: u32,
    pub height: u32,
    pub mime_type: String,
}

#[derive(Debug, Clone)]
pub struct DurlSegment {
    pub url: String,
    pub backup_urls: Vec<String>,
    pub length: u64,
    pub size: u64,
}

#[derive(Debug, Clone)]
pub struct PlayInfo {
    pub duration_ms: u64,
    pub quality: i64,
    pub videos: Vec<DashTrack>,
    pub audios: Vec<DashTrack>,
    pub durl: Vec<DurlSegment>,
    pub source_kind: String,
    pub quality_note: String,
}

#[derive(Clone)]
struct Session {
    cookies: BTreeMap<String, String>,
    mixin: String,
    ticket_expires: i64,
    ready: bool,
}

struct Inner {
    session: RwLock<Session>,
    http: Client,
    bootstrap_lock: AsyncMutex<()>,
    /// Next instant at which an ordinary API request may start.
    next_request_at: AsyncMutex<Instant>,
}

#[derive(Clone)]
pub struct BiliClient {
    inner: Arc<Inner>,
}

impl BiliClient {
    pub fn new() -> Self {
        let http = Client::builder()
            .user_agent(UA)
            .https_only(true)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(35))
            .build()
            .expect("build Bilibili HTTP client");
        Self {
            inner: Arc::new(Inner {
                session: RwLock::new(Session {
                    cookies: BTreeMap::new(),
                    mixin: String::new(),
                    ticket_expires: 0,
                    ready: false,
                }),
                http,
                bootstrap_lock: AsyncMutex::new(()),
                next_request_at: AsyncMutex::new(Instant::now()),
            }),
        }
    }

    fn cookie_header(cookies: &BTreeMap<String, String>) -> String {
        cookies
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    async fn send(
        http: &Client,
        method: Method,
        url: &str,
        query: &[(String, String)],
        cookies: Option<&str>,
        referer: &str,
        origin: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<(StatusCode, Option<u64>, Value), BiliError> {
        let mut req = http
            .request(method, url)
            .query(query)
            .header("Referer", referer)
            .header("Origin", origin)
            .header("Accept", "application/json, text/plain, */*")
            .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8");
        if let Some(c) = cookies {
            if !c.is_empty() {
                req = req.header("Cookie", c);
            }
        }
        for (k, v) in extra_headers {
            req = req.header(*k, *v);
        }
        let resp = req.send().await.map_err(|e| BiliError::network(e.to_string()))?;
        let status = resp.status();
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());
        let text = resp.text().await.map_err(|e| BiliError::network(e.to_string()))?;
        let parsed = serde_json::from_str::<Value>(&text).ok();
        let api_code = parsed.as_ref().and_then(|v| v.get("code")).and_then(Value::as_i64);
        let api_msg = parsed
            .as_ref()
            .and_then(|v| v.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if status == StatusCode::PRECONDITION_FAILED
            || status == StatusCode::TOO_MANY_REQUESTS
            || api_code == Some(-412)
            || api_code == Some(-352)
            || api_code == Some(-799)
            || api_code == Some(-509)
        {
            return Err(BiliError::risk(
                api_code,
                Some(status.as_u16()),
                if api_msg.is_empty() { "平台风控".into() } else { api_msg },
                retry_after,
            ));
        }
        if !status.is_success() {
            return Err(BiliError {
                kind: if status.is_server_error() { ErrorKind::Network } else { ErrorKind::Api },
                message: if api_msg.is_empty() {
                    format!("HTTP {}", status.as_u16())
                } else {
                    api_msg
                },
                code: api_code,
                http: Some(status.as_u16()),
                wait_secs: retry_after,
            });
        }
        match parsed {
            Some(v) => Ok((status, retry_after, v)),
            None => {
                let snippet: String = text.chars().take(80).collect();
                Err(BiliError::parse(format!("响应不是 JSON（{}）", snippet.replace('\n', " "))))
            }
        }
    }

    async fn bootstrap_session(http: &Client) -> Result<Session, BiliError> {
        let http = http.clone();
        // 1. Anonymous device identity, the same bootstrap a first-time browser does.
        let (_, _, spi) = Self::send(
            &http,
            Method::GET,
            "https://api.bilibili.com/x/frontend/finger/spi",
            &[],
            None,
            "https://www.bilibili.com/",
            "https://www.bilibili.com",
            &[],
        )
        .await?;
        let b3 = spi
            .pointer("/data/b_3")
            .and_then(Value::as_str)
            .ok_or_else(|| BiliError::parse("访客指纹接口缺少 b_3"))?
            .to_string();
        let b4 = spi
            .pointer("/data/b_4")
            .and_then(Value::as_str)
            .ok_or_else(|| BiliError::parse("访客指纹接口缺少 b_4"))?
            .to_string();
        let now = now_secs();
        let now_ms = now_millis();
        let mut cookies = BTreeMap::new();
        cookies.insert("buvid3".into(), b3);
        cookies.insert("buvid4".into(), b4);
        cookies.insert("b_nut".into(), now.to_string());
        cookies.insert(
            "_uuid".into(),
            format!(
                "{}-{}-{}-{}-{}{:05}infoc",
                rand_hex(8),
                rand_hex(4),
                rand_hex(4),
                rand_hex(4),
                rand_hex(12),
                now_ms % 100000
            ),
        );
        cookies.insert("b_lsid".into(), format!("{}_{:X}", rand_hex(8), now_ms));
        cookies.insert("buvid_fp".into(), rand_hex(32).to_lowercase());

        // 2. Ordinary anonymous web ticket (also gives fresh WBI keys).
        let ts = now.to_string();
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(b"XgwSnGZ1p")
            .map_err(|e| BiliError::network(e.to_string()))?;
        mac.update(format!("ts{ts}").as_bytes());
        let hexsign = hex::encode(mac.finalize().into_bytes());
        let ticket_query = vec![
            ("key_id".into(), "ec02".into()),
            ("hexsign".into(), hexsign),
            ("context[ts]".into(), ts.clone()),
            ("csrf".into(), String::new()),
        ];
        let mut ticket_expires = 0i64;
        let ticket_cookie = Self::cookie_header(&cookies);
        if let Ok((_, _, ticket)) = Self::send(
            &http,
            Method::POST,
            "https://api.bilibili.com/bapis/bilibili.api.ticket.v1.Ticket/GenWebTicket",
            &ticket_query,
            Some(&ticket_cookie),
            "https://www.bilibili.com/",
            "https://www.bilibili.com",
            &[],
        )
        .await
        {
            if let (Some(ticket_str), Some(created), Some(ttl)) = (
                ticket.pointer("/data/ticket").and_then(Value::as_str),
                ticket.pointer("/data/created_at").and_then(Value::as_i64),
                ticket.pointer("/data/ttl").and_then(Value::as_i64),
            ) {
                ticket_expires = created + ttl;
                cookies.insert("bili_ticket".into(), ticket_str.to_string());
                cookies.insert("bili_ticket_expires".into(), ticket_expires.to_string());
            }
        }

        // 3. WBI keys from nav (anonymous nav returns code -101 but includes wbi_img).
        let cookie = Self::cookie_header(&cookies);
        let (_, _, nav) = Self::send(
            &http,
            Method::GET,
            "https://api.bilibili.com/x/web-interface/nav",
            &[],
            Some(&cookie),
            "https://www.bilibili.com/",
            "https://www.bilibili.com",
            &[],
        )
        .await?;
        let img = nav.pointer("/data/wbi_img/img_url").and_then(Value::as_str);
        let sub = nav.pointer("/data/wbi_img/sub_url").and_then(Value::as_str);
        let mixin = match (img, sub) {
            (Some(img), Some(sub)) => {
                let a = img.rsplit('/').next().unwrap_or("").split('.').next().unwrap_or("");
                let b = sub.rsplit('/').next().unwrap_or("").split('.').next().unwrap_or("");
                wbi_mixin(a, b)
            }
            _ => return Err(BiliError::parse("nav 响应缺少 WBI 图片密钥")),
        };
        if mixin.len() != 32 {
            return Err(BiliError::parse("WBI 密钥长度异常"));
        }
        Ok(Session {
            cookies,
            mixin,
            ticket_expires: if ticket_expires == 0 { now + 3600 } else { ticket_expires },
            ready: true,
        })
    }

    async fn ensure_session(&self) -> Result<(), BiliError> {
        {
            let session = self.inner.session.read().await;
            if session.ready && now_secs() < session.ticket_expires - 300 {
                return Ok(());
            }
        }
        // Only one concurrent caller performs the visitor bootstrap. Others
        // wait here, then reuse the freshly installed session.
        let _guard = self.inner.bootstrap_lock.lock().await;
        {
            let session = self.inner.session.read().await;
            if session.ready && now_secs() < session.ticket_expires - 300 {
                return Ok(());
            }
        }
        let session = Self::bootstrap_session(&self.inner.http).await?;
        *self.inner.session.write().await = session;
        Ok(())
    }

    /// Signed, paced JSON API GET. Request starts are spaced by a shared pacer
    /// instead of holding a lock across network I/O, so detail workers can have
    /// a few requests in flight without exceeding the configured request rate.
    async fn api_get(
        &self,
        url: &str,
        mut params: Vec<(String, String)>,
        signed: bool,
        referer: &str,
        origin: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<Value, BiliError> {
        self.ensure_session().await?;
        // Reserve the next start slot. The mutex is released before sleeping,
        // so other workers can reserve subsequent slots and overlap latency.
        let wait = {
            let mut next = self.inner.next_request_at.lock().await;
            let now = Instant::now();
            let gap = Duration::from_millis(API_REQUEST_GAP_MS);
            if *next > now {
                let wait = *next - now;
                *next += gap;
                Some(wait)
            } else {
                *next = now + gap;
                None
            }
        };
        if let Some(wait) = wait {
            tokio::time::sleep(wait).await;
        }
        let (cookie, mixin) = {
            let session = self.inner.session.read().await;
            (Self::cookie_header(&session.cookies), session.mixin.clone())
        };
        if signed {
            params = sign_wbi(&mixin, &params, now_secs());
        }
        let http = self.inner.http.clone();
        let (_status, _, value) = Self::send(
            &http,
            Method::GET,
            url,
            &params,
            Some(&cookie),
            referer,
            origin,
            extra_headers,
        )
        .await?;
        let code = value.get("code").and_then(Value::as_i64).unwrap_or(0);
        if matches!(code, -412 | -352 | -799 | -509) {
            let message = value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("平台风控")
                .to_string();
            return Err(BiliError::risk(Some(code), Some(200), message, None));
        }
        if code != 0 {
            let message = value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("未知错误")
                .to_string();
            return Err(BiliError::api(code, message, None));
        }
        Ok(value)
    }

    pub async fn search_creator(&self, keyword: &str) -> Result<Vec<Creator>, BiliError> {
        let params = vec![
            ("search_type".into(), "bili_user".into()),
            ("keyword".into(), keyword.to_string()),
            ("page".into(), "1".into()),
        ];
        let value = self
            .api_get(
                "https://api.bilibili.com/x/web-interface/wbi/search/type",
                params,
                true,
                "https://search.bilibili.com/",
                "https://www.bilibili.com",
                &[],
            )
            .await?;
        let data = value.get("data").cloned().unwrap_or(Value::Null);
        if data.get("v_voucher").is_some() || data.get("result").is_none() {
            return Err(BiliError::risk(None, None, "搜索需要额外验证（v_voucher），请稍后重试或直接使用 UID／空间链接", None));
        }
        let mut out = Vec::new();
        if let Some(arr) = data.get("result").and_then(Value::as_array) {
            for item in arr.iter().take(20) {
                let mid = item
                    .get("mid")
                    .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                    .unwrap_or(0);
                let name = item.get("uname").and_then(Value::as_str).unwrap_or("");
                if mid == 0 || name.is_empty() {
                    continue;
                }
                let official = item
                    .pointer("/official_verify/desc")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                out.push(Creator {
                    mid,
                    name: strip_highlight(name),
                    avatar: normalize_image_url(item.get("face").and_then(Value::as_str).unwrap_or("")),
                    sign: item.get("usign").and_then(Value::as_str).unwrap_or("").to_string(),
                    fans: item.get("fans").and_then(Value::as_u64),
                    videos: item.get("videos").and_then(Value::as_u64),
                    official,
                });
            }
        }
        Ok(out)
    }

    pub async fn resolve_creator(&self, mid: u64) -> Result<Creator, BiliError> {
        let value = self
            .api_get(
                "https://api.bilibili.com/x/web-interface/card",
                vec![("mid".into(), mid.to_string()), ("photo".into(), "true".into())],
                false,
                &format!("https://space.bilibili.com/{mid}/"),
                "https://www.bilibili.com",
                &[],
            )
            .await?;
        let card = value.pointer("/data/card").ok_or_else(|| BiliError::parse("账号响应缺少 card"))?;
        let name = card.get("name").and_then(Value::as_str).unwrap_or("");
        if name.is_empty() {
            return Err(BiliError::not_found_creator(mid));
        }
        let official = card
            .pointer("/Official/title")
            .and_then(Value::as_str)
            .or_else(|| card.pointer("/Official/desc").and_then(Value::as_str))
            .unwrap_or("")
            .to_string();
        Ok(Creator {
            mid,
            name: name.to_string(),
            avatar: normalize_image_url(card.get("face").and_then(Value::as_str).unwrap_or("")),
            sign: card.get("sign").and_then(Value::as_str).unwrap_or("").to_string(),
            fans: card.get("fans").and_then(Value::as_u64),
            videos: value.pointer("/data/archive_count").and_then(Value::as_u64),
            official,
        })
    }

    pub async fn space_page(&self, mid: u64, pn: u32, ps: u32) -> Result<SpacePage, BiliError> {
        let locale = r#"{"c_locale":{"language":"zh","script":"Hans"},"always_translate":false}"#;
        let device = r#"{"platform":"web","device":"pc","spmid":"333.1387","mobi_app":"web_cn"}"#;
        let params: Vec<(String, String)> = vec![
            ("mid".into(), mid.to_string()),
            ("ps".into(), ps.to_string()),
            ("tid".into(), "0".into()),
            ("pn".into(), pn.to_string()),
            ("order".into(), "pubdate".into()),
            ("special_type".into(), String::new()),
            ("index".into(), "0".into()),
            ("keyword".into(), String::new()),
            ("order_avoided".into(), "true".into()),
            ("platform".into(), "web".into()),
            ("web_location".into(), "333.1387".into()),
            ("x-bili-locale-json".into(), locale.into()),
            ("x-bili-device-req-json".into(), device.into()),
            ("dm_img_list".into(), "[]".into()),
            ("dm_img_str".into(), "V2ViR0wgMS4wIChPcGVuR0wgRVMgMi4wIENocm9taXVtKQ".into()),
            (
                "dm_cover_img_str".into(),
                "QU5HTEUgKEludGVsLCBJbnRlbChSKSBBcmMoVE0pIEEzMTAgR3JhcGhpY3MgKDB4MDAwMDU2QTYpIERpcmVjdDNEMTEgdnNfNV8wIHBzXzVfMCwgRDNEMTEpR29vZ2xlIEluYy4gKEludGVsKQ".into(),
            ),
            ("dm_img_inter".into(), r#"{"ds":[],"wh":[2906,3307,98],"of":[456,912,456]}"#.into()),
        ];
        let value = self
            .api_get(
                "https://api.bilibili.com/x/space/wbi/arc/search",
                params,
                true,
                &format!("https://space.bilibili.com/{mid}/upload/video"),
                "https://space.bilibili.com",
                &[
                    ("X-Bili-Locale-Json", locale),
                    ("X-Bili-Device-Req-Json", device),
                ],
            )
            .await?;
        let data = value.get("data").ok_or_else(|| BiliError::parse("投稿列表缺少 data"))?;
        let page = data.get("page").ok_or_else(|| BiliError::parse("投稿列表缺少 page"))?;
        let page_pn = page.get("pn").and_then(Value::as_u64).unwrap_or(0) as u32;
        let page_ps = page.get("ps").and_then(Value::as_u64).unwrap_or(0) as u32;
        let count = page.get("count").and_then(Value::as_u64).unwrap_or(0);
        let mut items = Vec::new();
        if let Some(arr) = data.pointer("/list/vlist").and_then(Value::as_array) {
            for item in arr {
                let bvid = item.get("bvid").and_then(Value::as_str).unwrap_or("");
                if bvid.is_empty() {
                    continue;
                }
                let item_mid = item
                    .get("mid")
                    .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                    .unwrap_or(0);
                items.push(SpaceItem {
                    bvid: bvid.to_string(),
                    title: item.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
                    created: item
                        .get("created")
                        .and_then(Value::as_i64)
                        .or_else(|| item.get("pubdate").and_then(Value::as_i64))
                        .unwrap_or(0),
                    author: item.get("author").and_then(Value::as_str).unwrap_or("").to_string(),
                    mid: item_mid,
                    length: item.get("length").and_then(Value::as_str).unwrap_or("").to_string(),
                });
            }
        }
        Ok(SpacePage { pn: page_pn, ps: page_ps, count, items })
    }

    pub async fn view(&self, bvid: &str) -> Result<VideoDetail, BiliError> {
        let value = self
            .api_get(
                "https://api.bilibili.com/x/web-interface/view",
                vec![("bvid".into(), bvid.to_string())],
                false,
                &format!("https://www.bilibili.com/video/{bvid}/"),
                "https://www.bilibili.com",
                &[],
            )
            .await?;
        let data = value.get("data").ok_or_else(|| BiliError::parse("详情响应缺少 data"))?;
        let owner_mid = data.pointer("/owner/mid").and_then(Value::as_u64).unwrap_or(0);
        let owner_name = data.pointer("/owner/name").and_then(Value::as_str).unwrap_or("").to_string();
        let title = data.get("title").and_then(Value::as_str).unwrap_or("").to_string();
        let pubdate = data.get("pubdate").and_then(Value::as_i64).unwrap_or(0);
        let cid = data.get("cid").and_then(Value::as_u64).unwrap_or(0);
        let duration = data.get("duration").and_then(Value::as_u64).unwrap_or(0);
        let mut pages: Vec<VideoPage> = Vec::new();
        if let Some(arr) = data.get("pages").and_then(Value::as_array) {
            for (i, p) in arr.iter().enumerate() {
                let p_cid = p.get("cid").and_then(Value::as_u64).unwrap_or(0);
                if p_cid == 0 {
                    continue;
                }
                pages.push(VideoPage {
                    cid: p_cid,
                    page: p.get("page").and_then(Value::as_u64).unwrap_or((i + 1) as u64) as u32,
                    part: p.get("part").and_then(Value::as_str).unwrap_or(&title).to_string(),
                    duration: p.get("duration").and_then(Value::as_u64).unwrap_or(0),
                });
            }
        }
        let pages_known = !pages.is_empty();
        if pages.is_empty() && cid > 0 {
            pages.push(VideoPage { cid, page: 1, part: title.clone(), duration });
        }
        pages.sort_by_key(|p| p.page);
        Ok(VideoDetail {
            bvid: bvid.to_string(),
            title,
            pubdate,
            owner_mid,
            owner_name,
            aid: data.get("aid").and_then(Value::as_u64).unwrap_or(0),
            duration,
            cover: normalize_image_url(data.get("pic").and_then(Value::as_str).unwrap_or("")),
            pages,
            pages_known,
        })
    }

    pub async fn playurl(&self, bvid: &str, cid: u64) -> Result<PlayInfo, BiliError> {
        let referer = format!("https://www.bilibili.com/video/{bvid}/");
        let base_params = vec![
            ("bvid".into(), bvid.to_string()),
            ("cid".into(), cid.to_string()),
            ("qn".into(), "127".into()),
            ("fnval".into(), "4048".into()),
            ("fnver".into(), "0".into()),
            ("fourk".into(), "1".into()),
        ];

        // 1) HTML5/MP4 endpoint. For anonymous web clients this endpoint can
        //    return a progressive 1080P H.264 + AAC MP4 (the DASH branch below
        //    is usually capped at 480P under the same anonymous identity).
        let mut html5_params = base_params.clone();
        html5_params.push(("platform".into(), "html5".into()));
        html5_params.push(("high_quality".into(), "1".into()));
        let html5_result = self
            .api_get(
                "https://api.bilibili.com/x/player/wbi/playurl",
                html5_params,
                true,
                &referer,
                "https://www.bilibili.com",
                &[],
            )
            .await;
        let html5_candidate = match html5_result {
            Ok(value) => value.get("data").map(parse_play_data).filter(|play| {
                // Multi-segment durl needs lossless concatenation which this
                // version does not implement; keep DASH as the safe fallback.
                play.durl.len() == 1 && !play.durl[0].url.is_empty()
            }),
            Err(e) if e.is_risk() => return Err(e),
            Err(_) => None,
        };

        // 2) DASH endpoint: richer tracks for the same anonymous identity and
        //    the only option when HTML5 offers no usable progressive MP4.
        let dash_result = self
            .api_get(
                "https://api.bilibili.com/x/player/wbi/playurl",
                base_params,
                true,
                &referer,
                "https://www.bilibili.com",
                &[],
            )
            .await;
        let dash_candidate = match dash_result {
            Ok(value) => Some(
                value
                    .get("data")
                    .map(parse_play_data)
                    .ok_or_else(|| BiliError::parse("取流响应缺少 data"))?,
            ),
            Err(e) if e.is_risk() => {
                // A valid HTML5 stream already in hand is preferable to
                // failing the part because the secondary DASH request was
                // rate-limited. Do not hide the risk when no fallback exists.
                if html5_candidate.is_some() {
                    return Ok(html5_candidate.unwrap());
                }
                return Err(e);
            }
            Err(_) => None,
        };

        match (html5_candidate, dash_candidate) {
            (Some(mut html5), Some(dash)) => {
                // Compare actual quality tiers. On a tie prefer DASH (separate
                // H.264/AAC tracks, precise codec choice and resumable tracks).
                let html_desc = describe_progressive(&html5);
                let dash_desc = describe_dash(&dash);
                if progressive_rank(&html5) > best_dash_rank(&dash) {
                    html5.source_kind = "html5_mp4".into();
                    html5.quality_note = format!("{html_desc}；{dash_desc}。选用直连 MP4");
                    Ok(html5)
                } else {
                    let mut dash = dash;
                    dash.source_kind = "dash".into();
                    dash.quality_note = format!("{html_desc}；{dash_desc}。选用 DASH");
                    Ok(dash)
                }
            }
            (Some(mut html5), None) => {
                let desc = describe_progressive(&html5);
                html5.source_kind = "html5_mp4".into();
                html5.quality_note = format!("{desc}；未取得可用 DASH");
                Ok(html5)
            }
            (None, Some(mut dash)) => {
                let desc = describe_dash(&dash);
                dash.source_kind = "dash".into();
                dash.quality_note = format!("{desc}；未取得可用直连 MP4");
                Ok(dash)
            }
            (None, None) => Err(BiliError::parse("HTML5 与 DASH 取流接口均未返回可用数据")),
        }
    }
}

/// Approximate visual resolution tier for Bilibili quality ids. Used only to
/// compare the HTML5 progressive MP4 with DASH tracks; the final Excel quality
/// is always measured from the delivered file with ffprobe.
pub fn quality_rank(quality_id: i64) -> u32 {
    match quality_id {
        16 => 360,
        32 => 480,
        64 | 74 => 720,
        80 | 112 | 116 => 1080,
        120 | 125 | 126 => 2160,
        127 => 4320,
        _ => 0,
    }
}

fn supported_dash_video(v: &DashTrack) -> bool {
    let codec = v.codecs.to_ascii_lowercase();
    let mime_mp4 = v.mime_type.to_ascii_lowercase().contains("mp4");
    codec.starts_with("avc1")
        || (mime_mp4 && (codec.starts_with("hev1") || codec.starts_with("hvc1") || codec.starts_with("av01")))
}

fn best_dash_rank(play: &PlayInfo) -> u32 {
    play.videos
        .iter()
        .filter(|v| supported_dash_video(v))
        .map(|v| quality_rank(v.id))
        .max()
        .unwrap_or(0)
}

fn describe_progressive(play: &PlayInfo) -> String {
    let rank = progressive_rank(play);
    if rank == 0 {
        format!("直连 MP4 档位 {}（规格未知）", play.quality)
    } else {
        format!("直连 MP4 档位 {}（约 {}P）", play.quality, rank)
    }
}

fn describe_dash(play: &PlayInfo) -> String {
    let best = play
        .videos
        .iter()
        .filter(|v| supported_dash_video(v))
        .max_by_key(|v| (v.height, v.bandwidth));
    match best {
        Some(v) => format!("DASH 最高 {}×{} · {}", v.width, v.height, v.codecs),
        None => "DASH 无可用视频轨".into(),
    }
}

fn progressive_rank(play: &PlayInfo) -> u32 {
    if play.durl.len() == 1 && !play.durl[0].url.is_empty() {
        quality_rank(play.quality)
    } else {
        0
    }
}

fn normalize_media_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("//") {
        format!("https://{rest}")
    } else if let Some(rest) = url.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        url.to_string()
    }
}

/// Convert a `playurl` data object into the internal representation. Shared
/// by the HTML5 (durl) and DASH branches so both follow the same duration and
/// URL normalization rules.
fn parse_play_data(data: &Value) -> PlayInfo {
    // `timelength` is milliseconds, while `dash.duration` is integer seconds.
    // Prefer timelength; fall back to seconds × 1000 and finally durl length.
    let timelength = data.get("timelength").and_then(Value::as_u64).unwrap_or(0);
    let dash_seconds = data
        .pointer("/dash/duration")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let mut duration_ms = if timelength > 0 { timelength } else { dash_seconds.saturating_mul(1000) };
    let quality = data.get("quality").and_then(Value::as_i64).unwrap_or(0);
    let mut videos = Vec::new();
    let mut audios = Vec::new();
    if let Some(dash) = data.get("dash") {
        if let Some(arr) = dash.get("video").and_then(Value::as_array) {
            for v in arr {
                let base = v.get("baseUrl").or_else(|| v.get("base_url")).and_then(Value::as_str).unwrap_or("");
                if base.is_empty() {
                    continue;
                }
                let backups = string_list(v.get("backupUrl").or_else(|| v.get("backup_url")))
                    .into_iter()
                    .map(|u| normalize_media_url(&u))
                    .collect();
                videos.push(DashTrack {
                    id: v.get("id").and_then(Value::as_i64).unwrap_or(0),
                    base_url: normalize_media_url(base),
                    backup_urls: backups,
                    bandwidth: v.get("bandwidth").and_then(Value::as_u64).unwrap_or(0),
                    codecs: v.get("codecs").and_then(Value::as_str).unwrap_or("").to_string(),
                    width: v.get("width").and_then(Value::as_u64).unwrap_or(0) as u32,
                    height: v.get("height").and_then(Value::as_u64).unwrap_or(0) as u32,
                    mime_type: v.get("mimeType").or_else(|| v.get("mime_type")).and_then(Value::as_str).unwrap_or("").to_string(),
                });
            }
        }
        if let Some(arr) = dash.get("audio").and_then(Value::as_array) {
            for a in arr {
                let base = a.get("baseUrl").or_else(|| a.get("base_url")).and_then(Value::as_str).unwrap_or("");
                if base.is_empty() {
                    continue;
                }
                let backups = string_list(a.get("backupUrl").or_else(|| a.get("backup_url")))
                    .into_iter()
                    .map(|u| normalize_media_url(&u))
                    .collect();
                audios.push(DashTrack {
                    id: a.get("id").and_then(Value::as_i64).unwrap_or(0),
                    base_url: normalize_media_url(base),
                    backup_urls: backups,
                    bandwidth: a.get("bandwidth").and_then(Value::as_u64).unwrap_or(0),
                    codecs: a.get("codecs").and_then(Value::as_str).unwrap_or("").to_string(),
                    width: 0,
                    height: 0,
                    mime_type: a.get("mimeType").or_else(|| a.get("mime_type")).and_then(Value::as_str).unwrap_or("").to_string(),
                });
            }
        }
    }
    let mut durl = Vec::new();
    if let Some(arr) = data.get("durl").and_then(Value::as_array) {
        for seg in arr {
            let url = seg.get("url").and_then(Value::as_str).unwrap_or("");
            if url.is_empty() {
                continue;
            }
            durl.push(DurlSegment {
                url: normalize_media_url(url),
                backup_urls: string_list(seg.get("backup_url").or_else(|| seg.get("backupUrl")))
                    .into_iter()
                    .map(|u| normalize_media_url(&u))
                    .collect(),
                length: seg.get("length").and_then(Value::as_u64).unwrap_or(0),
                size: seg.get("size").and_then(Value::as_u64).unwrap_or(0),
            });
        }
    }
    if duration_ms == 0 {
        duration_ms = durl.first().map(|d| d.length).unwrap_or(0);
    }
    PlayInfo { duration_ms, quality, videos, audios, durl, source_kind: String::new(), quality_note: String::new() }
}

impl BiliError {
    fn not_found_creator(mid: u64) -> Self {
        BiliError::api(-404, format!("没有找到 UID {mid} 对应的账号"), None)
    }
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}
fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}
fn rand_hex(n: usize) -> String {
    let mut rng = rand::thread_rng();
    (0..n).map(|_| char::from_digit(rng.gen_range(0..16), 16).unwrap().to_ascii_uppercase()).collect()
}
fn wbi_mixin(img_key: &str, sub_key: &str) -> String {
    let raw = format!("{img_key}{sub_key}");
    let chars: Vec<char> = raw.chars().collect();
    MIXIN_TABLE.iter().filter_map(|&i| chars.get(i).copied()).take(32).collect()
}
fn wbi_encode(s: &str) -> String {
    let cleaned: String = s.chars().filter(|c| !"!'()*".contains(*c)).collect();
    utf8_percent_encode(&cleaned, ENCODE_SET).to_string()
}
/// Generate WBI query params. Kept public for deterministic unit tests.
pub fn sign_wbi(mixin: &str, params: &[(String, String)], wts: i64) -> Vec<(String, String)> {
    let mut sorted: BTreeMap<String, String> = params.iter().cloned().collect();
    sorted.insert("wts".into(), wts.to_string());
    let canonical = sorted
        .iter()
        .map(|(k, v)| format!("{}={}", wbi_encode(k), wbi_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let mut hasher = Md5::new();
    hasher.update(format!("{canonical}{mixin}").as_bytes());
    let rid = hex::encode(hasher.finalize());
    let mut out: Vec<(String, String)> = sorted.into_iter().collect();
    out.push(("w_rid".into(), rid));
    out
}
fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(ToString::to_string).collect())
        .unwrap_or_default()
}
fn normalize_image_url(s: &str) -> String {
    if s.starts_with("//") {
        format!("https:{s}")
    } else if s.starts_with("http://") {
        s.replacen("http://", "https://", 1)
    } else {
        s.to_string()
    }
}
fn strip_highlight(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixin_is_reordered() {
        let m = wbi_mixin(
            "7cd084941338484aae1ad9425b84077c",
            "4932caff0ff746eab6f01bf08b70ac45",
        );
        assert_eq!(m, "ea1db124af3c7062474693fa704f4ff8");
    }

    #[test]
    fn wbi_sign_is_stable_and_filters_reserved_chars() {
        let params = vec![
            ("foo".into(), "one two".into()),
            ("bar".into(), "hi!'()*".into()),
            ("baz".into(), "中文".into()),
        ];
        let out = sign_wbi("abcd", &params, 1700000000);
        let rid = out.iter().find(|(k, _)| k == "w_rid").unwrap().1.clone();
        assert_eq!(rid.len(), 32);
        let again = sign_wbi("abcd", &params, 1700000000);
        assert_eq!(out, again);
        let changed = sign_wbi("abcde", &params, 1700000000);
        assert_ne!(rid, changed.iter().find(|(k, _)| k == "w_rid").unwrap().1);
    }

    #[test]
    fn html5_1080p_beats_anonymous_dash_480p_selection() {
        let html5 = serde_json::json!({
            "quality": 80,
            "format": "mp4",
            "timelength": 22911,
            "durl": [{
                "url": "http://upos.example.invalid/video-1080.mp4",
                "backup_url": ["//backup.example.invalid/video-1080.mp4"],
                "size": 7442584,
                "length": 22911
            }]
        });
        let dash = serde_json::json!({
            "quality": 64,
            "timelength": 22911,
            "dash": {
                "duration": 23,
                "video": [
                    {"id": 32, "baseUrl": "https://cdn.invalid/480.m4s", "codecs": "avc1.64001F", "width": 852, "height": 480, "mimeType": "video/mp4", "bandwidth": 772642},
                    {"id": 16, "baseUrl": "https://cdn.invalid/360.m4s", "codecs": "avc1.64001E", "width": 640, "height": 360, "mimeType": "video/mp4", "bandwidth": 350860}
                ],
                "audio": [{"id": 30280, "baseUrl": "https://cdn.invalid/a.m4s", "codecs": "mp4a.40.2", "mimeType": "audio/mp4", "bandwidth": 127905}]
            }
        });
        let html = parse_play_data(&html5);
        let dash = parse_play_data(&dash);
        assert_eq!(html.quality, 80);
        assert_eq!(html.durl[0].url, "https://upos.example.invalid/video-1080.mp4");
        assert_eq!(html.durl[0].backup_urls[0], "https://backup.example.invalid/video-1080.mp4");
        assert_eq!(quality_rank(80), 1080);
        assert_eq!(quality_rank(32), 480);
        assert_eq!(quality_rank(16), 360);
        assert_eq!(progressive_rank(&html), 1080);
        assert_eq!(best_dash_rank(&dash), 480);
        assert!(progressive_rank(&html) > best_dash_rank(&dash));
        assert_eq!(html.duration_ms, 22911);
        assert_eq!(dash.duration_ms, 22911);
    }

    #[test]
    fn equal_or_unknown_quality_does_not_select_a_bad_html5_candidate() {
        let html5_360 = serde_json::json!({"quality": 16, "durl": [{"url": "https://cdn.invalid/360.mp4", "size": 1, "length": 1000}]});
        let dash_360 = serde_json::json!({"quality": 16, "dash": {"video": [{"id": 16, "baseUrl": "https://cdn.invalid/v.m4s", "codecs": "avc1.64001E", "mimeType": "video/mp4"}]}});
        let html = parse_play_data(&html5_360);
        let dash = parse_play_data(&dash_360);
        assert_eq!(progressive_rank(&html), best_dash_rank(&dash));
        assert!(!(progressive_rank(&html) > best_dash_rank(&dash)));
        let multi = serde_json::json!({"quality": 80, "durl": [{"url": "https://a/1.mp4"}, {"url": "https://a/2.mp4"}]});
        assert_eq!(progressive_rank(&parse_play_data(&multi)), 0);
    }
}
