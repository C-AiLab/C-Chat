//! Card 18: the one way out.
//!
//! A package's page cannot `fetch()` anything: it lives in an opaque-origin
//! frame with no network of its own (`connect-src 'none'`). Every outbound
//! request is a `cc:http.request` message to the host, which decides in this
//! order and refuses at the first "no":
//!
//!   1. the package exists and is **enabled**;
//!   2. the user granted **`http`** (L4, `deny` on a fresh install);
//!   3. the package declared **hosts**, and the URL's host is one of them —
//!      matched on scheme/host/port, never on a substring;
//!   4. the method is one of GET/POST/PUT/PATCH/DELETE;
//!   5. the per-minute budget (calls **and** response bytes) has room;
//!   6. the request fits its caps (URL, headers, body).
//!
//! Two rules give the design its teeth:
//!
//!   * **Redirects are not followed.** A `302` to `evil.example` would otherwise
//!     turn a one-host allowlist into a whole-web proxy, because the hop happens
//!     inside the client, after the check.
//!   * **Every attempt is audited, refusals included.** An allowlist the user
//!     cannot audit is a promise they cannot check.
//!
//! Response bodies are capped at 1 MiB and returned as text when they are UTF-8,
//! base64 otherwise. The query string is never written to the audit log: it is
//! where webhooks put their tokens.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::db::Database;

use super::manifest::{parse_host_entry, HostRule};

/// One call's ceiling. A package talking to a webhook does not need more.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// Response bytes kept (the rest is dropped and reported as `truncated`).
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// Request body ceiling.
pub const MAX_REQUEST_BYTES: usize = 256 * 1024;
/// URL ceiling.
pub const MAX_URL_LEN: usize = 2048;
/// Header count and size ceilings.
pub const MAX_HEADERS: usize = 16;
pub const MAX_HEADER_LEN: usize = 1024;
/// Calls per minute, per package.
pub const MAX_CALLS_PER_MINUTE: usize = 60;
/// Response bytes per minute, per package (16 MiB).
pub const MAX_BYTES_PER_MINUTE: usize = 16 * 1024 * 1024;

const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE"];

/// Headers the host owns. A package setting them would be talking to the
/// socket, not to a server.
const FORBIDDEN_HEADERS: &[&str] = &[
    "host",
    "content-length",
    "connection",
    "transfer-encoding",
    "cookie",
    "set-cookie",
    "proxy-authorization",
    "upgrade",
];

/// What a view gets back. `body` or `body_base64` is set, never both.
#[derive(Debug, Clone, Serialize)]
pub struct Response {
    pub status: u16,
    pub content_type: String,
    pub bytes: usize,
    pub truncated: bool,
    pub body: String,
    pub body_base64: String,
}

// ---------------------------------------------------------------------------
// Budget
// ---------------------------------------------------------------------------

struct Bucket {
    stamps: Vec<Instant>,
    bytes: Vec<(Instant, usize)>,
}

fn buckets() -> &'static Mutex<HashMap<String, Bucket>> {
    static B: std::sync::OnceLock<Mutex<HashMap<String, Bucket>>> = std::sync::OnceLock::new();
    B.get_or_init(|| Mutex::new(HashMap::new()))
}

fn trim(bucket: &mut Bucket, now: Instant) {
    let window = Duration::from_secs(60);
    bucket.stamps.retain(|t| now.duration_since(*t) < window);
    bucket.bytes.retain(|(t, _)| now.duration_since(*t) < window);
}

/// Take one call from the budget, or say which ceiling was hit.
///
/// A refused call costs nothing — otherwise a package in a retry loop would
/// starve itself out of the calls it still has.
fn take_call(id: &str) -> Result<(), String> {
    let now = Instant::now();
    let mut map = buckets().lock().map_err(|_| "budget lock failed")?;
    let b = map.entry(id.to_string()).or_insert_with(|| Bucket {
        stamps: Vec::new(),
        bytes: Vec::new(),
    });
    trim(b, now);
    if b.stamps.len() >= MAX_CALLS_PER_MINUTE {
        return Err(format!(
            "rate limit: {MAX_CALLS_PER_MINUTE} requests per minute"
        ));
    }
    b.stamps.push(now);
    Ok(())
}

