//! Rows of the route policy table (`routes::route_policy::ROUTES`): the
//! handover to K5 (K2 0.46.20, brand k2 builds only; a partner build has
//! no such route). The handler wants the owner token, and then the person
//! at this computer (`k5_handover::arm`).

#[cfg(k2_bridge_serve)]
use super::Floor::Owner;
#[cfg(k2_bridge_serve)]
use super::{get, post};
use super::Route;

#[cfg(k2_bridge_serve)]
pub(super) const ROWS: &[Route] = &[post("/cli/k5-handover/arm", Owner), get("/cli/k5-handover/status", Owner)];

#[cfg(not(k2_bridge_serve))]
pub(super) const ROWS: &[Route] = &[];
