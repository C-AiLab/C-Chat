//! Card 20: the installer's judgement, readable from a shell.
//!
//! `c-chat --validate-extension <folder>` answers one question — "would this
//! host accept this package?" — without installing it, without a window, and
//! without a database. It calls the very same `Manifest::parse` the installer
//! calls, then looks at the folder for the things a manifest can lie about:
//! entries that point at files nobody shipped.
//!
//! Read-only by construction: it opens files for reading and nothing else. A
//! validator that could change what it validates is a second installer, and two
//! installers drift.

use std::path::{Path, PathBuf};

use super::install::MAX_MANIFEST_BYTES;
use super::manifest::{parse_hex, Manifest, MAX_HTTP_HOSTS};

/// One thing worth telling the author. `Pass` is a fact, `Note` is a fact that
/// is not a problem, `Fail` is why the package would be refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Pass,
    Note,
    Fail,
}

#[derive(Debug, Clone)]
pub struct Line {
    pub level: Level,
    pub text: String,
}

impl Line {
    fn pass(text: impl Into<String>) -> Self {
        Line { level: Level::Pass, text: text.into() }
    }
    fn note(text: impl Into<String>) -> Self {
        Line { level: Level::Note, text: text.into() }
    }
    fn fail(text: impl Into<String>) -> Self {
        Line { level: Level::Fail, text: text.into() }
    }
    fn mark(&self) -> &'static str {
        match self.level {
            Level::Pass => "ok",
            Level::Note => "note",
            Level::Fail => "FAIL",
        }
    }
}

/// The whole verdict. `id`/`name`/`version` stay empty when the manifest could
/// not be read far enough to have them.
#[derive(Debug, Clone)]
pub struct Report {
    pub dir: PathBuf,
    pub id: String,
    pub name: String,
    pub version: String,
    pub lines: Vec<Line>,
}

impl Report {
    pub fn ok(&self) -> bool {
        !self.lines.iter().any(|l| l.level == Level::Fail)
    }

    /// The human report. One line each, prefixed so a CI log shows the reason
    /// without anyone reading the prose around it.
    pub fn render_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("C-Chat extension check · {}\n", self.dir.display()));
        if !self.id.is_empty() {
            out.push_str(&format!(
                "  {} {} ({})\n",
                self.id, self.version, self.name
            ));
        }
        for line in &self.lines {
            out.push_str(&format!("  [{}] {}\n", line.mark(), line.text));
        }
        out.push_str(if self.ok() {
            "verdict: the host would accept this package\n"
        } else {
            "verdict: refused — fix the FAIL lines above\n"
        });
        out
    }

    /// The same facts for a machine. Field names are part of the CLI's own
    /// contract, not the bridge's, but they are equally frozen: a build script
    /// reads `ok` and `lines[].level`.
    pub fn to_json(&self) -> serde_json::Value {
        let lines: Vec<serde_json::Value> = self
            .lines
            .iter()
            .map(|l| {
                serde_json::json!({
                    "level": match l.level {
                        Level::Pass => "pass",
                        Level::Note => "note",
                        Level::Fail => "fail",
                    },
                    "text": l.text,
                })
            })
            .collect();
        serde_json::json!({
            "dir": self.dir.display().to_string(),
            "id": self.id,
            "name": self.name,
            "version": self.version,
            "ok": self.ok(),
            "lines": lines,
        })
    }
}

