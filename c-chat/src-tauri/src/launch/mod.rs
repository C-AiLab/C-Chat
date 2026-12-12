//! 卡 K：外部程序。
//!
//! 这一层只有一个能力：**把用户登记过的一个可执行文件跑起来，把它的输出写成
//! 一个文件，退出码写进库里。** 插件碰不到它——清单里没有 `process` 这种 kind，
//! 也没有对应的 IPC 动词；能触发的只有设置页里的那个按钮，和助手在被用户点
//! 确认之后发起的请求。
//!
//! 三条门都在这里，不依赖调用方自觉：
//!
//!   1. 登记：路径只能来自系统文件选择器，且必须是用户亲手挑的 `.exe`；
//!   2. 执行：只认表里那一行，运行前比对文件大小与修改时间——登记之后被换掉的
//!      程序不跑；
//!   3. 参数：argv 是数组，一个元素就是一个参数，**从不拼字符串、从不经过
//!      shell**。所以 `&`、`|`、空格、引号都只是参数里的字符。
//!
//! 卡 K 的边界写在最后：这里不做下载、不做解压、不读 `.minecraft`、不碰账号。
//! 那些属于包自己的事，走包自己的门。

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use serde::Serialize;

use crate::db::Database;

/// 一张表里最多几个程序。一个 IM 不是程序启动器。
pub const MAX_TARGETS: i64 = 16;
/// 同时能跑几个。多开是游戏的常态（客户端 + 服务端），但不是无限。
pub const MAX_ACTIVE: usize = 4;
/// 一个程序最多带几个参数。
pub const MAX_ARGS: usize = 16;
/// 单个参数最长多少字。
pub const MAX_ARG_LEN: usize = 512;
/// 名字最长多少字。
pub const MAX_NAME_LEN: usize = 40;
/// 日志只往回读这么多字节；一次运行刷出几百 MB 也不该把界面拖死。
const LOG_TAIL_BYTES: u64 = 32 * 1024;

// ---------------------------------------------------------------------------
// 形状
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct Target {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub added_at: String,
    /// 登记时的字节数，用来发现"文件被换过"。
    pub size: i64,
    /// 登记时的修改时间（unix 秒），同上。
    pub mtime: i64,
    /// 最近一次运行的结果（没有就是 None）。
    pub last_exit: Option<i64>,
    pub last_run_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunRow {
    pub id: i64,
    pub target_id: i64,
    pub name: String,
    pub started_at: String,
    pub ended_at: String,
    pub exit_code: Option<i64>,
    /// 进程还活着（本进程启动的，才可能为真）。
    pub running: bool,
}

/// 一次「准备跑」的全部内容：路径、参数、工作目录。spawn 只接受这个结构，
/// 所以"临时拼一个命令行"在类型上就不可能。
#[derive(Debug, Clone)]
pub struct Plan {
    pub name: String,
    pub path: PathBuf,
    pub argv: Vec<String>,
    pub cwd: PathBuf,
}

/// 一个真的跑起来的进程。`wait` 会阻塞到它退出。
pub struct Running {
    pub pid: u32,
    child: Child,
}

impl Running {
    /// 等到退出，拿退出码。被信号杀掉或拿不到状态时是 None。
    pub fn wait(mut self) -> Option<i32> {
        self.child.wait().ok().and_then(|s| s.code())
    }
}

// ---------------------------------------------------------------------------
// 表 / 行
// ---------------------------------------------------------------------------

fn args_to_json(argv: &[String]) -> String {
    serde_json::to_string(argv).unwrap_or_else(|_| "[]".into())
}

fn args_from_json(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

/// 文件指纹：大小 + 修改时间。只有这两样，够发现「被换掉」，不需要读内容。
fn fingerprint(path: &Path) -> Result<(i64, i64), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("读不到这个文件：{e}"))?;
    if !meta.is_file() {
        return Err("这不是一个文件".into());
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Ok((meta.len() as i64, mtime))
}

/// 只认 `.exe`。`.bat` / `.cmd` / `.ps1` 是脚本，必须交给解释器执行，
/// 那等于把"不经过 shell"这句话作废，所以在门口就拒。
#[cfg(windows)]
fn runnable(path: &Path) -> Result<(), String> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "exe" {
        return Ok(());
    }
    if matches!(ext.as_str(), "bat" | "cmd" | "ps1" | "vbs" | "js" | "lnk") {
        return Err(format!(
            "`{ext}` 是脚本或快捷方式，要交给解释器才能跑，宿主管不了它到底会做什么；只接受 `.exe`"
        ));
    }
    Err("只接受 `.exe`".into())
}

