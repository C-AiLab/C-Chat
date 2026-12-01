//! Extension asset protocol (card 5) — the only way extension HTML reaches a
//! webview.
//!
//! One URL shape, everything else refused:
//!
//! ```text
//! http://ccasset.localhost/<extension id>/<path inside the package>
//! ```
//!
//! Refusals are deliberate and each has a reason:
//!
//!   * **Disabled → 403.** A package that is switched off must not be able to
//!     serve HTML to a stale iframe that is still open.
//!   * **`..` → 403, before touching the disk.** Percent-decoded first, so
//!     `%2e%2e%2f` is the same refusal as `../`.
//!   * **Symlink escape → 403.** Canonicalised and prefix-checked, because
//!     "inside the folder" is a claim about the real path, not the string.
//!   * **Absent → 404, unknown id → 404.** No "did you mean" listing: an
//!     extension cannot probe for other extensions.
//!   * **Anything over [`MAX_ASSET`] → 413.** A view is a page, not a disk
//!     image.
//!
//! There is no CORS, no range support and no caching headers: an iframe loads
//! a handful of files once, and a stale cache is a bug (rebuilds must show up).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::ext::manifest::MANIFEST_FILE;

/// Largest single asset a view may pull.
pub const MAX_ASSET: u64 = 8 * 1024 * 1024;

/// What a package asked the browser for that it cannot get on its own (card 12).
///
/// Only packages that declared `compat: ["localStorage"]` and hold `storage`
/// get this; everything else is served byte-for-byte.
#[derive(Debug, Clone, Default)]
pub struct Compat {
    /// Wrap the page's `window.localStorage` around the storage drawer.
    pub local_storage: bool,
    /// The drawer's current contents, read at request time. A page must be able
    /// to do `getItem` synchronously on its first line, before any message can
    /// round-trip, so the snapshot travels inside the document.
    pub snapshot: BTreeMap<String, String>,
}

/// The one policy every package document is served with (card 18).
///
/// `connect-src 'none'` is the sentence this card adds: a view cannot open a
/// socket of its own, so the only way out is `cc:http.request` through the host
/// — where the allowlist, the budget and the audit line live. Without it, a
/// package could `fetch()` (no-cors) and the allowlist would be decorative.
///
/// Inline scripts and styles stay allowed: they are the page's own code, in an
/// opaque origin, with no access to the app.
pub const CSP: &str = "default-src 'none'; \
     script-src 'unsafe-inline' 'self' data:; \
     style-src 'unsafe-inline' 'self' data:; \
     img-src 'self' data: blob:; \
     font-src 'self' data:; \
     media-src 'self' data: blob:; \
     connect-src 'none'; \
     form-action 'none'; \
     base-uri 'none'; \
     frame-ancestors 'self'";

/// What the protocol should answer with.
pub struct Served {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    /// Short machine-readable reason (`disabled`, `traversal`, `not-found`…);
    /// it lands in the log, never in the response body — the view gets JSON so
    /// a broken package shows *something* instead of a blank frame.
    pub reason: &'static str,
}

