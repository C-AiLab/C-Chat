//! 定时任务（卡 B）：表、调度循环、冷启动补偿。
//!
//! 三条硬规矩，写在这里是因为它们决定了下面对每个分支的取舍：
//!
//!   1. **只在应用运行时跑。** 没有后台服务、没有系统计划任务——关机就是关，
//!      所以"错过"是常态，必须有补偿规则，而不是假装从不漏。
//!   2. **不追赶。** 一次 tick 只处理一班；算下一班时直接从 `now` 往后算，
//!      不用 while 把欠的一次次补出来。欠多少由 `decide` 一次性定性。
//!   3. **补发幂等。** run key = `task_id@原定时刻`，插不进就说明这班已经跑过。
//!      进程在"已经发出消息、还没更新 next_run_at"之间崩掉，重启也不会重复发。
//!
//! 补偿口径（冷启动时按任务各自的历史算）：
//!
//!   | 错过次数 | 处理                                         |
//!   | 0        | 什么都不做                                   |
//!   | 1        | 立刻补一次（只补最近这一次，合并成一次）     |
//!   | 2 或 3   | 不自动补，转「待处理」，等用户决定           |
//!   | > 3      | 同上，且只保留最近一条，不堆出一串待办       |
//!
//! 「待处理」是持久化状态（`state='pending'` + `missed`），不是内存里的一句
//! 提示：关掉应用再打开，它还在，仍然等用户处理。

use std::sync::Arc;

use chrono::{DateTime, Duration, Local, TimeZone};
use serde::Serialize;
use tauri::{AppHandle, Manager, Runtime};
use tracing::{debug, info, warn};

use crate::db::Database;
use crate::AppState;

/// 调度循环的心跳。20 秒足够准（最小粒度是一分钟），又不至于空转。
const TICK: std::time::Duration = std::time::Duration::from_secs(20);

/// 任务状态。
///   active  —— 正常，到点会跑
///   pending —— 欠了不止一班，等用户处理（不自动跑）
///   paused  —— 用户主动暂停
///   done    —— 一次性任务已经跑过
pub const ACTIVE: &str = "active";
pub const PENDING: &str = "pending";
pub const PAUSED: &str = "paused";
pub const DONE: &str = "done";

#[derive(Serialize, Clone, Debug)]
pub struct Task {
    pub id: i64,
    pub task_id: String,
    pub title: String,
    /// 私聊是 peer id，群聊是 topic —— 跟 `messages.chat_id` 同一套口径。
    pub chat_id: String,
    pub chat_type: String,
    /// 到点时喂给助手的那句话。
    pub prompt: String,
    /// `once:<rfc3339>` 或 `daily:<HH:MM>`。
    pub schedule: String,
    pub next_run_at: String,
    pub last_run_at: Option<String>,
    pub state: String,
    /// 待处理时欠了几班（供 UI 说"欠了 2 次"）。
    pub missed: i64,
}

// ---------------------------------------------------------------------------
// 调度表达式
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Schedule {
    /// 一次性，到点跑完就 done。
    Once(DateTime<Local>),
    /// 每天本地时间 HH:MM。
    Daily { hour: u32, minute: u32 },
}

/// 解析调度串。格式刻意保持人类可读：`daily:09:00`、`once:2026-12-09T09:00:00+08:00`。
pub fn parse_schedule(spec: &str) -> Result<Schedule, String> {
    let (kind, rest) = spec.split_once(':').ok_or("schedule needs a kind")?;
    match kind {
        "once" => {
            let at = DateTime::parse_from_rfc3339(rest)
                .map_err(|_| "once needs an RFC3339 timestamp".to_string())?
                .with_timezone(&Local);
            Ok(Schedule::Once(at))
        }
        "daily" => {
            let (h, m) = rest.split_once(':').ok_or("daily needs HH:MM")?;
            let hour: u32 = h.parse().map_err(|_| "bad hour")?;
            let minute: u32 = m.parse().map_err(|_| "bad minute")?;
            if hour > 23 || minute > 59 {
                return Err("time out of range".into());
            }
            Ok(Schedule::Daily { hour, minute })
        }
        _ => Err(format!("unknown schedule kind: {kind}")),
    }
}

