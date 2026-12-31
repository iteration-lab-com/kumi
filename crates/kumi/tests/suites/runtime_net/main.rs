//! Grouped HTTP server, network, outbound, live push, dashboard, and background job tests.
#[path = "../../background/mod.rs"]
mod background;
#[path = "../../capkit/mod.rs"]
mod capkit;
#[path = "../../pgkit/mod.rs"]
mod pgkit;
#[path = "../../tmpkit/mod.rs"]
mod tmpkit;

mod calls;
mod capabilities;
mod closed_stdout;
mod cookies_meta_body;
#[path = "../../dash.rs"]
mod dash;
#[path = "../../direct_push.rs"]
mod direct_push;
mod durable_jobs;
mod error_keep_jobs;
mod etag;
#[path = "../../exactly_once.rs"]
mod exactly_once;
mod fast_recovery;
#[path = "../../file_answers.rs"]
mod file_answers;
mod fuzz_protocol;
mod fuzz_ws_sse;
mod gzip;
#[path = "../../net.rs"]
mod net;
mod outbound;
#[path = "../../outbound_again.rs"]
mod outbound_again;
mod outbound_files;
mod pushes;
#[path = "../../replay.rs"]
mod replay;
mod sched;
mod serve;
mod serve_building;
#[path = "../../smtp.rs"]
mod smtp;