#[cfg(not(windows))]
fn runnable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path).map_err(|e| format!("读不到这个文件：{e}"))?;
    if meta.permissions().mode() & 0o111 == 0 {
        return Err("这个文件没有可执行位".into());
    }
    Ok(())
}

pub fn targets(db: &Database) -> Vec<Target> {
    db.query_all(
        "SELECT t.id, t.name, t.path, t.args, t.cwd, t.added_at, t.size, t.mtime, \
                (SELECT r.exit_code FROM launch_runs r WHERE r.target_id = t.id \
                 AND r.ended_at <> '' ORDER BY r.id DESC LIMIT 1), \
                COALESCE((SELECT r.started_at FROM launch_runs r WHERE r.target_id = t.id \
                 ORDER BY r.id DESC LIMIT 1), '') \
         FROM launch_targets t ORDER BY t.id ASC",
        &[],
        |r| {
            let args: String = r.get(3)?;
            Ok(Target {
                id: r.get(0)?,
                name: r.get(1)?,
                path: r.get(2)?,
                args: args_from_json(&args),
                cwd: r.get(4)?,
                added_at: r.get(5)?,
                size: r.get(6)?,
                mtime: r.get(7)?,
                last_exit: r.get(8)?,
                last_run_at: r.get(9)?,
            })
        },
    )
    .unwrap_or_default()
}

/// 登记一个程序。路径必须是调用方从选择器拿到的绝对路径——这里再核一次，
/// 因为命令层是唯一入口，校验放在这里就没人能绕。
pub fn add(db: &Database, name: &str, path: &str, args: Vec<String>) -> Result<Target, String> {
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_NAME_LEN)
        .collect();
    let path = path.trim();
    if path.is_empty() {
        return Err("还没有选程序".into());
    }
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err("只接受绝对路径".into());
    }
    runnable(p)?;
    let (size, mtime) = fingerprint(p)?;

    let argv: Vec<String> = args
        .into_iter()
        .take(MAX_ARGS)
        .map(|a| a.chars().filter(|c| !c.is_control()).take(MAX_ARG_LEN).collect())
        .collect();
    let name = if name.is_empty() {
        p.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "程序".into())
            .chars()
            .take(MAX_NAME_LEN)
            .collect()
    } else {
        name
    };

    let exists: Vec<i64> = db
        .query_all(
            "SELECT id FROM launch_targets WHERE path = ?1",
            &[&path],
            |r| r.get(0),
        )
        .unwrap_or_default();
    if !exists.is_empty() {
        return Err("这个程序已经在列表里了".into());
    }
    let count: i64 = db
        .query_all("SELECT COUNT(*) FROM launch_targets", &[], |r| r.get(0))
        .unwrap_or_default()
        .first()
        .copied()
        .unwrap_or(0);
    if count >= MAX_TARGETS {
        return Err(format!("一张表最多 {MAX_TARGETS} 个程序"));
    }

    db.execute(
        "INSERT INTO launch_targets (name, path, args, cwd, size, mtime) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        &[&name, &path, &args_to_json(&argv), &"", &size, &mtime],
    )
    .map_err(|e| e.to_string())?;
    targets(db)
        .into_iter()
        .find(|t| t.path == path)
        .ok_or_else(|| "登记成功但读不回来".to_string())
}