/// `after` 之后第一个本地的触发时刻（严格大于）。没有下一次（一次性任务已过）返回 None。
pub fn next_after(schedule: &Schedule, after: DateTime<Local>) -> Option<DateTime<Local>> {
    match schedule {
        Schedule::Once(at) => (*at > after).then_some(*at),
        Schedule::Daily { hour, minute } => {
            let today = after.date_naive().and_hms_opt(*hour, *minute, 0)?;
            // 夏令时切换会让某个本地时刻不存在或出现两次：取最早的那个，
            // 不存在就顺延到明天，总之不能因为时区怪癖让任务消失。
            let today = Local
                .from_local_datetime(&today)
                .earliest()
                .or_else(|| {
                    let tomorrow = after.date_naive().succ_opt()?;
                    Local
                        .from_local_datetime(&tomorrow.and_hms_opt(*hour, *minute, 0)?)
                        .earliest()
                })?;
            if today > after {
                Some(today)
            } else {
                let tomorrow = after.date_naive().succ_opt()?;
                Local
                    .from_local_datetime(&tomorrow.and_hms_opt(*hour, *minute, 0)?)
                    .earliest()
            }
        }
    }
}

/// 冷启动的补偿判定。
#[derive(Clone, Debug, PartialEq)]
pub enum CatchUp {
    /// 没欠。
    None,
    /// 只欠一班：补这一次。
    Run(DateTime<Local>),
    /// 欠了不止一班：不自动补，转待处理；`latest` 是最近一次的原定时刻。
    Pending {
        latest: DateTime<Local>,
        missed: i64,
    },
}

/// 从 `from`（不含）到 `now`（含）之间漏掉的班次，一次性定性。
///
/// 刻意不返回整个列表：调用方只可能用到"欠了几班"和"最近一班"，把几十个
/// 时间戳堆出来只会诱导别人去 while 追赶。
pub fn decide(schedule: &Schedule, from: DateTime<Local>, now: DateTime<Local>) -> CatchUp {
    match schedule {
        Schedule::Once(at) => {
            if *at > from && *at <= now {
                CatchUp::Run(*at)
            } else {
                CatchUp::None
            }
        }
        Schedule::Daily { .. } => {
            let Some(first) = next_after(schedule, from) else {
                return CatchUp::None;
            };
            if first > now {
                return CatchUp::None;
            }
            // 每天一班：天数就是班数，直接算，不迭代。
            let days = (now.date_naive() - first.date_naive()).num_days().max(0);
            let missed = days + 1;
            let latest = first + Duration::days(days);
            if missed == 1 {
                CatchUp::Run(latest)
            } else {
                CatchUp::Pending { latest, missed }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 表操作
// ---------------------------------------------------------------------------

fn parse_ts(s: &str) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Local))
}

fn row_to_task(r: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        id: r.get(0)?,
        task_id: r.get(1)?,
        title: r.get(2)?,
        chat_id: r.get(3)?,
        chat_type: r.get(4)?,
        prompt: r.get(5)?,
        schedule: r.get(6)?,
        next_run_at: r.get(7)?,
        last_run_at: r.get(8)?,
        state: r.get(9)?,
        missed: r.get(10)?,
    })
}

const SELECT: &str = "SELECT id, task_id, title, chat_id, chat_type, prompt, schedule,
                             next_run_at, last_run_at, state, missed
                      FROM assistant_tasks";

pub fn list(db: &Database) -> Vec<Task> {
    db.query_all(&format!("{SELECT} ORDER BY next_run_at ASC"), &[], row_to_task)
        .unwrap_or_default()
}

