//! Grouped agent, REST API, SaaS, first-user, and production ergonomics tests.
#[path = "../../pgkit/mod.rs"]
mod pgkit;
#[path = "../../tmpkit/mod.rs"]
mod tmpkit;

mod agent_ergonomics;
mod ergonomics;
mod first_user;
mod first_user_2;
mod prod_readiness;
mod rest_api_ergonomics;
mod saas_extras;
mod v0136_dx_wave;
#[path = "../../v0136_wave2a_dx.rs"]
mod v0136_wave2a_dx;
