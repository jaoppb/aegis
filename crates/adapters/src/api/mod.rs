//! The controller-agent HTTP API: the axum server that admits only tagged tailnet peers and the
//! reqwest client that calls it. The wire types live in `aegis-api`.

mod agent;
mod browser;
mod client;
mod controller;
mod controller_env;
mod documented;
mod enroll;
mod extract;
mod nodes;
mod refusal;
mod restoring;
mod server;
mod shell;
mod upkeep;
mod volume_address;
mod volume_route;
mod watching;
mod wire;

pub use agent::{
    StartUp, marker_routes, reconcile_at_start, reconcile_routes, restore_routes, serve_agent,
    serve_agent_for, serve_agent_from_env,
};
pub use client::{ApiClient, ClientError, Upload};
pub use controller::{
    AgentAddress, Binding, FleetChanges, FleetPart, FleetParts, Hub, Upkeep, controller_document,
};
pub use controller_env::{REPOSITORY_REQUIRED, serve_controller_from_env};
pub use enroll::{
    CLIENT_ID_VAR, CLIENT_SECRET_VAR, CONTROLLER_REQUIRED, ControllerDesk, enroll_routes,
};
pub use nodes::node_routes;
pub use server::{
    ListenAddress, Operated, Routes, ServeError, serve, serve_controller, serve_controller_for,
};
pub use shell::{EmbeddedFile, Shell};
pub use volume_route::VolumeRoute;
