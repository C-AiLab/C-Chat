#![windows_subsystem = "windows"]

use std::env;
use std::fs;
use std::path::Path;

/// Recursively remove a directory and all its contents.
fn remove_data_dir(data_dir: &Path) {
    if data_dir.exists() {
        let _ = fs::remove_dir_all(data_dir);
    }
}

/// Known file extensions that belong to C-Chat and should be cleaned up
/// when found alongside the uninstaller binary.
const RELATED_EXTENSIONS: &[&str] = &[".log", ".tmp", ".db", ".bak", ".old"];

/// Known file names (case-insensitive) that belong to C-Chat.
const RELATED_FILENAMES: &[&str] = &["main.exe"];

/// Returns true if the path is a C-Chat related file that should be deleted.
fn is_related_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if RELATED_FILENAMES.iter().any(|f| lower == *f) {
        return true;
    }
    RELATED_EXTENSIONS.iter().any(|ext| lower.ends_with(ext))
}

/// Delete main.exe and any related artefacts sitting next to uninstall.exe.
fn clean_exe_dir(exe_dir: &Path) {
    // Explicitly delete main.exe first (most important target).
    let main_exe = exe_dir.join("main.exe");
    if main_exe.exists() {
        let _ = fs::remove_file(&main_exe);
    }

    // Sweep the directory for any other leftover files.
    let entries = match fs::read_dir(exe_dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let name = match path.file_name() {
            Some(n) => n.to_string_lossy().to_string(),
            None => continue,
        };

        // Never touch uninstall.exe itself at this stage.
        if name.eq_ignore_ascii_case("uninstall.exe") {
            continue;
        }

        if path.is_file() && is_related_file(&name) {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Delete a directory tree if it exists (best effort).
fn remove_tree(path: &Path) {
    if path.is_dir() {
        let _ = fs::remove_dir_all(path);
    } else if path.is_file() {
        let _ = fs::remove_file(path);
    }
}

/// Remove data the app may have left in per-user locations outside the
/// portable installation folder. Tauri's WebView2 data directories use the
/// bundle identifier, and backup restore swaps use temp siblings.
fn clean_user_residuals() {
    if let Ok(local) = env::var("LOCALAPPDATA") {
        let local = Path::new(&local);
        // WebView2 user-data folders for com.cchat.app (and the "-b" variant
        // used by older builds / alternate instances).
        remove_data_dir(&local.join("com.cchat.app"));
        remove_data_dir(&local.join("com.cchat.app-b"));
    }
    let temp = env::temp_dir();
    remove_data_dir(&temp.join("cchat-restore-staging"));
    if let Ok(entries) = fs::read_dir(&temp) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if is_bak_round_name(&name) {
                remove_tree(&entry.path());
            }
        }
    }
}

/// Whether a `cchat-bak-round-*` entry is a restore leftover. Kept separate so
/// the prefix rule is testable without touching the temp directory.
fn is_bak_round_name(name: &str) -> bool {
    name.starts_with("cchat-bak-round-")
}

/// A running C-Chat process keeps main.exe and its database locked. Ask the
/// user to close it instead of deleting half an installation.
#[cfg(windows)]
fn is_main_running() -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = std::process::Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq main.exe", "/NH", "/FO", "CSV"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match output {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
            text.contains("\"main.exe\"") || text.contains(",main.exe,")
        }
        Err(_) => false,
    }
}

#[cfg(not(windows))]
fn is_main_running() -> bool {
    false
}

/// Native warning dialog used when the uninstall cannot proceed.
fn show_native_warning(title: &str, message: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "user32")]
        extern "system" {
            fn MessageBoxW(
                hwnd: *mut core::ffi::c_void,
                text: *const u16,
                caption: *const u16,
                u_type: u32,
            ) -> i32;
        }

        let wide = |s: &str| -> Vec<u16> {
            std::ffi::OsStr::new(s)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        };
        let text = wide(message);
        let caption = wide(title);
        // MB_OK | MB_ICONWARNING | MB_SETFOREGROUND
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                caption.as_ptr(),
                0x0000_0030 | 0x0001_0000,
            );
        }
    }
    #[cfg(not(windows))]
    {
        eprintln!("{title}: {message}");
    }
}