fn deny(status: u16, reason: &'static str) -> Served {
    let body = format!(r#"{{"error":"{reason}"}}"#).into_bytes();
    Served {
        status,
        content_type: "application/json",
        body,
        reason,
    }
}

impl Served {
    pub fn ok(&self) -> bool {
        self.status == 200
    }
}

/// Map one request path to a file inside the enabled extension `id` owns.
///
/// `enabled` and `compat` are closures rather than `&Database` so this stays a
/// pure function: the protocol handler passes the live lookups, tests pass a
/// set and `|_| None`.
pub fn serve(
    root: &Path,
    enabled: impl Fn(&str) -> bool,
    compat: impl Fn(&str) -> Option<Compat>,
    request_path: &str,
) -> Served {
    // `/cc.notes/panel.html` → ["cc.notes", "panel.html"]
    let decoded = match percent_decode(request_path) {
        Some(d) => d,
        None => return deny(400, "bad-encoding"),
    };
    let trimmed = decoded.trim_start_matches('/');
    let (id, rest) = match trimmed.split_once('/') {
        Some(parts) => parts,
        None => return deny(404, "not-found"),
    };
    if !valid_extension_id(id) {
        return deny(404, "not-found");
    }
    if rest.is_empty() || rest.ends_with('/') {
        // A directory is not a page; the manifest already names the entry.
        return deny(404, "not-found");
    }
    if rest.contains("..") || rest.contains('\\') || rest.contains('\0') || rest.starts_with('/')
    {
        return deny(403, "traversal");
    }

    let dir = root.join(id);
    // Unknown id → 404, an id that exists but is switched off → 403. Two
    // different answers on purpose: "no such extension" leaks nothing,
    // "this one is off" is something the user can act on.
    if !dir.is_dir() {
        return deny(404, "not-found");
    }
    if !enabled(id) {
        return deny(403, "disabled");
    }

    let path = dir.join(rest);
    let Ok(canonical) = path.canonicalize() else {
        return deny(404, "not-found");
    };
    let Ok(canonical_root) = dir.canonicalize() else {
        return deny(404, "not-found");
    };
    if !canonical.starts_with(&canonical_root) {
        return deny(403, "traversal");
    }
    if canonical == canonical_root.join(MANIFEST_FILE) {
        // The manifest is the host's business, not the view's.
        return deny(403, "manifest");
    }
    let Ok(meta) = std::fs::metadata(&canonical) else {
        return deny(404, "not-found");
    };
    if !meta.is_file() {
        return deny(404, "not-found");
    }
    if meta.len() > MAX_ASSET {
        return deny(413, "too-large");
    }
    let Ok(body) = std::fs::read(&canonical) else {
        return deny(500, "read-failed");
    };
    let content_type = mime_for(&canonical);
    // Card 12: only documents get the shim, and only when the package asked for
    // it. A `.js` asset is never rewritten — code inside a package is its own.
    let body = if content_type == "text/html; charset=utf-8" {
        match compat(id) {
            Some(c) if c.local_storage => match inject_local_storage(&body, &c) {
                Some(with_shim) => with_shim,
                // A document we cannot decode is served as-is: a broken page
                // that still loads beats one that 500s.
                None => body,
            },
            _ => body,
        }
    } else {
        body
    };
    Served {
        status: 200,
        content_type,
        body,
        reason: "ok",
    }
}

/// Put the storage shim *before* the page's own scripts.
///
/// "Before" is the whole point: `data.js` reads `localStorage` on its first
/// line, and a shim installed later would see a crash, not a save. The host
/// controls the bytes on the wire, so it can promise the order.
fn inject_local_storage(body: &[u8], compat: &Compat) -> Option<Vec<u8>> {
    let html = std::str::from_utf8(body).ok()?;
    let at = injection_point(html);
    let mut out = String::with_capacity(html.len() + 1024);
    out.push_str(&html[..at]);
    out.push_str(&shim_script(compat));
    out.push_str(&html[at..]);
    Some(out.into_bytes())
}

/// First safe place to run a script: inside `<head>`, else inside `<html>`,
/// else after the doctype (a script before `<!doctype>` would flip the page
/// into quirks mode and change its layout).
fn injection_point(html: &str) -> usize {
    let lower = html.to_ascii_lowercase();
    for tag in ["<head", "<html"] {
        if let Some(i) = lower.find(tag) {
            if let Some(j) = html[i..].find('>') {
                return i + j + 1;
            }
        }
    }
    if let Some(i) = lower.find("<!doctype") {
        if let Some(j) = html[i..].find('>') {
            return i + j + 1;
        }
    }
    0
}

/// The shim itself: a synchronous map in front, the host's drawer behind.
///
/// Reads and writes hit memory first so page code behaves like it always did
/// (including write-then-read in the same tick). Persistence is a postMessage
/// per write; a refusal (quota, permission pulled mid-flight) is surfaced as a
/// `cc-storage-error` event and a console warning instead of vanishing.
fn shim_script(compat: &Compat) -> String {
    let json = serde_json::to_string(&compat.snapshot).unwrap_or_else(|_| "{}".to_string());
    // A value containing `</script>` would close the inline block early; the
    // line separators break older parsers inside strings.
    let json = json
        .replace('<', "\\u003c")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    format!(
        r#"<script id="cc-compat-local-storage">(function(){{
  if (window.__ccLocalStorage) return;
  var store = {json};
  var rid = 0;
  function has(o,k){{ return Object.prototype.hasOwnProperty.call(o,k); }}
  function keys(){{ var out=[],k; for(k in store) if(has(store,k)) out.push(k); return out; }}
  function send(type,key,value){{ try{{ parent.postMessage({{type:type,rid:++rid,key:key,value:value}},'*'); }}catch(e){{}} }}
  var api = {{
    getItem: function(k){{ k=String(k); return has(store,k)?store[k]:null; }},
    setItem: function(k,v){{ k=String(k); v=String(v); store[k]=v; send('cc:storage.set',k,v); }},
    removeItem: function(k){{ k=String(k); delete store[k]; send('cc:storage.delete',k); }},
    clear: function(){{ var all=keys(),i; for(i=0;i<all.length;i++) send('cc:storage.delete',all[i]); store={{}}; }},
    key: function(i){{ var all=keys(); i=Number(i); return (i>=0&&i<all.length)?all[i]:null; }}
  }};
  Object.defineProperty(api,'length',{{ get: function(){{ return keys().length; }} }});
  try {{ Object.defineProperty(window,'localStorage',{{ configurable:true, get: function(){{ return api; }} }}); }}
  catch(e) {{ try {{ window.localStorage = api; }} catch(_) {{}} }}
  window.__ccLocalStorage = api;
  window.addEventListener('message', function(ev){{
    var d = ev.data;
    if (!d || d.type !== 'cc:storage.result' || d.ok !== false) return;
    try {{ console.warn('[cc] 扩展存储写入被拒绝：' + (d.error||'')); }} catch(e) {{}}
    try {{ window.dispatchEvent(new CustomEvent('cc-storage-error',{{detail:d}})); }} catch(e) {{}}
  }});
}})();</script>"#
    )
}

