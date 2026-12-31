//! Grouped HTML view, template, partial, form, island, and helper integration tests.
#[path = "../../capkit/mod.rs"]
mod capkit;
#[path = "../../pgkit/mod.rs"]
mod pgkit;
#[path = "../../tmpkit/mod.rs"]
mod tmpkit;

mod forms;
mod fuzz_css;
mod helper_crates;
mod helper_graph;
mod helpers_and_params;
mod helpers_now_quotes_arith;
mod islands;
mod multipart_types_islands_live;
mod nested;
mod partials;
mod title;
mod tmpl_eq;
mod ui;