pub fn remove(db: &Database, id: i64) -> Result<(), String> {
    db.execute("DELETE FROM launch_targets WHERE id = ?1", &[&id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// 把一行变成一次可执行的计划：核对文件还在、还是同一个文件、还是 `.exe`。
pub fn prepare(db: &Database, id: i64) -> Result<Plan, String> {
    let row: Vec<(String, String, String, String, i64, i64)> = db
        .query_all(
            "SELECT name, path, args, cwd, size, mtime FROM launch_targets WHERE id = ?1",
            &[&id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .map_err(|e| e.to_string())?;
    let Some((name, path, args, cwd, size, mtime)) = row.into_iter().next() else {
        return Err("没有这个程序".into());
    };
    let p = PathBuf::from(&path);
    runnable(&p)?;
    let (now_size, now_mtime) = fingerprint(&p)?;
    if now_size != size || now_mtime != mtime {
        return Err(format!(
            "`{name}` 的文件在登记之后变过（大小或时间对不上）。为了不替你运行一个没被看过的版本，先在设置里把它移除再重新添加"
        ));
    }
    if active_count() >= MAX_ACTIVE {
        return Err(format!("已经有 {MAX_ACTIVE} 个程序在跑，先停掉一个"));
    }
    let cwd = if cwd.trim().is_empty() {
        p.parent().map(|d| d.to_path_buf()).unwrap_or_else(|| PathBuf::from("."))
    } else {
        PathBuf::from(cwd)
    };
    Ok(Plan {
        name,
        path: p,
        argv: args_from_json(&args),
        cwd,
    })
}

// ---------------------------------------------------------------------------
// 进程
// ---------------------------------------------------------------------------

/// run_id → pid。只记录**本进程**启动的进程，重启之后表里就没有它们了，
/// 所以永远不会去 kill 一个复用了旧 pid 的无关进程。
fn active() -> &'static Mutex<HashMap<i64, u32>> {
    static ACTIVE: OnceLock<Mutex<HashMap<i64, u32>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn active_count() -> usize {
    active().lock().map(|m| m.len()).unwrap_or(0)
}

pub fn is_active(run_id: i64) -> bool {
    active().lock().map(|m| m.contains_key(&run_id)).unwrap_or(false)
}

/// 真正起进程。argv 原样交给操作系统，一个元素一个参数。
pub fn spawn(plan: &Plan, log_path: &Path) -> Result<Running, String> {
    if let Some(dir) = log_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("建不了日志目录：{e}"))?;
    }
    let log = File::create(log_path).map_err(|e| format!("建不了日志文件：{e}"))?;
    let log = Arc::new(Mutex::new(log));

    let mut cmd = Command::new(&plan.path);
    cmd.args(&plan.argv)
        .current_dir(&plan.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // 一个控制台程序不该在桌面上闪一下黑框；窗口程序本身不受影响。
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 `{}` 失败：{e}", plan.name))?;
    let pid = child.id();

    if let Some(out) = child.stdout.take() {
        let log = log.clone();
        std::thread::spawn(move || pump(out, log));
    }
    if let Some(err) = child.stderr.take() {
        let log = log.clone();
        std::thread::spawn(move || pump(err, log));
    }

    Ok(Running { pid, child })
}

/// 把一路输出抄进日志。8 KiB 一块，两路共用一把锁，所以不会互相覆盖，
/// 但也不保证严格按行交错——这是一个日志，不是转录稿。
fn pump(mut src: impl Read + Send + 'static, sink: Arc<Mutex<File>>) {
    let mut buf = [0u8; 8192];
    loop {
        match src.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if let Ok(mut f) = sink.lock() {
                    let _ = f.write_all(&buf[..n]);
                    let _ = f.flush();
                }
            }
            Err(_) => break,
        }
    }
}

/// 停掉一次运行。Windows 上用 `taskkill /T`：java 是启动器拉起来的子进程，
/// 只杀启动器会留下一个孤儿游戏进程。
pub fn stop(run_id: i64) -> Result<(), String> {
    let pid = active()
        .lock()
        .ok()
        .and_then(|m| m.get(&run_id).copied())
        .ok_or_else(|| "这个程序没有在跑".to_string())?;
    kill_tree(pid);
    Ok(())
}

#[cfg(windows)]
fn kill_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(windows))]
fn kill_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    // 先礼后兵：TERM 整组，再 KILL 整组。
    let _ = Command::new("kill")
        .args(["-TERM", &format!("-{pid}")])
        .status();
    let _ = Command::new("kill")
        .args(["-KILL", &format!("-{pid}")])
        .status();
}

// ---------------------------------------------------------------------------
// 账
// ---------------------------------------------------------------------------