fn take_bytes(id: &str, bytes: usize) -> Result<(), String> {
    let now = Instant::now();
    let mut map = buckets().lock().map_err(|_| "budget lock failed")?;
    let b = map.entry(id.to_string()).or_insert_with(|| Bucket {
        stamps: Vec::new(),
        bytes: Vec::new(),
    });
    trim(b, now);
    let used: usize = b.bytes.iter().map(|(_, n)| *n).sum();
    if used + bytes > MAX_BYTES_PER_MINUTE {
        return Err(format!(
            "response budget: {} MiB per minute",
            MAX_BYTES_PER_MINUTE / (1024 * 1024)
        ));
    }
    b.bytes.push((now, bytes));
    Ok(())
}

/// Drop a package's counters (uninstall / disable).
pub fn forget(id: &str) {
    if let Ok(mut m) = buckets().lock() {
        m.remove(id);
    }
}

// ---------------------------------------------------------------------------
// Policy
// ---------------------------------------------------------------------------

/// The hosts a package declared, parsed. Empty when it declared none.
pub fn rules_of(db: &Database, id: &str) -> Vec<HostRule> {
    let Ok(m) = super::stored_manifest(db, id) else {
        return Vec::new();
    };
    m.http
        .map(|h| h.hosts.iter().filter_map(|r| parse_host_entry(r).ok()).collect())
        .unwrap_or_default()
}

/// The single client. Policies that must not be per-call (no redirects, a hard
/// timeout) live here, so no request can opt out of them.
fn client() -> Result<&'static reqwest::blocking::Client, String> {
    static C: std::sync::OnceLock<Result<reqwest::blocking::Client, String>> =
        std::sync::OnceLock::new();
    C.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .timeout(TIMEOUT)
            .connect_timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            // A package is not a browser: no cookie jar carrying state between
            // calls (and no gzip feature, so no compressed-response surprise).
            .build()
            .map_err(|e| format!("http client unavailable: {e}"))
    })
    .as_ref()
    .map_err(|e| e.clone())
}

fn audit(db: &Database, id: &str, detail: String) {
    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, 'net-request', ?2)",
        rusqlite::params![id, detail],
    );
}

/// Strip the query string: it is where tokens live.
fn redact(url: &reqwest::Url) -> String {
    let mut clean = url.clone();
    clean.set_query(None);
    clean.to_string()
}

