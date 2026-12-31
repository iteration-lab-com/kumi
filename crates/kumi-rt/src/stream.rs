//! Server-Sent Events (SSE) response streaming for `format = "sse"` actions (`cx.stream`).
//!
//! When running inside a live HTTP server (`net::OffloadStream`), every call to `cx.stream.event`,
//! `.json`, `.data`, or `.comment` flushes an SSE frame immediately over a chunked HTTP/1.1
//! `text/event-stream` response without waiting for the action to finish. In tests (`kumi test`),
//! frames are captured in memory so examples remain deterministic and offline.
use crate::json::Json;
use std::cell::RefCell;

type StreamSink = Box<dyn FnMut(&[u8]) -> bool>;

thread_local! {
    static ACTIVE_SINK: RefCell<Option<StreamSink>> = const { RefCell::new(None) };
}

struct SinkGuard {
    prev: Option<StreamSink>,
}

impl Drop for SinkGuard {
    fn drop(&mut self) {
        ACTIVE_SINK.with(|cell| {
            *cell.borrow_mut() = self.prev.take();
        });
    }
}

/// Bind a live wire sink for `cx.stream` on the current worker thread for the duration of `f`.
/// Restores any previous sink on normal return or unwind.
pub fn with_sink<T>(sink: StreamSink, f: impl FnOnce() -> T) -> T {
    let prev = ACTIVE_SINK.with(|cell| cell.borrow_mut().replace(sink));
    let _guard = SinkGuard { prev };
    f()
}

/// Format a single W3C Server-Sent Events frame.
/// - Strips `\r` and `\n` from `event` so callers cannot inject extra SSE fields.
/// - Splits multi-line `data` across multiple `data: ...` lines per the SSE specification,
///   for which `\r\n`, `\n` and a `\r` by itself all end a line.
pub fn format_sse_frame(event: Option<&str>, data: &str) -> String {
    let mut out = String::with_capacity(data.len() + 32);
    if let Some(ev) = event {
        let clean: String = ev.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
        if !clean.is_empty() {
            out.push_str("event: ");
            out.push_str(&clean);
            out.push('\n');
        }
    }
    if data.is_empty() {
        out.push_str("data: \n");
    } else {
        for line in data.split('\n') {
            for part in line.strip_suffix('\r').unwrap_or(line).split('\r') {
                out.push_str("data: ");
                out.push_str(part);
                out.push('\n');
            }
        }
    }
    out.push('\n');
    out
}

/// Streaming SSE writer exposed as `cx.stream` on actions declaring `format = "sse"`.
#[derive(Default, Debug)]
pub struct EventStream {
    events: Vec<(Option<String>, String)>,
    closed: bool,
}

impl EventStream {
    pub fn new() -> EventStream {
        EventStream { events: Vec::new(), closed: false }
    }

    fn emit(&mut self, event: Option<&str>, data: &str) -> bool {
        if self.closed {
            return false;
        }
        let frame = format_sse_frame(event, data);
        let ok = ACTIVE_SINK.with(|cell| match cell.borrow_mut().as_mut() {
            Some(sink) => sink(frame.as_bytes()),
            None => {
                self.events.push((event.map(str::to_string), data.to_string()));
                true
            }
        });
        if !ok {
            self.closed = true;
        }
        ok
    }

    /// Emit a named SSE event (`event: <name>\ndata: <data>\n\n`).
    /// Returns `false` if the client disconnected.
    pub fn event(&mut self, event: &str, data: &str) -> bool {
        self.emit(Some(event), data)
    }

    /// Emit a named SSE event whose payload is serialized JSON.
    /// Returns `false` if the client disconnected.
    pub fn json(&mut self, event: &str, value: &Json) -> bool {
        self.emit(Some(event), &value.to_string())
    }

    /// Emit an unnamed SSE data frame (`data: <data>\n\n`).
    /// Returns `false` if the client disconnected.
    pub fn data(&mut self, data: &str) -> bool {
        self.emit(None, data)
    }

    /// Emit an SSE comment heartbeat (`: <text>\n\n`) to keep proxies/connections alive.
    /// Returns `false` if the client disconnected.
    pub fn comment(&mut self, text: &str) -> bool {
        if self.closed {
            return false;
        }
        let clean: String = text.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
        let frame = format!(": {clean}\n\n");
        let ok = ACTIVE_SINK.with(|cell| match cell.borrow_mut().as_mut() {
            Some(sink) => sink(frame.as_bytes()),
            None => true,
        });
        if !ok {
            self.closed = true;
        }
        ok
    }

    /// True once the client has closed the SSE connection.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Captured events (populated in tests when no live HTTP wire sink is bound).
    pub fn into_events(self) -> Vec<(Option<String>, String)> {
        self.events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn formats_named_multiline_and_sanitized_sse_frames() {
        assert_eq!(format_sse_frame(Some("delta"), "hello"), "event: delta\ndata: hello\n\n");
        assert_eq!(format_sse_frame(Some("bad\r\nevent"), "a\r\nb\nc"), "event: badevent\ndata: a\ndata: b\ndata: c\n\n");
        assert_eq!(format_sse_frame(None, ""), "data: \n\n");
        // A browser ends a line at a lone carriage return too: text that holds one must not
        // begin a field, or an event, of its own.
        assert_eq!(
            format_sse_frame(Some("chat"), "hi\revent: admin\rdata: owned\r\rdata: 2"),
            "event: chat\ndata: hi\ndata: event: admin\ndata: data: owned\ndata: \ndata: data: 2\n\n"
        );
    }

    #[test]
    fn event_stream_writes_to_live_sink_and_stops_when_closed() {
        let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        let b2 = buf.clone();
        let mut writes = 0usize;
        with_sink(
            Box::new(move |chunk| {
                writes += 1;
                if writes > 2 {
                    return false;
                }
                b2.lock().unwrap().extend_from_slice(chunk);
                true
            }),
            || {
                let mut s = EventStream::new();
                assert!(s.json("delta", &Json::object(&[("t", Json::str("Hi"))])));
                assert!(s.comment("keep-alive"));
                assert!(!s.data("dropped"));
                assert!(s.is_closed());
                assert!(!s.data("never-called"));
            },
        );
        let text = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
        assert_eq!(text, "event: delta\ndata: {\"t\":\"Hi\"}\n\n: keep-alive\n\n");
    }
}