/// Attempt to remove the directory only if it is empty.
fn try_remove_empty_dir(dir: &Path) {
    // fs::remove_dir only succeeds when the directory is empty — exactly what we want.
    let _ = fs::remove_dir(dir);
}

/// Delete the `cchat://` protocol registration the main application creates at
/// runtime under `HKCU\Software\Classes\cchat` (with `shell\open\command`
/// beneath it). The whole tree must go, so a recursive delete is used.
///
/// A missing key is expected when the application was never launched (or the
/// user already cleaned it up) and every error is ignored: registry cleanup
/// must never abort an uninstall.
#[cfg(windows)]
fn remove_protocol_registration() {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(r"Software\Classes\cchat");
}

#[cfg(not(windows))]
fn remove_protocol_registration() {}

/// The main application does not register itself for autostart, but if a
/// `Run` value with our product name exists and points at this installation,
/// remove it so no stale launch target survives the uninstall. Values that
/// belong to other programs are left untouched.
#[cfg(windows)]
fn remove_autostart_entry(exe_dir: &Path) {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
    use winreg::RegKey;

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "C-Chat";

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(run) = hkcu.open_subkey_with_flags(RUN_KEY, KEY_READ | KEY_SET_VALUE) else {
        return;
    };
    let Ok(command) = run.get_value::<String, _>(VALUE_NAME) else {
        return;
    };
    if run_value_matches(&command, exe_dir) {
        let _ = run.delete_value(VALUE_NAME);
    }
}

#[cfg(not(windows))]
fn remove_autostart_entry(_exe_dir: &Path) {}

/// Whether a `Run` command line refers to the installation directory being
/// removed. Slash direction and case are normalised so a quoted absolute path
/// such as `"C:\...\main.exe"` still matches.
#[cfg(windows)]
fn run_value_matches(command: &str, exe_dir: &Path) -> bool {
    let command = command.replace('/', "\\").to_ascii_lowercase();
    let mut dir = exe_dir
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    while dir.ends_with('\\') {
        dir.pop();
    }
    if dir.is_empty() {
        return false;
    }
    // Require a path boundary after the directory so a sibling such as
    // `C-Chat-Other` is not mistaken for our installation.
    command.match_indices(&dir).any(|(index, _)| {
        let rest = &command[index + dir.len()..];
        rest.is_empty() || rest.starts_with('\\') || rest.starts_with('"') || rest.starts_with(' ')
    })
}

/// Delete our own executable file. A running process cannot remove its own
/// module while it is mapped, so a hidden copy of ourselves is spawned as a
/// cleanup helper: it waits for this process to exit (pure Rust polling, no
/// shell window, no script interpreter dependency) and then deletes the
/// original. A reboot-time delete is registered as a last-resort fallback.
fn self_delete(exe_path: &Path, exe_dir: &Path, pid: u32) {
    // OS-level fallback in case the helper below cannot do its job.
    schedule_delete_on_reboot(exe_path);

    let helper = match env::temp_dir().join(format!("cchat-uninstall-{pid}.exe")).canonicalize() {
        Ok(p) => p,
        Err(_) => env::temp_dir().join(format!("cchat-uninstall-{pid}.exe")),
    };
    if fs::copy(exe_path, &helper).is_err() {
        return;
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new(&helper)
            .arg("--cleanup")
            .arg(pid.to_string())
            .arg(exe_path)
            .arg(exe_dir)
            .arg(&helper)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

/// Cleanup helper mode: wait for the original uninstaller process to exit,
/// then remove the original executable, its (possibly empty) directory and
/// finally this helper copy itself.
fn run_cleanup(parent_pid: u32, target: &Path, dir: &Path, helper: &Path) {
    // Poll until the parent process is gone.
    for _ in 0..200 {
        if !process_alive(parent_pid) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    // The module lock release can lag a little behind process exit, so
    // retry the delete for a few seconds before giving up.
    for _ in 0..50 {
        if fs::remove_file(target).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = fs::remove_dir(dir); // only succeeds when empty
    // Our own module is still mapped, so deletion usually fails here;
    // register the reboot fallback and leave the copy in %TEMP% otherwise.
    schedule_delete_on_reboot(helper);
    let _ = fs::remove_file(helper);
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> usize;
        fn GetExitCodeProcess(h_process: usize, lp_exit_code: *mut u32) -> i32;
        fn CloseHandle(h_object: usize) -> i32;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle == 0 {
            return false;
        }
        // A process object can linger while any handle to it stays open, so
        // check the real exit status instead of mere object existence.
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE
    }
}

#[cfg(not(windows))]
fn process_alive(_pid: u32) -> bool {
    false
}

#[cfg(windows)]
fn schedule_delete_on_reboot(path: &Path) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    const MOVEFILE_DELAY_UNTIL_REBOOT: u32 = 0x4;

    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(
            lp_existing_file_name: *const u16,
            lp_new_file_name: *const u16,
            dw_flags: u32,
        ) -> i32;
    }

    let wide: Vec<u16> = OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MoveFileExW(wide.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT);
    }
}

