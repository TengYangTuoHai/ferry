//! Minimal WebDAV probe (Phase 0): verifies PROPFIND / MKCOL / PUT / GET / MOVE / DELETE.
//!
//! Sync itself is V1; this only validates a server and the transport basics.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use md5::{Digest as _, Md5};
use rand::RngCore;
use sha2::Sha256;
use ureq::{Agent, RequestExt, http};
use url::Url;
use uuid::Uuid;

const PROPFIND_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getetag/></d:prop></d:propfind>"#;

pub(crate) struct WebDav {
    base: Url,
    auth: Option<String>,
    username: String,
    password: String,
    nonce_count: AtomicU32,
    agent: Agent,
}

struct Reply {
    status: u16,
    body: Vec<u8>,
    www_authenticate: Option<String>,
}

impl Reply {
    fn text(&self) -> String {
        let s = String::from_utf8_lossy(&self.body);
        let trimmed: String = s.chars().take(300).collect();
        trimmed.replace(['\n', '\r'], " ")
    }
}

impl WebDav {
    pub(crate) fn new(url: &str, username: &str, password: &str) -> Result<Self, String> {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return Err("请填写 WebDAV 地址".to_owned());
        }
        let mut parsed = Url::parse(trimmed).map_err(|e| format!("WebDAV 地址无效: {e}"))?;
        match parsed.scheme() {
            "https" => {}
            "http" => {
                let host = parsed.host_str().unwrap_or("");
                if !matches!(host, "localhost" | "127.0.0.1" | "::1") {
                    return Err("WebDAV 必须使用 HTTPS（仅 localhost 允许 HTTP 测试）".to_owned());
                }
            }
            other => return Err(format!("不支持的 WebDAV 协议: {other}")),
        }
        if !parsed.path().ends_with('/') {
            let path = format!("{}/", parsed.path());
            parsed.set_path(&path);
        }
        let auth = if username.is_empty() && password.is_empty() {
            None
        } else {
            Some(format!(
                "Basic {}",
                BASE64.encode(format!("{username}:{password}"))
            ))
        };
        let mut builder = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .allow_non_standard_methods(true)
            // Keep Basic auth when a WebDAV server redirects within its host.
            .redirect_auth_headers(ureq::config::RedirectAuthHeaders::SameHost);
        if std::env::var("FERRY_WEBDAV_INSECURE").ok().as_deref() == Some("1") {
            builder = builder.tls_config(
                ureq::tls::TlsConfig::builder()
                    .disable_verification(true)
                    .build(),
            );
        }
        let agent: Agent = builder.build().into();
        Ok(Self {
            base: parsed,
            auth,
            username: username.to_owned(),
            password: password.to_owned(),
            nonce_count: AtomicU32::new(0),
            agent,
        })
    }

    fn child(&self, segment: &str) -> Result<Url, String> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| "WebDAV 地址不能作为目录使用".to_owned())?
            .pop_if_empty()
            .push(segment);
        Ok(url)
    }

    fn child_of(&self, parent: &Url, segment: &str) -> Result<Url, String> {
        let mut url = parent.clone();
        if !url.path().ends_with('/') {
            let path = format!("{}/", url.path());
            url.set_path(&path);
        }
        url.path_segments_mut()
            .map_err(|_| "WebDAV 地址不能作为目录使用".to_owned())?
            .pop_if_empty()
            .push(segment);
        Ok(url)
    }

    pub(crate) fn url_segments(&self, segments: &[&str]) -> Result<Url, String> {
        let mut url = self.base.clone();
        {
            let mut parts = url
                .path_segments_mut()
                .map_err(|_| "WebDAV 地址不能作为目录使用".to_owned())?;
            parts.pop_if_empty();
            for segment in segments {
                parts.push(segment);
            }
        }
        Ok(url)
    }

    pub(crate) fn propfind_names(&self, segments: &[&str], depth: &str) -> Result<Vec<String>, String> {
        let url = self.url_segments(segments)?;
        let reply = self.send(
            "PROPFIND",
            &url,
            &[("Depth", depth), ("Content-Type", "application/xml; charset=utf-8")],
            Some(PROPFIND_BODY.as_bytes().to_vec()),
        )?;
        if reply.status != 207 && reply.status != 200 {
            return Err(format!("PROPFIND {} 失败：HTTP {}", url.path(), reply.status));
        }
        let xml = String::from_utf8_lossy(&reply.body);
        let requested_last = segments.last().copied().unwrap_or("");
        Ok(parse_href_names(&xml, requested_last))
    }

    pub(crate) fn mkcol_segments(&self, segments: &[&str]) -> Result<(), String> {
        let url = self.url_segments(segments)?;
        let reply = self.send("MKCOL", &url, &[], None)?;
        if matches!(reply.status, 200 | 201 | 204 | 405) {
            Ok(())
        } else {
            Err(format!("MKCOL {} 失败：HTTP {}", url.path(), reply.status))
        }
    }

    pub(crate) fn ensure_dirs(&self, segments: &[&str]) -> Result<(), String> {
        for i in 1..=segments.len() {
            self.mkcol_segments(&segments[..i])?;
        }
        Ok(())
    }

    pub(crate) fn put(&self, segments: &[&str], body: Vec<u8>) -> Result<(), String> {
        let url = self.url_segments(segments)?;
        let reply = self.send(
            "PUT",
            &url,
            &[("Content-Type", "application/octet-stream")],
            Some(body),
        )?;
        if matches!(reply.status, 200 | 201 | 204) {
            Ok(())
        } else {
            Err(format!("PUT {} 失败：HTTP {}（{}）", url.path(), reply.status, reply.text()))
        }
    }

    pub(crate) fn delete(&self, segments: &[&str]) -> Result<(), String> {
        let url = self.url_segments(segments)?;
        let reply = self.send("DELETE", &url, &[], None)?;
        if matches!(reply.status, 200 | 204 | 404) {
            Ok(())
        } else {
            Err(format!("DELETE {} 失败：HTTP {}", url.path(), reply.status))
        }
    }

    pub(crate) fn get(&self, segments: &[&str]) -> Result<Vec<u8>, String> {
        let url = self.url_segments(segments)?;
        let reply = self.send("GET", &url, &[], None)?;
        if reply.status == 200 {
            Ok(reply.body)
        } else {
            Err(format!("GET {} 失败：HTTP {}", url.path(), reply.status))
        }
    }

    fn send(
        &self,
        method: &str,
        url: &Url,
        headers: &[(&str, &str)],
        body: Option<Vec<u8>>,
    ) -> Result<Reply, String> {
        let first = self.send_auth(method, url, headers, body.clone(), self.auth.as_deref())?;
        if first.status != 401 {
            return Ok(first);
        }
        let Some(challenge) = first.www_authenticate.as_deref() else {
            return Ok(first);
        };
        if !challenge.trim_start().to_ascii_lowercase().starts_with("digest ") {
            return Ok(first);
        }
        let Some(auth) = self.digest_authorization(method, url, challenge)? else {
            return Ok(first);
        };
        self.send_auth(method, url, headers, body, Some(&auth))
    }

    fn send_auth(
        &self,
        method: &str,
        url: &Url,
        headers: &[(&str, &str)],
        body: Option<Vec<u8>>,
        auth: Option<&str>,
    ) -> Result<Reply, String> {
        let parsed_method =
            http::Method::from_bytes(method.as_bytes()).map_err(|e| format!("HTTP 方法无效: {e}"))?;
        let mut builder = http::Request::builder()
            .method(parsed_method)
            .uri(url.as_str())
            .header("User-Agent", "Ferry/0.1 (WebDAV)");
        if let Some(auth) = auth {
            builder = builder.header("Authorization", auth);
        }
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder
            .body(body.unwrap_or_default())
            .map_err(|e| format!("构造 WebDAV 请求失败: {e}"))?;
        let mut response = request
            .with_agent(&self.agent)
            .run()
            .map_err(|e| format!("{method} {} 失败: {e}", url.path()))?;
        let status = response.status().as_u16();
        let www_authenticate = response
            .headers()
            .get("www-authenticate")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let body = response
            .body_mut()
            .read_to_vec()
            .map_err(|e| format!("读取 WebDAV 响应失败: {e}"))?;
        Ok(Reply {
            status,
            body,
            www_authenticate,
        })
    }

    fn digest_authorization(
        &self,
        method: &str,
        url: &Url,
        challenge: &str,
    ) -> Result<Option<String>, String> {
        let params = parse_digest_challenge(challenge);
        let realm = match params.get("realm") {
            Some(value) => value,
            None => return Ok(None),
        };
        let nonce = match params.get("nonce") {
            Some(value) => value,
            None => return Ok(None),
        };
        let algorithm = params.get("algorithm").map(|s| s.as_str()).unwrap_or("MD5");
        let qop = params
            .get("qop")
            .and_then(|value| value.split(',').map(str::trim).find(|q| *q == "auth"));
        let mut cnonce_bytes = [0u8; 8];
        rand::rngs::OsRng.fill_bytes(&mut cnonce_bytes);
        let cnonce = cnonce_bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let nc = self.nonce_count.fetch_add(1, Ordering::Relaxed) + 1;
        let nc = format!("{nc:08x}");
        let uri = match url.query() {
            Some(query) => format!("{}?{}", url.path(), query),
            None => url.path().to_owned(),
        };
        let response = digest_response(
            algorithm,
            &self.username,
            realm,
            &self.password,
            method,
            &uri,
            nonce,
            qop,
            &nc,
            &cnonce,
        )?;
        let mut header = format!(
            "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", response=\"{}\"",
            escape_digest(&self.username),
            escape_digest(realm),
            escape_digest(nonce),
            escape_digest(&uri),
            response
        );
        if let Some(qop) = qop {
            header.push_str(&format!(
                ", qop={qop}, nc={nc}, cnonce=\"{}\"",
                escape_digest(&cnonce)
            ));
        }
        if let Some(opaque) = params.get("opaque") {
            header.push_str(&format!(", opaque=\"{}\"", escape_digest(opaque)));
        }
        if let Some(algorithm) = params.get("algorithm") {
            header.push_str(&format!(", algorithm={algorithm}"));
        }
        Ok(Some(header))
    }
}