fn by_state(db: &Database, state: &str) -> Vec<Task> {
    db.query_all(
        &format!("{SELECT} WHERE state = ?1 ORDER BY next_run_at ASC"),
        &[&state],
        row_to_task,
    )
    .unwrap_or_default()
}

fn by_id(db: &Database, task_id: &str) -> Option<Task> {
    db.query_row(&format!("{SELECT} WHERE task_id = ?1"), &[&task_id], row_to_task)
        .ok()
}

/// 建一个任务。`next_run_at` 由调度串和当前时间算出来，调用方不用自己算，
/// 也就没法写出一个"永远不会到点"的任务。
pub fn create(
    db: &Database,
    title: &str,
    chat_id: &str,
    chat_type: &str,
    prompt: &str,
    schedule_spec: &str,
    now: DateTime<Local>,
) -> Result<Task, String> {
    let schedule = parse_schedule(schedule_spec)?;
    let next = next_after(&schedule, now).ok_or("schedule has no future occurrence")?;
    let task_id = uuid::Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO assistant_tasks (task_id, title, chat_id, chat_type, prompt, schedule,
                                      next_run_at, state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        &[
            &task_id,
            &title,
            &chat_id,
            &chat_type,
            &prompt,
            &schedule_spec,
            &next.to_rfc3339(),
            &ACTIVE,
        ],
    )
    .map_err(|e| e.to_string())?;
    by_id(db, &task_id).ok_or_else(|| "task vanished after insert".to_string())
}

/// run key：一个任务的一班只可能有一条记录。主键冲突 = 这班已经处理过。
fn run_key(task_id: &str, planned: DateTime<Local>) -> String {
    format!("{}@{}", task_id, planned.to_rfc3339())
}