/// Check one package folder. Never panics, never writes, and always returns a
/// report — a validator that dies on bad input is useless exactly when needed.
pub fn check_dir(dir: &Path) -> Report {
    let mut report = Report {
        dir: dir.to_path_buf(),
        id: String::new(),
        name: String::new(),
        version: String::new(),
        lines: Vec::new(),
    };
    if !dir.exists() {
        report
            .lines
            .push(Line::fail(format!("`{}` does not exist", dir.display())));
        return report;
    }
    if !dir.is_dir() {
        report.lines.push(Line::fail(format!(
            "`{}` is a file; point at the package folder",
            dir.display()
        )));
        return report;
    }

    let manifest_path = dir.join("manifest.json");
    if !manifest_path.is_file() {
        report
            .lines
            .push(Line::fail("manifest.json is missing from the package root"));
        return report;
    }
    let bytes = match std::fs::read(&manifest_path) {
        Ok(b) => b,
        Err(e) => {
            report
                .lines
                .push(Line::fail(format!("manifest.json cannot be read: {e}")));
            return report;
        }
    };
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        report.lines.push(Line::fail(format!(
            "manifest.json is {} KiB; the host reads at most {} KiB",
            bytes.len() / 1024,
            MAX_MANIFEST_BYTES / 1024
        )));
        return report;
    }

    let manifest = match Manifest::parse(&bytes) {
        Ok(m) => m,
        Err(e) => {
            // One failed line, not a lecture: the string is the installer's own
            // wording, so searching it finds the same cause in the app.
            report.lines.push(Line::fail(e));
            return report;
        }
    };

    report.id = manifest.id.clone();
    report.name = manifest.name.clone();
    report.version = manifest.version.clone();
    report
        .lines
        .push(Line::pass(format!("manifest parses: `{}`", manifest.id)));

    // Attribution is not a permission, but a package nobody can attribute is
    // not distributable. Missing paperwork is a note, not a FAIL: the host
    // still runs it, and the settings card says what is missing.
    let license_file = dir.join(super::manifest::LICENSE_FILE).is_file();
    match (manifest.license.trim().is_empty(), license_file) {
        (false, true) => report.lines.push(Line::pass(format!(
            "license `{}`, and LICENSE is in the package",
            manifest.license
        ))),
        (false, false) => report.lines.push(Line::note(format!(
            "manifest says `{}` but no LICENSE file ships — the card will mark the file as missing",
            manifest.license
        ))),
        (true, true) => report.lines.push(Line::note(
            "LICENSE ships but manifest.license is empty — the card will show `undeclared`",
        )),
        (true, false) => report.lines.push(Line::note(
            "no license at all: manifest.license is empty and there is no LICENSE file",
        )),
    }
    if dir.join(super::manifest::README_FILE).is_file() {
        report
            .lines
            .push(Line::pass("README.md is in the package (shown in the settings card)"));
    } else {
        report
            .lines
            .push(Line::note("no README.md: the settings card has nothing to explain this package"));
    }

    // Entries are the one thing the manifest cannot prove by itself.
    let mut missing = 0usize;
    for v in &manifest.views {
        missing += check_entry(&mut report, dir, &v.entry, &format!("view `{}`", v.id));
    }
    if let Some(logic) = &manifest.logic {
        missing += check_entry(&mut report, dir, &logic.entry, "logic module");
    }
    if manifest.views.is_empty() && manifest.logic.is_none() {
        report
            .lines
            .push(Line::note("no views and no logic: this package would install and show nothing"));
    }
    if missing == 0 && !manifest.views.is_empty() {
        report.lines.push(Line::pass(format!(
            "{} view entr{} present",
            manifest.views.len(),
            if manifest.views.len() == 1 { "y" } else { "ies" }
        )));
    }

    // `host.min_version` is a declaration today, not a gate (see docs/BRIDGE.md
    // §9). Say so instead of pretending the check covers it.
    if !manifest.host.min_version.is_empty() {
        let host = env!("CARGO_PKG_VERSION");
        match (
            semver::Version::parse(&manifest.host.min_version),
            semver::Version::parse(host),
        ) {
            (Ok(needs), Ok(have)) if needs > have => report.lines.push(Line::note(format!(
                "asks for host >= {} but this build is {}; the host does not refuse on this today",
                manifest.host.min_version, host
            ))),
            (Ok(_), Ok(_)) => report.lines.push(Line::pass(format!(
                "host requirement {} is satisfied by {}",
                manifest.host.min_version, host
            ))),
            _ => {}
        }
    }

    if manifest.permissions.is_empty() {
        report.lines.push(Line::note(
            "no permissions declared: the view runs isolated, with no storage, no network, no chat",
        ));
    } else {
        report.lines.push(Line::pass(format!(
            "permissions: {}",
            manifest.permissions.join(", ")
        )));
    }

    if let Some(http) = &manifest.http {
        report.lines.push(Line::pass(format!(
            "outbound hosts ({}/{}): {}",
            http.hosts.len(),
            MAX_HTTP_HOSTS,
            http.hosts.join(", ")
        )));
    }

    if !manifest.room_decls().is_empty() {
        let rooms: Vec<String> = manifest
            .room_decls()
            .iter()
            .map(|r| format!("{} ({} seats)", r.id, r.seats()))
            .collect();
        report
            .lines
            .push(Line::pass(format!("rooms: {}", rooms.join(", "))));
    }

    for theme in manifest.all_themes() {
        // Colours are validated but stored as typed; print the normalised form
        // the host would actually use, one line per preset.
        let primary = parse_hex(&theme.primary).unwrap_or_else(|_| theme.primary.clone());
        let accent = parse_hex(&theme.accent).unwrap_or_else(|_| theme.accent.clone());
        report.lines.push(Line::pass(format!(
            "theme `{}` ({}): {primary} / {accent}",
            theme.label(&manifest.name),
            theme.pack_id(),
        )));
    }

    if report.ok() {
        report
            .lines
            .push(Line::pass("the host would accept this package"));
    }
    report
}