/// 开一条运行记录，返回 run_id（日志文件名就用它）。
pub fn record_start(db: &Database, target_id: i64, plan: &Plan) -> Result<i64, String> {
    db.execute(
        "INSERT INTO launch_runs (target_id, argv) VALUES (?1, ?2)",
        &[&target_id, &args_to_json(&plan.argv)],
    )
    .map_err(|e| e.to_string())?;
    let id: i64 = db
        .query_all("SELECT last_insert_rowid()", &[], |r| r.get(0))
        .ok()
        .and_then(|v| v.into_iter().next())
        .unwrap_or(0);
    let shown = {
        let mut s = plan.path.display().to_string();
        for a in &plan.argv {
            s.push(' ');
            s.push_str(a);
        }
        s.chars().take(300).collect::<String>()
    };
    let _ = db.execute(
        "INSERT INTO assistant_actions (kind, peer_id, msg_id, summary) VALUES (?1, '', '', ?2)",
        &[&"launch:run".to_string(), &shown],
    );
    Ok(id)
}

pub fn record_pid(db: &Database, run_id: i64, pid: u32, log_path: &Path) {
    let _ = db.execute(
        "UPDATE launch_runs SET pid = ?1, log_path = ?2 WHERE id = ?3",
        &[&(pid as i64), &log_path.display().to_string(), &run_id],
    );
    if let Ok(mut m) = active().lock() {
        m.insert(run_id, pid);
    }
}

/// 进程退出：补上结束时间与退出码，清掉在跑的登记，再记一行账。
pub fn record_exit(db: &Database, run_id: i64, exit_code: Option<i32>) {
    let code = exit_code.map(|c| c as i64);
    let _ = db.execute(
        "UPDATE launch_runs SET ended_at = datetime('now'), exit_code = ?1 WHERE id = ?2",
        &[&code, &run_id],
    );
    if let Ok(mut m) = active().lock() {
        m.remove(&run_id);
    }
    let summary = match code {
        Some(0) => format!("run {run_id} 正常退出"),
        Some(c) => format!("run {run_id} 退出码 {c}"),
        None => format!("run {run_id} 结束（拿不到退出码）"),
    };
    let _ = db.execute(
        "INSERT INTO assistant_actions (kind, peer_id, msg_id, summary) VALUES (?1, '', '', ?2)",
        &[&"launch:exit".to_string(), &summary],
    );
}

pub fn runs(db: &Database, limit: i64) -> Vec<RunRow> {
    let limit = limit.clamp(1, 50);
    db.query_all(
        "SELECT r.id, r.target_id, COALESCE(t.name, ''), r.started_at, r.ended_at, r.exit_code \
         FROM launch_runs r LEFT JOIN launch_targets t ON t.id = r.target_id \
         ORDER BY r.id DESC LIMIT ?1",
        &[&limit],
        |r| {
            let id: i64 = r.get(0)?;
            Ok(RunRow {
                id,
                target_id: r.get(1)?,
                name: r.get(2)?,
                started_at: r.get(3)?,
                ended_at: r.get(4)?,
                exit_code: r.get(5)?,
                running: is_active(id),
            })
        },
    )
    .unwrap_or_default()
}

/// 日志尾巴。只往回读 32 KiB，再按行取最后 `lines` 行——一个跑了一小时的
/// 游戏不该因为看日志就把内存吃满。
pub fn log_tail(path: &Path, lines: usize) -> String {
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(_) => return String::new(),
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(LOG_TAIL_BYTES);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let all: Vec<&str> = text.lines().collect();
    let from = all.len().saturating_sub(lines.max(1));
    all[from..].join("\n")
}