#[cfg(not(windows))]
fn schedule_delete_on_reboot(_path: &Path) {}

fn main() {
    // Cleanup helper mode: spawned as a hidden copy to finish the self-delete
    // once the original process has exited.
    let args: Vec<String> = env::args().collect();
    if args.len() >= 6 && args[1] == "--cleanup" {
        if let Ok(pid) = args[2].parse::<u32>() {
            run_cleanup(pid, Path::new(&args[3]), Path::new(&args[4]), Path::new(&args[5]));
            return;
        }
    }

    // Refuse to run while C-Chat is open: its main.exe and SQLite database are
    // locked, and deleting a partially-live installation leaves broken data.
    if is_main_running() {
        show_native_warning(
            "C-Chat 卸载",
            "检测到 C-Chat 正在运行。\n\n请先关闭 C-Chat，然后重新运行卸载程序。",
        );
        return;
    }

    // ── Step 1: Locate the folder that contains uninstall.exe ──────────────
    let exe_path = match env::current_exe() {
        Ok(p) => p,
        Err(_) => return, // Cannot proceed without knowing our own location.
    };

    let exe_dir = match exe_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => return,
    };

    // ── Step 2: Delete the hidden per-app data folder (.cchat-data) ────────
    remove_data_dir(&exe_dir.join(".cchat-data"));

    // ── Step 3: Delete main.exe and other related files in the exe directory ─
    clean_exe_dir(&exe_dir);

    // ── Step 4: Remove per-user registry entries (cchat:// protocol, autostart) ─
    remove_protocol_registration();
    remove_autostart_entry(&exe_dir);

    // ── Step 4b: Remove per-user data and temp restore residue ─────────────
    clean_user_residuals();

    // ── Step 5: Try to remove the app directory if it is now empty ──────────
    try_remove_empty_dir(&exe_dir);

    // ── Step 6: Self-delete (uninstall.exe removes itself via hidden helper) ─
    self_delete(&exe_path, &exe_dir, std::process::id());
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn backup_round_prefix_is_recognised() {
        assert!(is_bak_round_name("cchat-bak-round-1"));
        assert!(is_bak_round_name("cchat-bak-round-1700000000"));
        assert!(!is_bak_round_name("cchat-restore-staging"));
        assert!(!is_bak_round_name("unrelated"));
    }

    #[test]
    fn run_value_matching_accepts_the_install_directory() {
        let dir = Path::new(r"D:\Apps\C-Chat");
        assert!(run_value_matches(r#""D:\Apps\C-Chat\main.exe""#, dir));
        assert!(run_value_matches(
            "\"d:/apps/c-chat/main.exe\" --minimized",
            dir
        ));
        assert!(run_value_matches(r"D:\Apps\C-Chat", dir));
    }

    #[test]
    fn run_value_matching_ignores_other_locations() {
        let dir = Path::new(r"D:\Apps\C-Chat");
        assert!(!run_value_matches(r"D:\Apps\C-Chat-Other\main.exe", dir));
        assert!(!run_value_matches(r"D:\Elsewhere\main.exe", dir));
        assert!(!run_value_matches("", dir));
    }
}