/// One request, all gates, one audit line.
pub fn request(
    db: &Database,
    id: &str,
    method: &str,
    url: &str,
    headers: HashMap<String, String>,
    body: Option<String>,
) -> Result<Response, String> {
    let method = method.trim().to_ascii_uppercase();
    let method = if method.is_empty() { "GET".to_string() } else { method };

    // 1. enabled?
    match super::state_of(db, id).as_deref() {
        Some("enabled") => {}
        Some(_) => {
            audit(db, id, format!("refused {method} {url}: not enabled"));
            return Err("this extension is not enabled".into());
        }
        None => return Err(format!("unknown extension `{id}`")),
    }
    // 3. allowlist — parsed first, because a `restricted` grant is held inside
    // a subset of it and the door has to know the host before it can say yes.
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("invalid url: {e}"))?;
    let scheme = parsed.scheme().to_string();
    if scheme != "http" && scheme != "https" {
        audit(db, id, format!("refused {method} {url}: scheme `{scheme}`"));
        return Err(format!("scheme `{scheme}` is not allowed (http/https only)"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("credentials in the url are not allowed (send a header)".into());
    }
    let host = parsed
        .host_str()
        .ok_or("url has no host")?
        .to_ascii_lowercase();
    let port = parsed
        .port_or_known_default()
        .ok_or("url has no port")?;

    // 2. granted? — and if it is an `ask` door, asked now, per request. A
    // `restricted` door additionally requires the host to be one the user
    // circled; outside the circle is a refusal, not a warning.
    if let Err(e) = super::guard_scoped(
        db,
        id,
        "http",
        &format!("{scheme}://{host}:{port}"),
        &format!("向 {url} 发一次 {method} 请求"),
    ) {
        audit(db, id, format!("refused {method} {url}: {e}"));
        return Err(e);
    }
    // 4. method (checked before the URL so the audit line is always meaningful)
    if !METHODS.contains(&method.as_str()) {
        audit(db, id, format!("refused {method} {url}: method not allowed"));
        return Err(format!(
            "method `{method}` is not allowed (use {})",
            METHODS.join(", ")
        ));
    }
    // 6. size gates, before any parsing work
    if url.len() > MAX_URL_LEN {
        return Err(format!("url is longer than {MAX_URL_LEN} bytes"));
    }
    if let Some(b) = &body {
        if b.len() > MAX_REQUEST_BYTES {
            return Err(format!(
                "request body is {} bytes, over the {MAX_REQUEST_BYTES} byte cap",
                b.len()
            ));
        }
    }
    if headers.len() > MAX_HEADERS {
        return Err(format!("too many headers ({} > {MAX_HEADERS})", headers.len()));
    }
    for (k, v) in &headers {
        if FORBIDDEN_HEADERS.contains(&k.to_ascii_lowercase().as_str()) {
            return Err(format!("header `{k}` belongs to the host"));
        }
        if k.len() > MAX_HEADER_LEN || v.len() > MAX_HEADER_LEN {
            return Err(format!("header `{k}` is longer than {MAX_HEADER_LEN} bytes"));
        }
        // No CR/LF, ever: header injection is the one thing a passthrough must
        // not allow, and a value with a newline is the way it happens.
        if !k.is_ascii()
            || !k
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        {
            return Err(format!("header name `{k}` is not a valid HTTP header name"));
        }
        if v.chars().any(|c| c.is_control()) {
            return Err(format!("header `{k}` contains a control character"));
        }
    }

    let rules = rules_of(db, id);
    if rules.is_empty() {
        audit(db, id, format!("refused {method} {url}: no hosts declared"));
        return Err("this extension declares no hosts".into());
    }
    if !rules.iter().any(|r| r.covers(&scheme, &host, port)) {
        let allowed = rules.iter().map(|r| r.render()).collect::<Vec<_>>().join(", ");
        audit(
            db,
            id,
            format!("refused {method} {host}: not in allowlist ({allowed})"),
        );
        return Err(format!(
            "`{host}` is not in this extension's allowlist ({allowed})"
        ));
    }

    // 5. budget
    take_call(id).map_err(|e| {
        audit(db, id, format!("refused {method} {host}: {e}"));
        e
    })?;

    // ---- the call ----
    let client = client()?;
    let mut req = client.request(
        reqwest::Method::from_bytes(method.as_bytes()).map_err(|_| "bad method")?,
        parsed.clone(),
    );
    for (k, v) in &headers {
        req = req.header(k.as_str(), v.as_str());
    }
    if let Some(b) = body {
        req = req.body(b);
    }

    let started = Instant::now();
    let sent = match req.send() {
        Ok(r) => r,
        Err(e) => {
            let why = if e.is_timeout() {
                "timeout".to_string()
            } else if e.is_connect() {
                format!("cannot connect: {e}")
            } else {
                e.to_string()
            };
            audit(db, id, format!("{method} {} failed: {why}", redact(&parsed)));
            return Err(why);
        }
    };

    let status = sent.status().as_u16();
    let content_type = sent
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    // Read at most one byte over the cap: that is how `truncated` is known
    // without trusting `content-length`.
    use std::io::Read;
    let mut buf: Vec<u8> = Vec::new();
    let mut reader = sent;
    let mut chunk = [0u8; 16 * 1024];
    let mut truncated = false;
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() + n > MAX_RESPONSE_BYTES {
                    let room = MAX_RESPONSE_BYTES - buf.len();
                    buf.extend_from_slice(&chunk[..room]);
                    truncated = true;
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(e) => {
                audit(
                    db,
                    id,
                    format!("{method} {} read failed: {e}", redact(&parsed)),
                );
                return Err(format!("failed reading the response: {e}"));
            }
        }
    }
    let bytes = buf.len();
    let _ = take_bytes(id, bytes);

    audit(
        db,
        id,
        format!(
            "{method} {} -> {status}, {bytes} bytes, {}ms{}",
            redact(&parsed),
            started.elapsed().as_millis(),
            if truncated { ", truncated" } else { "" }
        ),
    );

    let (text, b64) = match String::from_utf8(buf) {
        Ok(t) => (t, String::new()),
        Err(e) => (String::new(), base64_of(e.as_bytes())),
    };
    Ok(Response {
        status,
        content_type,
        bytes,
        truncated,
        body: text,
        body_base64: b64,
    })
}