/// Check one declared entry. Returns 1 when it is a problem, so the caller can
/// count failures without re-walking the lines.
fn check_entry(report: &mut Report, dir: &Path, entry: &str, what: &str) -> usize {
    let path = dir.join(entry);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            report.lines.push(Line::fail(format!(
                "{what} points at `{entry}`, which is a symlink; the installer refuses those"
            )));
            1
        }
        Ok(meta) if meta.is_file() => 0,
        Ok(_) => {
            report.lines.push(Line::fail(format!(
                "{what} points at `{entry}`, which is not a file"
            )));
            1
        }
        Err(_) => {
            report.lines.push(Line::fail(format!(
                "{what} points at `{entry}`, which is not in the package"
            )));
            1
        }
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn AttachConsole(process_id: u32) -> i32;
}

/// On Windows the release build is a GUI-subsystem binary: it has no console
/// of its own, so `println!` would land nowhere and a refusal would look like
/// the app failing to start. Attaching to the console that launched us turns
/// `c-chat.exe --validate-extension …` back into an ordinary command.
/// A debug build is already attached; the call fails harmlessly there.
#[cfg(windows)]
fn attach_console() {
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    // Fails harmlessly when the process already has a console (debug builds,
    // or a terminal that handed us one).
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(windows))]
fn attach_console() {}

// ---------------------------------------------------------------------------
// The command line
// ---------------------------------------------------------------------------

pub const USAGE: &str = "\
usage: c-chat --validate-extension <folder> [--json] [--report <file>]

  <folder>   a package directory that contains manifest.json
  --json     print the report as JSON instead of text
  --report   also write the report to this file (UTF-8)

exit codes: 0 accepted · 1 refused · 2 bad arguments";

