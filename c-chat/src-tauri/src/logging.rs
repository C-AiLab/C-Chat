// Logging configuration

use std::path::PathBuf;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::{
    fmt,
    layer::SubscriberExt,
    util::SubscriberInitExt,
    EnvFilter,
};

/// Initialize the logging system
/// - Logs to `.cchat-data/logs/` with daily rotation
/// - Console output in debug mode
/// - File output always
/// - Sensitive fields redacted
pub fn init_logging() -> anyhow::Result<()> {
    let log_dir = get_log_dir();
    std::fs::create_dir_all(&log_dir)?;

    // File appender with daily rotation
    let file_appender = RollingFileAppender::new(
        Rotation::DAILY,
        &log_dir,
        "cchat.log",
    );

    // Build subscriber
    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,rusqlite=warn"));

    let subscriber = tracing_subscriber::registry()
        .with(env_filter)
        .with(
            fmt::layer()
                .with_writer(file_appender)
                .with_ansi(false)
                .with_target(true)
                .with_thread_ids(false)
                .with_file(true)
                .with_line_number(true)
        );

    // Add console layer in debug builds
    #[cfg(debug_assertions)]
    let subscriber = subscriber.with(
        fmt::layer()
            .with_target(true)
            .compact()
    );

    subscriber.init();

    Ok(())
}

fn get_log_dir() -> PathBuf {
    crate::logs_dir()
}

/// Redact a username for logging purposes
/// "john_doe" -> "jo***oe"
pub fn redact_username(username: &str) -> String {
    if username.len() <= 2 {
        return "***".to_string();
    }
    let chars: Vec<char> = username.chars().collect();
    let first = chars[0];
    let last = chars[chars.len() - 1];
    format!("{}***{}", first, last)
}

/// Redact a peer ID for logging (show first 8 + last 4 chars)
pub fn redact_peer_id(peer_id: &str) -> String {
    if peer_id.len() <= 12 {
        return "***".to_string();
    }
    format!("{}...{}", &peer_id[..8], &peer_id[peer_id.len()-4..])
}
