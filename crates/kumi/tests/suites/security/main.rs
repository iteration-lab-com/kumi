//! Grouped security, auth, hardening, session, upload, and webhook integration tests.
#[path = "../../capkit/mod.rs"]
mod capkit;
#[path = "../../clients/kotlin.rs"]
mod kotlin;
#[path = "../../pgkit/mod.rs"]
mod pgkit;
#[path = "../../tmpkit/mod.rs"]
mod tmpkit;

#[path = "../../apikey_identity.rs"]
mod apikey_identity;
#[path = "../../cache_private.rs"]
mod cache_private;
#[path = "../../hardening.rs"]
mod hardening;
#[path = "../../hardening2.rs"]
mod hardening2;
mod outsiders;
mod ratelimit;
#[path = "../../review3_keys.rs"]
mod review3_keys;
mod review3_sessions;
mod review3_tokens;
mod review3_webhooks;
#[path = "../../review4_webhooks.rs"]
mod review4_webhooks;
#[path = "../../sandbox_pages.rs"]
mod sandbox_pages;
#[path = "../../security.rs"]
mod security;
#[path = "../../security_prelaunch.rs"]
mod security_prelaunch;
#[path = "../../session_ends.rs"]
mod session_ends;
mod session_ends_live;
#[path = "../../uploads.rs"]
mod uploads;
#[path = "../../uploads_limits.rs"]
mod uploads_limits;
mod wave1_p0_safety;
#[path = "../../webhook.rs"]
mod webhook;
