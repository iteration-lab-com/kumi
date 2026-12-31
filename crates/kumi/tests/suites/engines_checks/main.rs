//! Grouped interpreter/compiler parity, check, quick, property, and scale tests.
#[path = "../../capkit/mod.rs"]
mod capkit;
#[allow(dead_code)]
#[path = "../../../src/diag.rs"]
mod diag;
#[path = "../../fixtures/mod.rs"]
mod fixtures;
#[path = "../../pgkit/mod.rs"]
mod pgkit;
#[path = "../../tmpkit/mod.rs"]
mod tmpkit;

mod body_cycle;
mod check_late;
mod checks;
mod determinism;
mod engines_pages;
mod engines_reach;
mod examples_more;
mod fastloop;
mod http_lacks;
#[path = "../../longtext.rs"]
mod longtext;
mod property;
mod quick;
mod quick_remembered;
mod reports;
mod scale_bench;
mod shards;
mod test_filters;
mod verify;
