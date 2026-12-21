//! Rust port of `SonarLite.Core`: everything SonarLite needs to run the official
//! SteelSeriesSonar.exe without GG and to drive it through its REST API.
//! See docs/sonar-api.md for the protocol details.

mod gg_host;
mod models;
mod sonar_client;
mod sonar_config;
mod sonar_process;
mod volume_curve;
mod win;

pub use gg_host::{GgHost, SonarStatus};
pub use models::*;
pub use sonar_client::SonarClient;
pub use sonar_config::SonarConfig;
pub use sonar_process::{SonarProcess, SonarState};
pub use volume_curve::to_decibels;