fn parse_digest_challenge(challenge: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let text = challenge
        .trim_start()
        .strip_prefix("Digest ")
        .or_else(|| challenge.trim_start().strip_prefix("digest "))
        .unwrap_or(challenge);
    let mut key = String::new();
    let mut value = String::new();
    let mut in_quotes = false;
    let mut pushing_value = false;
    let flush = |key: &mut String, value: &mut String, out: &mut HashMap<String, String>| {
        if !key.is_empty() {
            let v = value.trim().trim_matches('"').to_owned();
            out.insert(key.trim().to_ascii_lowercase(), v);
        }
        key.clear();
        value.clear();
    };
    for ch in text.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                if pushing_value {
                    value.push(ch);
                }
            }
            '=' if !in_quotes && !pushing_value => {
                pushing_value = true;
            }
            ',' if !in_quotes => {
                flush(&mut key, &mut value, &mut out);
                pushing_value = false;
            }
            c if pushing_value => value.push(c),
            c => key.push(c),
        }
    }
    flush(&mut key, &mut value, &mut out);
    out
}

fn escape_digest(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

#[allow(clippy::too_many_arguments)]
fn digest_response(
    algorithm: &str,
    username: &str,
    realm: &str,
    password: &str,
    method: &str,
    uri: &str,
    nonce: &str,
    qop: Option<&str>,
    nc: &str,
    cnonce: &str,
) -> Result<String, String> {
    let alg = algorithm.trim().to_ascii_uppercase();
    let sess = alg.ends_with("-SESS");
    let hash = |text: &str| -> String {
        if alg.starts_with("SHA-256") {
            let mut hasher = Sha256::new();
            hasher.update(text.as_bytes());
            hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
        } else {
            let mut hasher = Md5::new();
            hasher.update(text.as_bytes());
            hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
        }
    };
    let mut ha1 = hash(&format!("{username}:{realm}:{password}"));
    if sess {
        ha1 = hash(&format!("{ha1}:{nonce}:{cnonce}"));
    }
    let ha2 = hash(&format!("{method}:{uri}"));
    let response = match qop {
        Some(qop) => hash(&format!("{ha1}:{nonce}:{nc}:{cnonce}:{qop}:{ha2}")),
        None => hash(&format!("{ha1}:{nonce}:{ha2}")),
    };
    if alg.starts_with("MD5") || alg.starts_with("SHA-256") {
        Ok(response)
    } else {
        Err(format!("不支持的 WebDAV Digest 算法: {algorithm}"))
    }
}

fn expect(status: u16, ok: &[u16], step: &str, reply: &Reply) -> Result<(), String> {
    if ok.contains(&status) {
        Ok(())
    } else {
        Err(format!(
            "{step} 失败：HTTP {status}（{}）",
            reply.text()
        ))
    }
}

/// Verifies WebDAV basics against `url`, then cleans up its probe directory.
/// Returns a JSON summary.
pub fn probe(url: &str, username: &str, password: &str) -> Result<String, String> {
    let dav = WebDav::new(url, username, password)?;
    let name = format!("ferry-probe-{}", Uuid::new_v4().simple());
    let dir = dav.child(&name)?;

    // 1. PROPFIND base
    let base_reply = dav.send(
        "PROPFIND",
        &dav.base,
        &[
            ("Depth", "0"),
            ("Content-Type", "application/xml; charset=utf-8"),
        ],
        Some(PROPFIND_BODY.as_bytes().to_vec()),
    )?;
    expect(
        base_reply.status,
        &[200, 207],
        "PROPFIND 基础目录（检查地址或应用专用密码）",
        &base_reply,
    )?;

    // 2. MKCOL probe directory
    let mkcol = dav.send("MKCOL", &dir, &[], None)?;
    expect(mkcol.status, &[200, 201, 204, 405], "MKCOL 创建目录", &mkcol)?;

    let file = dav.child_of(&dir, "probe.txt")?;
    let moved = dav.child_of(&dir, "probe-moved.txt")?;
    let payload = b"ferry-webdav-probe\n".to_vec();

    let result = (|| -> Result<(bool, bool), String> {
        // 3. PUT
        let put = dav.send(
            "PUT",
            &file,
            &[("Content-Type", "application/octet-stream")],
            Some(payload.clone()),
        )?;
        expect(put.status, &[200, 201, 204], "PUT 上传文件", &put)?;

        // 4. GET and verify
        let get = dav.send("GET", &file, &[], None)?;
        expect(get.status, &[200], "GET 下载文件", &get)?;
        if get.body != payload {
            return Err("GET 校验失败：读回内容与写入内容不一致".to_owned());
        }

        // 5. PROPFIND directory listing
        let list = dav.send(
            "PROPFIND",
            &dir,
            &[
                ("Depth", "1"),
                ("Content-Type", "application/xml; charset=utf-8"),
            ],
            Some(PROPFIND_BODY.as_bytes().to_vec()),
        )?;
        expect(list.status, &[200, 207], "PROPFIND 目录列表", &list)?;
        let listing = String::from_utf8_lossy(&list.body);
        if !listing.contains("probe.txt") {
            return Err("PROPFIND 目录列表中没有出现刚上传的文件".to_owned());
        }

        // 6. MOVE (optional but reported)
        let mv = dav.send("MOVE", &file, &[("Destination", moved.as_str()), ("Overwrite", "F")], None)?;
        let move_ok = matches!(mv.status, 200 | 201 | 204);
        if move_ok {
            let get_moved = dav.send("GET", &moved, &[], None)?;
            expect(get_moved.status, &[200], "MOVE 后 GET 校验", &get_moved)?;
        } else {
            // Fall back to deleting the original.
            let _ = dav.send("DELETE", &file, &[], None);
        }

        Ok((move_ok, true))
    })();

    // Cleanup regardless of result.
    let mut cleaned = true;
    for target in [&moved, &file] {
        let del = dav.send("DELETE", target, &[], None);
        if !matches!(del, Ok(r) if matches!(r.status, 200 | 204 | 404)) {
            cleaned = false;
        }
    }
    match dav.send("DELETE", &dir, &[], None) {
        Ok(r) if matches!(r.status, 200 | 204 | 404) => {}
        _ => cleaned = false,
    }

    let (move_ok, _) = result?;
    let summary = serde_json::json!({
        "ok": true,
        "url": dav.base.as_str(),
        "propfind": true,
        "mkcol": true,
        "put": true,
        "get": true,
        "move": move_ok,
        "cleanup": cleaned,
        "probeDir": name,
    });
    serde_json::to_string(&summary).map_err(|e| e.to_string())
}


fn xml_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

/// Extracts the last path segment of each `<...href>` value in a PROPFIND
/// multistatus response, skipping the requested directory itself.
fn parse_href_names(xml: &str, requested_last: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < xml.len() {
        let Some(rel) = xml[i..].find('<') else { break };
        let start = i + rel;
        let Some(gt_rel) = xml[start..].find('>') else { break };
        let tag_end = start + gt_rel;
        let tag = &xml[start + 1..tag_end];
        let trimmed = tag.trim_start_matches('/');
        let name = trimmed
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        let local = name.rsplit(':').next().unwrap_or(name);
        if !tag.starts_with('/') && local.eq_ignore_ascii_case("href") {
            let content_start = tag_end + 1;
            if let Some(close_rel) = xml[content_start..].find('<') {
                let raw = xml_unescape(xml[content_start..content_start + close_rel].trim());
                let path_part = if let Some(rest) = raw.find("://") {
                    let after = &raw[rest + 3..];
                    match after.find('/') {
                        Some(slash) => &after[slash..],
                        None => "/",
                    }
                } else {
                    raw.as_str()
                };
                let is_collection = path_part.ends_with('/');
                let last = path_part
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or("");
                if !last.is_empty() && !(is_collection && last == requested_last) {
                    out.push(last.to_owned());
                }
                i = content_start + close_rel;
                continue;
            }
        }
        i = tag_end + 1;
    }
    out
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc2617_digest_example() {
        let response = digest_response(
            "MD5",
            "Mufasa",
            "testrealm@host.com",
            "Circle Of Life",
            "GET",
            "/dir/index.html",
            "dcd98b7102dd2f0e8b11d0f600bfb0c093",
            Some("auth"),
            "00000001",
            "0a4f113b",
        )
        .unwrap();
        assert_eq!(response, "6629fae49393a05397450978507c4ef1");
    }

    #[test]
    fn parses_digest_challenge() {
        let params = parse_digest_challenge(
            "Digest realm=\"testrealm@host.com\", qop=\"auth,auth-int\", nonce=\"abc\", opaque=\"xyz\"",
        );
        assert_eq!(params.get("realm").map(String::as_str), Some("testrealm@host.com"));
        assert_eq!(params.get("qop").map(String::as_str), Some("auth,auth-int"));
        assert_eq!(params.get("nonce").map(String::as_str), Some("abc"));
    }
}
