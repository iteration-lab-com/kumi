//! Grouped component system, starter, catalogue, git-add, and parameter integration tests.
#[path = "../../capkit/mod.rs"]
mod capkit;
#[path = "../../pgkit/mod.rs"]
mod pgkit;
#[path = "../../tmpkit/mod.rs"]
mod tmpkit;

#[path = "../../components.rs"]
mod components;
mod components_catalogue;
#[path = "../../components_first_party.rs"]
mod components_first_party;
mod components_git;
mod components_land;
#[path = "../../components_more.rs"]
mod components_more;
mod components_third;
mod csv_export_update;
mod init_with;
mod review3_components;
#[path = "../../review3_parameters.rs"]
mod review3_parameters;
mod starter;
