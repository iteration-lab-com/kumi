//! Runtime messages: script panics, database errors, failed jobs, worker errors. Every message
//! goes through `emit`, which writes one JSON line to stderr and keeps the last few hundred
//! in memory for the dashboard. Nothing here can panic, and a closed stderr is ignored.
use crate::json;
use std::collections::VecDeque;
use std::io::Write;
use std::sync::Mutex;

/// How many lines stay in memory.
pub const KEEP: usize = 500;
/// A longer message is cut to this many characters.
const MAX_MSG: usize = 4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// Counts up from 1 for the life of the process, so a reader can ask for what is new.
    pub seq: u64,
    pub at_ms: i64,
    pub level: Level,
    /// Which part of the runtime spoke: `"script"`, `"database"`, `"job"`, `"schedule"`,
    /// `"worker"`, `"calls"`, `"panic"`, `"server"`, `"live"`, `"config"`, `"jwt"`.
    pub source: &'static str,
    /// `shard/name`, when the message is about one script.
    pub script: Option<String>,
    pub msg: String,
}

impl Line {
    /// The line as it is written to stderr, without the newline.
    pub fn to_json(&self) -> String {
        let mut s = format!("{{\"at_ms\":{},\"level\":\"{}\",\"source\":", self.at_ms, self.level.name());
        json::str_into(&mut s, self.source);
        if let Some(script) = &self.script {
            s.push_str(",\"script\":");
            json::str_into(&mut s, script);
        }
        s.push_str(",\"msg\":");
        json::str_into(&mut s, &self.msg);
        s.push('}');
        s
    }
}

struct Ring {
    next: u64,
    lines: VecDeque<Line>,
}

static RING: Mutex<Ring> = Mutex::new(Ring { next: 1, lines: VecDeque::new() });

fn ring() -> std::sync::MutexGuard<'static, Ring> {
    RING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Write one message: a JSON line on stderr, and a place among the last `KEEP` in memory.
pub fn emit(level: Level, source: &'static str, script: Option<&str>, msg: &str) {
    let msg = match msg.char_indices().nth(MAX_MSG) {
        Some((cut, _)) => format!("{}…", &msg[..cut]),
        None => msg.to_string(),
    };
    let mut line = Line { seq: 0, at_ms: crate::run::now_ms(), level, source, script: script.map(str::to_string), msg };
    let mut text = line.to_json();
    text.push('\n');
    {
        let mut r = ring();
        line.seq = r.next;
        r.next += 1;
        if r.lines.len() >= KEEP {
            r.lines.pop_front();
        }
        r.lines.push_back(line);
    }
    // One write per line, so lines from different threads do not mix. Not eprintln!: a closed
    // stderr must not take the caller down. The runtime's own unit tests keep quiet.
    if !cfg!(test) {
        let _ = std::io::stderr().lock().write_all(text.as_bytes());
    }
}

pub fn error(source: &'static str, msg: &str) {
    emit(Level::Error, source, None, msg);
}

pub fn warn(source: &'static str, msg: &str) {
    emit(Level::Warn, source, None, msg);
}

pub fn info(source: &'static str, msg: &str) {
    emit(Level::Info, source, None, msg);
}

/// An error about one script. Generated code calls this when a query fails.
pub fn script_error(source: &'static str, script: &str, msg: &str) {
    emit(Level::Error, source, Some(script), msg);
}

/// The newest `limit` lines, oldest first.
pub fn recent(limit: usize) -> Vec<Line> {
    let r = ring();
    r.lines.iter().skip(r.lines.len().saturating_sub(limit)).cloned().collect()
}

/// The lines written after the one numbered `seq`, oldest first. Lines that already left the
/// buffer are gone: compare the first `seq` returned with the one asked for to notice a gap.
pub fn since(seq: u64) -> Vec<Line> {
    ring().lines.iter().filter(|l| l.seq > seq).cloned().collect()
}

/// Report panics as log lines (source `"panic"`, with the message and where it happened)
/// instead of the standard text. Called once when the server starts.
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let what = info.payload().downcast_ref::<&str>().copied().or_else(|| info.payload().downcast_ref::<String>().map(String::as_str)).unwrap_or("panic");
        let msg = match info.location() {
            Some(l) => format!("{what} at {}:{}", l.file(), l.line()),
            None => what.to_string(),
        };
        emit(Level::Error, "panic", None, &msg);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_one_json_object_and_stays_in_memory() {
        script_error("database", "notes/add", "no such table: \"notes\"\nline two");
        let line = recent(KEEP).into_iter().rfind(|l| l.script.as_deref() == Some("notes/add")).expect("the line is kept");
        assert_eq!((line.level, line.source), (Level::Error, "database"));
        let text = line.to_json();
        assert!(!text.contains('\n'), "{text}");
        let parsed = json::parse(&text).expect("valid JSON");
        assert_eq!(parsed.get("level").and_then(|v| v.as_str()), Some("error"));
        assert_eq!(parsed.get("script").and_then(|v| v.as_str()), Some("notes/add"));
        assert_eq!(parsed.get("msg").and_then(|v| v.as_str()), Some("no such table: \"notes\"\nline two"));
        assert!(parsed.get("at_ms").and_then(|v| v.as_int()).is_some_and(|t| t > 0));
    }

    #[test]
    fn memory_holds_the_last_lines_only_and_numbers_them() {
        let first = recent(1).first().map(|l| l.seq).unwrap_or(0);
        for i in 0..KEEP + 20 {
            info("worker", &format!("filler {i}"));
        }
        let all = recent(usize::MAX);
        assert_eq!(all.len(), KEEP);
        assert!(all.windows(2).all(|w| w[0].seq < w[1].seq));
        assert!(all.last().unwrap().seq >= first + (KEEP + 20) as u64);
        assert_eq!(recent(3).len(), 3);
        let newest = all.last().unwrap().seq;
        assert!(since(newest).is_empty());
        assert!(since(newest - 2).len() >= 2);
    }

    #[test]
    fn a_long_message_is_cut() {
        warn("worker", &"é".repeat(MAX_MSG + 50));
        let line = recent(KEEP).into_iter().rfind(|l| l.msg.starts_with("éé")).expect("kept");
        assert_eq!(line.msg.chars().count(), MAX_MSG + 1);
    }
}