/// 日志文件放在哪：`<account data>/launch-logs/<run_id>.log`。
pub fn log_path(data_dir: &Path, run_id: i64) -> PathBuf {
    data_dir.join("launch-logs").join(format!("{run_id}.log"))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fx {
        root: PathBuf,
        db: Database,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn fixture(tag: &str) -> Fx {
        let root = std::env::temp_dir().join(format!(
            "cchat-launch-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let db = Database::new(&root.join("data.db")).unwrap();
        Fx { root, db }
    }

    /// 测试用的"可执行文件"：Windows 上拿系统自带的 cmd.exe，Linux 上 /bin/echo。
    fn sample_exe() -> Option<PathBuf> {
        #[cfg(windows)]
        {
            let p = PathBuf::from(r"C:\Windows\System32\cmd.exe");
            return p.exists().then_some(p);
        }
        #[cfg(not(windows))]
        {
            let p = PathBuf::from("/bin/echo");
            p.exists().then_some(p)
        }
    }

    #[test]
    fn a_script_is_refused_at_the_door() {
        let fx = fixture("script");
        let bat = fx.root.join("run.bat");
        std::fs::write(&bat, "@echo off").unwrap();
        let err = add(&fx.db, "run", bat.to_str().unwrap(), vec![]).unwrap_err();
        assert!(
            err.contains("`.exe`") || err.contains("可执行位"),
            "报错没有说清为什么拒：{err}"
        );
    }

    #[test]
    fn a_relative_path_is_refused() {
        let fx = fixture("relative");
        let err = add(&fx.db, "x", "cmd.exe", vec![]).unwrap_err();
        assert!(err.contains("绝对路径"), "{err}");
    }

    #[test]
    fn the_same_program_is_added_once() {
        let Some(exe) = sample_exe() else { return };
        let fx = fixture("dup");
        let p = exe.to_str().unwrap();
        add(&fx.db, "one", p, vec![]).unwrap();
        let err = add(&fx.db, "two", p, vec![]).unwrap_err();
        assert!(err.contains("已经在列表里"), "{err}");
        assert_eq!(targets(&fx.db).len(), 1);
    }

    #[test]
    fn a_program_that_changed_after_registration_is_not_run() {
        let Some(exe) = sample_exe() else { return };
        let fx = fixture("changed");
        // 复制一份出来，改它的大小，模拟"登记之后被换了"。
        let copy = fx.root.join(if cfg!(windows) { "fake.exe" } else { "fake" });
        std::fs::copy(&exe, &copy).unwrap();
        let p = copy.to_str().unwrap().to_string();
        let t = add(&fx.db, "fake", &p, vec![]).unwrap();
        // 记一个和真实文件对不上的指纹，等价于"文件此后变了"。
        fx.db
            .execute("UPDATE launch_targets SET size = size + 1 WHERE id = ?1", &[&t.id])
            .unwrap();
        let err = prepare(&fx.db, t.id).unwrap_err();
        assert!(err.contains("变过"), "{err}");
    }

    #[test]
    fn argv_reaches_the_program_as_separate_words() {
        // Windows 上只认 .exe，所以拿 cmd.exe 当载体：`/c echo a  b` 里两个空格
        // 必须原样到达，说明我们没有先拼成一条命令行再让 shell 解析。
        #[cfg(windows)]
        {
            let Some(exe) = sample_exe() else { return };
            let fx = fixture("argv");
            let t = add(
                &fx.db,
                "echo",
                exe.to_str().unwrap(),
                vec!["/c".into(), "echo a  b".into()],
            )
            .unwrap();
            let plan = prepare(&fx.db, t.id).unwrap();
            let log = fx.root.join("run.log");
            let run_id = record_start(&fx.db, t.id, &plan).unwrap();
            let running = spawn(&plan, &log).unwrap();
            record_pid(&fx.db, run_id, running.pid, &log);
            let code = running.wait();
            record_exit(&fx.db, run_id, code);
            assert_eq!(code, Some(0));
            let tail = log_tail(&log, 20);
            assert!(tail.contains("a  b"), "两个空格被吞了：{tail:?}");
            let rows = runs(&fx.db, 5);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].exit_code, Some(0));
            assert!(!rows[0].running);
        }
    }

    #[test]
    fn the_log_tail_keeps_the_last_lines_only() {
        let fx = fixture("tail");
        let log = fx.root.join("t.log");
        let body: String = (0..100).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&log, body).unwrap();
        let tail = log_tail(&log, 5);
        let lines: Vec<&str> = tail.lines().collect();
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[4], "line 99");
    }

    #[test]
    fn stopping_something_that_never_ran_is_an_error() {
        assert!(stop(999_999).is_err());
    }
}