/// Answer the CLI invocation, or `None` when this run is just the app starting.
///
/// `None` is the default for every argument list that does not ask to validate,
/// including the empty one: a launcher passing `--flag` must not turn into an
/// error dialog.
pub fn run_cli(args: &[String]) -> Option<i32> {
    let mut target: Option<String> = None;
    let mut json = false;
    let mut report_path: Option<String> = None;
    let mut want_help = false;

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if let Some(rest) = a.strip_prefix("--validate-extension=") {
            target = Some(rest.to_string());
        } else if a == "--validate-extension" {
            i += 1;
            match args.get(i) {
                Some(p) if !p.starts_with("--") => target = Some(p.clone()),
                _ => {
                    eprintln!("--validate-extension needs a folder\n\n{USAGE}");
                    return Some(2);
                }
            }
        } else if a == "--json" {
            json = true;
        } else if let Some(rest) = a.strip_prefix("--report=") {
            report_path = Some(rest.to_string());
        } else if a == "--report" {
            i += 1;
            match args.get(i) {
                Some(p) if !p.starts_with("--") => report_path = Some(p.clone()),
                _ => {
                    eprintln!("--report needs a file path\n\n{USAGE}");
                    return Some(2);
                }
            }
        } else if a == "-h" || a == "--help" {
            want_help = true;
        }
        i += 1;
    }

    let dir = target?;
    attach_console();
    if want_help {
        println!("{USAGE}");
        return Some(0);
    }

    let report = check_dir(Path::new(&dir));
    let text = if json {
        serde_json::to_string_pretty(&report.to_json()).unwrap_or_else(|_| "{}".to_string())
    } else {
        report.render_text()
    };
    println!("{text}");
    if let Some(path) = report_path {
        // A report nobody can find is not a report. Say where it went, and let
        // a write failure be a failure — CI asked for this file.
        if let Err(e) = std::fs::write(&path, format!("{text}\n")) {
            eprintln!("cannot write report to `{path}`: {e}");
            return Some(2);
        }
        eprintln!("report written to {path}");
    }
    Some(if report.ok() { 0 } else { 1 })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("cc-check-{tag}-{nanos}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn manifest_json(extra: &str) -> String {
        format!(
            r#"{{"manifest_version":2,"id":"cc.check.probe","name":"Probe","version":"1.0.0","views":[{{"id":"panel","title":"Panel","container":"sidebar","entry":"panel.html"}}]{extra}}}"#
        )
    }

    fn write(dir: &Path, rel: &str, body: &str) {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, body).unwrap();
    }

    #[test]
    fn a_complete_package_passes_and_names_its_parts() {
        let dir = scratch("good");
        write(&dir, "manifest.json", &manifest_json(r#","permissions":["storage"]"#));
        write(&dir, "panel.html", "<!doctype html><title>p</title>");

        let report = check_dir(&dir);
        assert!(report.ok(), "{}", report.render_text());
        assert_eq!(report.id, "cc.check.probe");
        let text = report.render_text();
        assert!(text.contains("permissions: storage"), "{text}");
        assert!(text.contains("1 view entry present"), "{text}");
        assert!(text.contains("the host would accept this package"), "{text}");
    }

    #[test]
    fn a_missing_entry_is_the_installers_own_wording() {
        let dir = scratch("noentry");
        write(&dir, "manifest.json", &manifest_json(""));

        let report = check_dir(&dir);
        assert!(!report.ok());
        let text = report.render_text();
        assert!(text.contains("view `panel` points at `panel.html`"), "{text}");
        assert!(text.contains("not in the package"), "{text}");
    }

    #[test]
    fn a_broken_manifest_stops_at_the_first_truth() {
        let dir = scratch("badversion");
        write(
            &dir,
            "manifest.json",
            r#"{"manifest_version":9,"id":"cc.x","name":"X","version":"1.0.0"}"#,
        );

        let report = check_dir(&dir);
        assert!(!report.ok());
        assert_eq!(report.lines.len(), 1, "{}", report.render_text());
        assert!(report.lines[0].text.contains("manifest_version 9"));
    }

    #[test]
    fn a_folder_that_is_not_a_package_is_refused_not_panicked() {
        let dir = scratch("empty");
        let report = check_dir(&dir);
        assert!(!report.ok());
        assert!(report.render_text().contains("manifest.json is missing"));

        let missing = check_dir(&dir.join("nope"));
        assert!(!missing.ok());
        assert!(missing.render_text().contains("does not exist"));
    }

    #[test]
    fn a_symlinked_entry_is_refused_because_the_installer_refuses_it() {
        #[cfg(unix)]
        {
            let dir = scratch("symlink");
            write(&dir, "manifest.json", &manifest_json(""));
            let real = dir.join("real.html");
            std::fs::write(&real, "<html></html>").unwrap();
            std::os::unix::fs::symlink(&real, dir.join("panel.html")).unwrap();

            let report = check_dir(&dir);
            assert!(!report.ok());
            assert!(report.render_text().contains("is a symlink"), "{}", report.render_text());
        }
    }

    #[test]
    fn the_cli_stays_silent_until_it_is_asked() {
        assert!(run_cli(&[]).is_none());
        assert!(run_cli(&["--minimized".to_string()]).is_none());
        assert!(run_cli(&["--json".to_string()]).is_none());
        // An option value that happens to look like a path is not an instruction.
        assert!(run_cli(&["--profile".to_string(), "x".to_string()]).is_none());
    }

    #[test]
    fn the_cli_reads_both_spellings_and_reports_the_verdict_in_its_exit_code() {
        let dir = scratch("cli");
        write(&dir, "manifest.json", &manifest_json(""));
        write(&dir, "panel.html", "<html></html>");
        let path = dir.display().to_string();

        let both = [
            vec!["--validate-extension".to_string(), path.clone()],
            vec![format!("--validate-extension={path}")],
        ];
        for argv in both {
            assert_eq!(run_cli(&argv), Some(0), "{argv:?}");
        }

        std::fs::remove_file(dir.join("panel.html")).unwrap();
        assert_eq!(
            run_cli(&["--validate-extension".to_string(), path]),
            Some(1)
        );
    }

    #[test]
    fn a_validate_flag_without_a_folder_is_a_usage_error_not_a_window() {
        assert_eq!(run_cli(&["--validate-extension".to_string()]), Some(2));
        assert_eq!(
            run_cli(&["--validate-extension".to_string(), "--json".to_string()]),
            Some(2)
        );
    }

    #[test]
    fn json_carries_the_same_verdict_the_text_does() {
        let dir = scratch("json");
        write(&dir, "manifest.json", &manifest_json(""));
        write(&dir, "panel.html", "<html></html>");
        let report = check_dir(&dir);
        let json = report.to_json();
        assert_eq!(json["ok"], serde_json::json!(true));
        assert_eq!(json["id"], serde_json::json!("cc.check.probe"));
        assert!(json["lines"].as_array().unwrap().len() >= 2);
        assert_eq!(json["lines"][0]["level"], serde_json::json!("pass"));
        assert!(report.render_text().contains("the host would accept this package"));
    }
}