/// 记一班（幂等）。返回 true 表示这一班是第一次被记下，调用方可以真的去执行。
fn claim_run(db: &Database, task_id: &str, planned: DateTime<Local>, outcome: &str) -> bool {
    db.execute(
        "INSERT OR IGNORE INTO assistant_task_runs (run_key, task_id, planned_at, outcome)
         VALUES (?1, ?2, ?3, ?4)",
        &[&run_key(task_id, planned), &task_id, &planned.to_rfc3339(), &outcome],
    )
    .map(|n| n > 0)
    .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// 执行
// ---------------------------------------------------------------------------

/// 跑一班：先占坑（幂等），再让助手下场说话。
async fn run_occurrence<R: Runtime>(
    state: &Arc<AppState>,
    app: &AppHandle<R>,
    task: &Task,
    planned: DateTime<Local>,
) {
    if !claim_run(&state.db, &task.task_id, planned, "sent") {
        debug!(task = %task.task_id, "Scheduled run already recorded; skipping duplicate");
        return;
    }
    // 交付放到后台：一次模型调用可能几十秒，调度循环不能陪着它卡住。
    // 这一班已经占住了 run key，所以即便进程随后崩掉，重启也不会重发。
    {
        let st = state.clone();
        let handle = app.clone();
        let chat_id = task.chat_id.clone();
        let chat_type = task.chat_type.clone();
        let prompt = task.prompt.clone();
        tokio::spawn(async move {
            crate::assistant::on_scheduled(&st, &handle, &chat_id, &chat_type, &prompt).await;
        });
    }
    let _ = state.db.execute(
        "UPDATE assistant_tasks SET last_run_at = ?2 WHERE task_id = ?1",
        &[&task.task_id, &planned.to_rfc3339()],
    );
    info!(task = %task.task_id, at = %planned, "Scheduled task fired");
}

/// 把任务推进到"未来的一班"。一次性任务没有未来，直接 done。
fn advance(db: &Database, task: &Task, now: DateTime<Local>) {
    let Ok(schedule) = parse_schedule(&task.schedule) else {
        let _ = db.execute(
            "UPDATE assistant_tasks SET state = ?2 WHERE task_id = ?1",
            &[&task.task_id, &DONE],
        );
        return;
    };
    match next_after(&schedule, now) {
        Some(next) => {
            let _ = db.execute(
                "UPDATE assistant_tasks SET state = ?2, next_run_at = ?3, missed = 0 WHERE task_id = ?1",
                &[&task.task_id, &ACTIVE, &next.to_rfc3339()],
            );
        }
        None => {
            let _ = db.execute(
                "UPDATE assistant_tasks SET state = ?2, missed = 0 WHERE task_id = ?1",
                &[&task.task_id, &DONE],
            );
        }
    }
}

/// 到点的任务跑一班。一次 tick 每个任务最多一班，绝不追赶。
pub async fn tick<R: Runtime>(state: &Arc<AppState>, app: &AppHandle<R>) {
    if !crate::assistant::is_enabled(&state.db) {
        return;
    }
    let now = Local::now();
    for task in by_state(&state.db, ACTIVE) {
        let Some(planned) = parse_ts(&task.next_run_at) else {
            warn!(task = %task.task_id, "Task has an unparsable next_run_at; marking done");
            advance(&state.db, &task, now);
            continue;
        };
        if planned > now {
            continue;
        }
        run_occurrence(state, app, &task, planned).await;
        advance(&state.db, &task, now);
    }
}

/// 冷启动补偿。每个账户状态启动一次（切账号会再来一次）。
pub async fn resume<R: Runtime>(state: &Arc<AppState>, app: &AppHandle<R>) {
    if !crate::assistant::is_enabled(&state.db) {
        return;
    }
    let now = Local::now();
    for task in by_state(&state.db, ACTIVE) {
        let Ok(schedule) = parse_schedule(&task.schedule) else { continue };
        // 锚点：上次跑到哪儿。从没跑过就用"下一班之前"，这样第一班到期也会被算进来。
        let anchor = task
            .last_run_at
            .as_deref()
            .and_then(parse_ts)
            .or_else(|| parse_ts(&task.next_run_at).map(|t| t - Duration::milliseconds(1)))
            .unwrap_or(now);

        match decide(&schedule, anchor, now) {
            CatchUp::None => {}
            CatchUp::Run(planned) => {
                info!(task = %task.task_id, "Catching up the single missed run");
                run_occurrence(state, app, &task, planned).await;
                advance(&state.db, &task, now);
            }
            CatchUp::Pending { missed, .. } => {
                // 不自动补：转「待处理」，把欠的班数记下来给用户看。
                // >3 也只留最近一条 —— 待处理的语义是"最近这班没人管"，
                // 不是"把这几天全部重放一遍"。
                info!(task = %task.task_id, missed, "Missed runs: left pending for the user");
                let _ = state.db.execute(
                    "UPDATE assistant_tasks SET state = ?2, missed = ?3 WHERE task_id = ?1",
                    &[&task.task_id, &PENDING, &missed],
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 用户动作
// ---------------------------------------------------------------------------

/// 待处理任务的处理方式。
pub enum Action {
    /// 立刻补这一次。
    RunNow,
    /// 跳过这一班。
    Skip,
    /// 暂停/恢复。
    Pause,
    Resume,
    Delete,
}

impl Action {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "run" => Ok(Self::RunNow),
            "skip" => Ok(Self::Skip),
            "pause" => Ok(Self::Pause),
            "resume" => Ok(Self::Resume),
            "delete" => Ok(Self::Delete),
            other => Err(format!("unknown action: {other}")),
        }
    }
}

pub async fn act<R: Runtime>(
    state: &Arc<AppState>,
    app: &AppHandle<R>,
    task_id: &str,
    action: Action,
) -> Result<(), String> {
    let task = by_id(&state.db, task_id).ok_or("task not found")?;
    let now = Local::now();
    match action {
        Action::Delete => {
            let _ = state.db.execute("DELETE FROM assistant_tasks WHERE task_id = ?1", &[&task_id]);
        }
        Action::Pause => {
            let _ = state.db.execute(
                "UPDATE assistant_tasks SET state = ?2 WHERE task_id = ?1",
                &[&task_id, &PAUSED],
            );
        }
        Action::Resume => {
            let schedule = parse_schedule(&task.schedule)?;
            let next = next_after(&schedule, now).ok_or("schedule has no future occurrence")?;
            let _ = state.db.execute(
                "UPDATE assistant_tasks SET state = ?2, next_run_at = ?3, missed = 0 WHERE task_id = ?1",
                &[&task_id, &ACTIVE, &next.to_rfc3339()],
            );
        }
        Action::RunNow => {
            // 待处理的任务补"最近欠的那一班"；正常任务就是现在这一班。
            let planned = if task.state == PENDING {
                parse_ts(&task.next_run_at).unwrap_or(now)
            } else {
                now
            };
            run_occurrence(state, app, &task, planned).await;
            advance(&state.db, &task, now);
        }
        Action::Skip => {
            // 记一笔 skip 也不能重复：同一班反复点"跳过"只留一条。
            if claim_run(&state.db, task_id, parse_ts(&task.next_run_at).unwrap_or(now), "skipped") {
                debug!(task = %task_id, "Pending run skipped by the user");
            }
            advance(&state.db, &task, now);
        }
    }
    Ok(())
}

/// 「全部跳过」：把所有待处理一次性清掉。弹窗上必须有这个，不然欠了三个任务
/// 就得点三次。
pub async fn skip_all_pending<R: Runtime>(state: &Arc<AppState>, app: &AppHandle<R>) {
    for task in by_state(&state.db, PENDING) {
        let _ = act(state, app, &task.task_id, Action::Skip).await;
    }
}

// ---------------------------------------------------------------------------
// 循环
// ---------------------------------------------------------------------------

/// 启动调度循环。整个进程一个，跟着"当前账户状态"走：账户切了就先对新状态
/// 做一次冷启动补偿，再继续按点跑。
pub fn spawn<R: Runtime + 'static>(app: AppHandle<R>) {
    tauri::async_runtime::spawn(async move {
        let mut seen: Option<String> = None;
        loop {
            let Some(mgr) = app.try_state::<Arc<crate::account::AccountManager>>() else {
                tokio::time::sleep(TICK).await;
                continue;
            };
            let state = mgr.current();
            if state.logged_in.load(std::sync::atomic::Ordering::Relaxed) {
                if seen.as_deref() != Some(state.account_id.as_str()) {
                    seen = Some(state.account_id.clone());
                    resume(&state, &app).await;
                }
                tick(&state, &app).await;
            }
            tokio::time::sleep(TICK).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    #[test]
    fn daily_next_run_is_strictly_in_the_future() {
        let s = parse_schedule("daily:09:00").unwrap();
        let now = at(2026, 12, 8, 8, 30);
        assert_eq!(next_after(&s, now), Some(at(2026, 12, 8, 9, 0)));
        // 正好 9:00 也要推到明天，否则会在一分钟内重复触发。
        let now = at(2026, 12, 8, 9, 0);
        assert_eq!(next_after(&s, now), Some(at(2026, 12, 9, 9, 0)));
        let now = at(2026, 12, 31, 23, 0);
        assert_eq!(next_after(&s, now), Some(at(2027, 1, 1, 9, 0)));
    }

    #[test]
    fn one_shot_has_no_next_after_it_fires() {
        let s = parse_schedule("once:2026-12-09T09:00:00+08:00").unwrap();
        assert_eq!(
            next_after(&s, at(2026, 12, 8, 12, 0)),
            Some(at(2026, 12, 9, 9, 0))
        );
        assert_eq!(next_after(&s, at(2026, 12, 9, 9, 0)), None);
    }

    #[test]
    fn bad_schedule_specs_are_rejected() {
        assert!(parse_schedule("daily:24:00").is_err());
        assert!(parse_schedule("daily:9").is_err());
        assert!(parse_schedule("weekly:1").is_err());
        assert!(parse_schedule("once:not-a-time").is_err());
    }

    #[test]
    fn missed_once_is_caught_up() {
        let s = parse_schedule("daily:09:00").unwrap();
        // 昨天 9 点跑过，今天 10 点才打开：只欠今天这一班。
        let from = at(2026, 12, 7, 9, 0);
        let now = at(2026, 12, 8, 10, 0);
        assert_eq!(decide(&s, from, now), CatchUp::Run(at(2026, 12, 8, 9, 0)));
    }

    #[test]
    fn two_or_three_missed_runs_go_pending() {
        let s = parse_schedule("daily:09:00").unwrap();
        let from = at(2026, 12, 6, 9, 0);
        let now = at(2026, 12, 8, 10, 0); // 7 号、8 号两班
        assert_eq!(
            decide(&s, from, now),
            CatchUp::Pending {
                latest: at(2026, 12, 8, 9, 0),
                missed: 2
            }
        );
        let from = at(2026, 12, 5, 9, 0);
        let now = at(2026, 12, 8, 10, 0); // 6、7、8 三班
        assert_eq!(
            decide(&s, from, now),
            CatchUp::Pending {
                latest: at(2026, 12, 8, 9, 0),
                missed: 3
            }
        );
    }

    #[test]
    fn many_missed_runs_keep_only_the_latest() {
        let s = parse_schedule("daily:09:00").unwrap();
        let from = at(2026, 11, 1, 9, 0);
        let now = at(2026, 12, 8, 10, 0);
        match decide(&s, from, now) {
            CatchUp::Pending { latest, missed } => {
                assert_eq!(latest, at(2026, 12, 8, 9, 0), "只留最近一条");
                assert_eq!(missed, 37);
            }
            other => panic!("expected pending, got {other:?}"),
        }
    }

    #[test]
    fn nothing_missed_when_the_next_run_is_still_ahead() {
        let s = parse_schedule("daily:09:00").unwrap();
        let from = at(2026, 12, 8, 9, 0);
        let now = at(2026, 12, 8, 9, 30);
        assert_eq!(decide(&s, from, now), CatchUp::None);
    }

    fn temp_db() -> Database {
        let dir = std::env::temp_dir().join(format!("cchat-assistant-tasks-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Database::new(&dir.join("data.db")).unwrap()
    }

    #[test]
    fn creating_a_task_computes_its_first_run() {
        let db = temp_db();
        let task = create(
            &db,
            "早报",
            "peer-1",
            "direct",
            "总结今天的未读",
            "daily:09:00",
            at(2026, 12, 8, 8, 0),
        )
        .unwrap();
        assert_eq!(task.state, ACTIVE);
        assert_eq!(parse_ts(&task.next_run_at), Some(at(2026, 12, 8, 9, 0)));
        assert_eq!(list(&db).len(), 1);
    }

    #[test]
    fn a_run_can_only_be_claimed_once() {
        let db = temp_db();
        let planned = at(2026, 12, 8, 9, 0);
        assert!(claim_run(&db, "t1", planned, "sent"));
        assert!(!claim_run(&db, "t1", planned, "sent"), "同一班不能跑两次");
        // 下一班是另一回事。
        assert!(claim_run(&db, "t1", at(2026, 12, 9, 9, 0), "sent"));
    }

    #[test]
    fn a_claim_survives_a_restart() {
        // 幂等是靠表实现的，不是靠内存：重开一个连接，坑还占着。
        let dir = std::env::temp_dir().join(format!("cchat-assistant-tasks-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let planned = at(2026, 12, 8, 9, 0);
        {
            let db = Database::new(&dir.join("data.db")).unwrap();
            assert!(claim_run(&db, "t1", planned, "sent"));
        }
        let db = Database::new(&dir.join("data.db")).unwrap();
        assert!(!claim_run(&db, "t1", planned, "sent"));
    }
}