/// Ids are the folder names: lowercase, no separators beyond `.`/`-`/`_`.
fn valid_extension_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.contains("..")
        // Win32 silently strips a trailing dot, so `cc.probe.` would resolve to
        // the folder `cc.probe`. A name that the filesystem normalises is not
        // the name the registry holds, so it is not an id here either.
        && !id.ends_with('.')
        && id.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-' || c == '_'
        })
        && id
            .chars()
            .next()
            .map(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            .unwrap_or(false)
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3)?;
            let v = u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Only the types a view actually needs. Everything else is octet-stream and
/// gets `nosniff` on the wire, so a mislabelled file cannot become a script.
fn mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("wav") => "audio/wav",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("txt") | Some("md") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// The iframe URL for a view entry (platform-correct base).
pub fn view_url(extension_id: &str, entry: &str) -> String {
    let scheme = if cfg!(target_os = "windows") || cfg!(target_os = "android") {
        "http://ccasset.localhost"
    } else {
        "ccasset://localhost"
    };
    format!("{scheme}/{extension_id}/{entry}")
}

/// Root that the protocol serves from (same folder the registry scans).
pub fn root() -> PathBuf {
    crate::ext::extensions_root()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Pkg {
        root: PathBuf,
    }

    impl Drop for Pkg {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn pkg(tag: &str) -> Pkg {
        let root = std::env::temp_dir().join(format!(
            "cchat-serve-{}-{}-{}",
            tag,
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("cc.notes")).unwrap();
        std::fs::write(
            root.join("cc.notes").join("manifest.json"),
            br#"{"manifest_version":2,"id":"cc.notes","name":"N","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("cc.notes").join("panel.html"),
            b"<html><body>hi</body></html>",
        )
        .unwrap();
        Pkg { root }
    }

    fn enabled_set(ids: &[&str]) -> impl Fn(&str) -> bool {
        let set: HashSet<String> = ids.iter().map(|s| s.to_string()).collect();
        move |id: &str| set.contains(id)
    }

    fn no_compat() -> impl Fn(&str) -> Option<Compat> {
        |_| None
    }

    #[test]
    fn serves_an_enabled_packages_html() {
        let p = pkg("ok");
        let r = serve(&p.root, enabled_set(&["cc.notes"]), no_compat(), "/cc.notes/panel.html");
        assert!(r.ok(), "status {}", r.status);
        assert_eq!(r.content_type, "text/html; charset=utf-8");
        assert!(String::from_utf8_lossy(&r.body).contains("hi"));
    }

    #[test]
    fn a_disabled_package_cannot_serve_html() {
        let p = pkg("off");
        let r = serve(&p.root, enabled_set(&[]), no_compat(), "/cc.notes/panel.html");
        assert_eq!(r.status, 403);
        assert_eq!(r.reason, "disabled");
    }

    #[test]
    fn traversal_is_refused_raw_and_percent_encoded() {
        let p = pkg("trav");
        std::fs::write(p.root.join("outside.txt"), b"secret").unwrap();
        for path in [
            "/cc.notes/../outside.txt",
            "/cc.notes/%2e%2e%2foutside.txt",
            "/cc.notes/..%2foutside.txt",
        ] {
            let r = serve(&p.root, enabled_set(&["cc.notes"]), no_compat(), path);
            assert_eq!(r.status, 403, "{path} must be refused");
            assert_eq!(r.reason, "traversal");
        }
    }

    #[test]
    fn the_manifest_is_not_a_view_asset() {
        let p = pkg("manifest");
        let r = serve(&p.root, enabled_set(&["cc.notes"]), no_compat(), "/cc.notes/manifest.json");
        assert_eq!(r.status, 403);
        assert_eq!(r.reason, "manifest");
    }

    #[test]
    fn unknown_or_missing_files_are_404_and_do_not_list() {
        let p = pkg("miss");
        assert_eq!(
            serve(&p.root, enabled_set(&["cc.notes"]), no_compat(), "/cc.ghost/panel.html").status,
            404
        );
        assert_eq!(
            serve(&p.root, enabled_set(&["cc.notes"]), no_compat(), "/cc.notes/nope.html").status,
            404
        );
        assert_eq!(
            serve(&p.root, enabled_set(&["cc.notes"]), no_compat(), "/cc.notes/").status,
            404
        );
        assert_eq!(
            serve(&p.root, enabled_set(&["cc.notes"]), no_compat(), "/cc.notes").status,
            404
        );
    }

    #[test]
    fn a_symlink_pointing_outside_the_package_is_refused() {
        let p = pkg("link");
        let outside = p.root.join("outside.txt");
        std::fs::write(&outside, b"secret").unwrap();
        let link = p.root.join("cc.notes").join("leak.txt");
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&outside, &link).is_ok();
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&outside, &link).is_ok();
        if !made {
            return; // no privilege to create symlinks in this environment
        }
        let r = serve(&p.root, enabled_set(&["cc.notes"]), no_compat(), "/cc.notes/leak.txt");
        assert_eq!(r.status, 403);
        assert_eq!(r.reason, "traversal");
    }

    #[test]
    fn the_csp_shuts_the_frames_own_network_and_leaves_its_code_alone() {
        // Card 18: the allowlist is only meaningful if the frame cannot route
        // around it.
        assert!(CSP.contains("connect-src 'none'"), "{CSP}");
        assert!(CSP.contains("script-src 'unsafe-inline'"), "{CSP}");
        assert!(!CSP.contains("connect-src *"), "{CSP}");
    }

    #[test]
    fn mime_is_guessed_from_the_extension_and_never_from_content() {
        assert_eq!(mime_for(Path::new("a.js")), "text/javascript; charset=utf-8");
        assert_eq!(mime_for(Path::new("a.PNG")), "image/png");
        assert_eq!(mime_for(Path::new("a.exe")), "application/octet-stream");
        assert_eq!(mime_for(Path::new("noext")), "application/octet-stream");
    }

    #[test]
    fn view_urls_are_absolute_and_scoped_to_one_package() {
        let url = view_url("cc.notes", "panel.html");
        assert!(url.ends_with("/cc.notes/panel.html"));
        assert!(url.starts_with("http://") || url.starts_with("ccasset://"));
    }

    fn compat_with(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<Compat> {
        let snapshot: BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |_: &str| {
            Some(Compat {
                local_storage: true,
                snapshot: snapshot.clone(),
            })
        }
    }

    fn page(tag: &str, name: &str, html: &str) -> Pkg {
        let p = pkg(tag);
        std::fs::write(p.root.join("cc.notes").join(name), html).unwrap();
        p
    }

    #[test]
    fn a_compat_document_gets_the_shim_before_its_own_scripts() {
        let p = page(
            "shim",
            "page.html",
            "<!doctype html><html><head><script src=\"js/data.js\"></script></head><body>hi</body></html>",
        );
        let r = serve(
            &p.root,
            enabled_set(&["cc.notes"]),
            compat_with(&[("save", "{\"coins\":7}")]),
            "/cc.notes/page.html",
        );
        assert!(r.ok());
        let body = String::from_utf8(r.body).unwrap();
        let shim = body.find("cc-compat-local-storage").expect("shim present");
        let own = body.find("js/data.js").expect("page script present");
        assert!(shim < own, "the shim must run before the page's own code");
        assert!(body.contains("{\\\"coins\\\":7}"), "snapshot travels inline");
        assert!(
            body.starts_with("<!doctype html>"),
            "doctype stays first, so the page does not drop into quirks mode"
        );
    }

    #[test]
    fn a_package_without_compat_is_served_byte_for_byte() {
        let p = page("plain", "page.html", "<html><body>hi</body></html>");
        let r = serve(&p.root, enabled_set(&["cc.notes"]), no_compat(), "/cc.notes/page.html");
        assert_eq!(
            String::from_utf8(r.body).unwrap(),
            "<html><body>hi</body></html>"
        );
    }

    #[test]
    fn a_js_asset_is_never_rewritten() {
        let p = pkg("jsraw");
        std::fs::create_dir_all(p.root.join("cc.notes").join("js")).unwrap();
        std::fs::write(p.root.join("cc.notes").join("js").join("a.js"), b"var localStorage=1;").unwrap();
        let r = serve(
            &p.root,
            enabled_set(&["cc.notes"]),
            compat_with(&[]),
            "/cc.notes/js/a.js",
        );
        assert_eq!(String::from_utf8(r.body).unwrap(), "var localStorage=1;");
    }

    #[test]
    fn a_value_that_looks_like_a_closing_tag_cannot_break_out_of_the_shim() {
        let p = page("escape", "page.html", "<html><head></head><body></body></html>");
        let r = serve(
            &p.root,
            enabled_set(&["cc.notes"]),
            compat_with(&[("evil", "</script><script>alert(1)</script>")]),
            "/cc.notes/page.html",
        );
        let body = String::from_utf8(r.body).unwrap();
        assert!(!body.contains("<script>alert(1)</script>"), "escaped, not closed early");
        assert!(body.contains("\\u003c/script"), "the `<` travels as an escape");
    }
}
