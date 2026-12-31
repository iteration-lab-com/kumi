//! Grouped typed client, desktop shell, nested value, and rich type integration tests.
#[path = "../../capkit/mod.rs"]
mod capkit;
#[path = "../../clients/form.rs"]
mod form;
#[path = "../../clients/kotlin.rs"]
mod kotlin;
#[path = "../../pgkit/mod.rs"]
mod pgkit;
#[path = "../../tmpkit/mod.rs"]
mod tmpkit;

#[path = "../../clients_kotlin.rs"]
mod clients_kotlin;
#[path = "../../clients_live_swift.rs"]
mod clients_live_swift;
mod clients_wide;
mod dates;
mod desktop;
#[path = "../../desktop_choose.rs"]
mod desktop_choose;
mod hardening;
mod lists;
#[path = "../../nested_values.rs"]
mod nested_values;
#[path = "../../review2_clients.rs"]
mod review2_clients;
mod rich_types;