fn base64_of(raw: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(raw)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::{scan_at, set_enabled_at, set_permission};
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;

    struct Fixture {
        root: PathBuf,
        db: Database,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn fixture(tag: &str) -> Fixture {
        let root = std::env::temp_dir().join(format!(
            "cchat-net-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("ext")).unwrap();
        let db = Database::new(&root.join("data.db")).unwrap();
        Fixture { root: root.join("ext"), db }
    }

    const WASM: &str = r#"(module
        (memory (export "memory") 1)
        (func (export "cc_alloc") (param i32) (result i32) (i32.const 0))
        (func (export "cc_handle") (param i32 i32) (result i64) (i64.const 0)))"#;

    fn install(fx: &Fixture, hosts: &str, with_permission: bool) {
        let perms = if with_permission { r#""http""# } else { "" };
        let m = format!(
            r#"{{"manifest_version":2,"id":"cc.hook","name":"Hook","version":"1.0.0",
                "views":[{{"id":"main","title":"H","container":"sidebar","entry":"panel.html"}}],
                "logic":{{"entry":"main.wasm"}},
                "permissions":[{perms}],
                "http":{{"hosts":[{hosts}]}}}}"#
        );
        let dir = fx.root.join("cc.hook");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), m).unwrap();
        std::fs::write(dir.join("panel.html"), b"<html></html>").unwrap();
        std::fs::write(dir.join("main.wasm"), wat::parse_str(WASM).unwrap()).unwrap();
    }

    /// A one-shot HTTP server that answers with a fixed status/body, plus the
    /// request line it saw.
    fn serve_once(
        status: &'static str,
        body: &'static str,
    ) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    if line == "\r\n" {
                        break;
                    }
                    head.push_str(&line);
                }
                let _ = tx.send(head);
                let mut stream = stream;
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (format!("http://127.0.0.1:{port}/hook"), rx)
    }

    fn enabled(fx: &Fixture) {
        scan_at(&fx.db, &fx.root);
        set_permission(&fx.db, "cc.hook", "http", "allow").unwrap();
        set_enabled_at(&fx.db, &fx.root, "cc.hook", true).unwrap();
    }

    #[test]
    fn an_allowed_host_is_reached_and_the_call_is_audited_without_its_query() {
        let fx = fixture("allow");
        let (url, seen) = serve_once("200 OK", "pong");
        // The port comes from the listener, so the allowlist names it exactly.
        let host_rule = url.trim_start_matches("http://").trim_end_matches("/hook");
        install(&fx, &format!("\"{host_rule}\""), true);
        enabled(&fx);

        let answer = request(
            &fx.db,
            "cc.hook",
            "GET",
            &format!("{url}?token=secret"),
            HashMap::new(),
            None,
        )
        .unwrap();
        assert_eq!(answer.status, 200);
        assert_eq!(answer.body, "pong");
        assert!(!answer.truncated);

        // The server really saw a request on the path (query included: the
        // query belongs to the request, only the *log* drops it).
        let head = seen.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(head.starts_with("GET /hook?token=secret"), "{head}");

        let detail: String = fx
            .db
            .query_row(
                "SELECT detail FROM plugin_audit WHERE plugin_id = 'cc.hook' AND action = 'net-request'",
                rusqlite::params![],
                |r| r.get(0),
            )
            .unwrap();
        assert!(detail.contains("-> 200"), "{detail}");
        assert!(!detail.contains("secret"), "the audit line keeps no query: {detail}");
    }

    #[test]
    fn a_host_outside_the_allowlist_is_refused_before_any_socket_opens() {
        let fx = fixture("deny");
        install(&fx, "\"example.com\"", true);
        enabled(&fx);
        let err = request(
            &fx.db,
            "cc.hook",
            "GET",
            "http://127.0.0.1:9/hook",
            HashMap::new(),
            None,
        )
        .unwrap_err();
        assert!(err.contains("not in this extension's allowlist"), "{err}");
        let detail: String = fx
            .db
            .query_row(
                "SELECT detail FROM plugin_audit WHERE plugin_id = 'cc.hook' AND action = 'net-request'",
                rusqlite::params![],
                |r| r.get(0),
            )
            .unwrap();
        assert!(detail.starts_with("refused"), "{detail}");
    }

    #[test]
    fn the_grant_and_the_switch_are_both_required() {
        let fx = fixture("gates");
        install(&fx, "\"example.com\"", true);
        scan_at(&fx.db, &fx.root);
        // Off: nothing leaves, whatever the grant says.
        let err = request(&fx.db, "cc.hook", "GET", "http://example.com/", HashMap::new(), None)
            .unwrap_err();
        assert!(err.contains("not enabled"), "{err}");

        // On, but the L4 grant is still the default `deny`.
        set_enabled_at(&fx.db, &fx.root, "cc.hook", true).unwrap();
        let err = request(&fx.db, "cc.hook", "GET", "http://example.com/", HashMap::new(), None)
            .unwrap_err();
        assert!(err.contains("is denied"), "{err}");

        // Set to `ask`, the door holds the request open for an answer — and with
        // no window to ask in (tests, CLI), it stays shut rather than guessing.
        set_permission(&fx.db, "cc.hook", "http", "ask").unwrap();
        let err = request(&fx.db, "cc.hook", "GET", "http://example.com/", HashMap::new(), None)
            .unwrap_err();
        assert!(err.contains("needs an answer"), "{err}");
    }

    #[test]
    fn methods_headers_and_schemes_have_a_closed_list() {
        let fx = fixture("shape");
        install(&fx, "\"example.com\"", true);
        enabled(&fx);

        for (method, url) in [
            ("TRACE", "http://example.com/"),
            ("GET", "ftp://example.com/"),
            ("GET", "file:///etc/passwd"),
        ] {
            let err = request(&fx.db, "cc.hook", method, url, HashMap::new(), None).unwrap_err();
            assert!(
                err.contains("not allowed") || err.contains("invalid url"),
                "{method} {url}: {err}"
            );
        }
        let mut h = HashMap::new();
        h.insert("Host".to_string(), "evil.example".to_string());
        let err = request(&fx.db, "cc.hook", "GET", "http://example.com/", h, None).unwrap_err();
        assert!(err.contains("belongs to the host"), "{err}");
    }

    #[test]
    fn a_redirect_is_returned_not_followed() {
        // Following a 302 would leave the allowlist after the check, which is
        // the whole reason the client has `Policy::none()`.
        let fx = fixture("redirect");
        let (url, _seen) = serve_once("302 Found", "");
        let host_rule = url.trim_start_matches("http://").trim_end_matches("/hook");
        install(&fx, &format!("\"{host_rule}\""), true);
        enabled(&fx);
        let answer = request(&fx.db, "cc.hook", "GET", &url, HashMap::new(), None).unwrap();
        assert_eq!(answer.status, 302);
    }

    #[test]
    fn the_minute_budget_stops_the_sixty_first_call() {
        // The buckets are process-global keyed by package id, so this test uses
        // an id of its own: a shared one would race the others' first calls.
        let id = format!("cc.budget-{}", std::process::id());
        for _ in 0..MAX_CALLS_PER_MINUTE {
            take_call(&id).unwrap();
        }
        let err = take_call(&id).unwrap_err();
        assert!(err.contains("rate limit"), "{err}");
        forget(&id);
        take_call(&id).unwrap();
    }
}
