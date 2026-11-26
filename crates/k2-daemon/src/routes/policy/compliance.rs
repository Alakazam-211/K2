//! Rows of the route policy table (`routes::route_policy::ROUTES`):
//! the `/cli/compliance` routes (the SOC 2 report card, build pack
//! `build-k5-report-card-r0-v1` §5.1), sorted by path. Exact paths only:
//! ids go in `?id=`.
//! The floors and what a row means are documented in `route_policy.rs`.
//! Logins only: the handlers (`compliance_routes`) refuse every caller kind
//! they don't name, agents included, and the purge adds the Owner's fresh
//! in-person confirm.

use super::Floor::{Admin, Member, Owner};
use super::{get, post, Route};

pub(super) const ROWS: &[Route] = &[
    // Not in this version: `{"available": false}`.
    get("/cli/compliance/auditors", Member),
    // The card, one check, one evidence item: own lines below Admin.
    get("/cli/compliance/card", Member),
    get("/cli/compliance/check", Member),
    get("/cli/compliance/devices", Member),
    get("/cli/compliance/evidence", Member),
    get("/cli/compliance/ledger", Member),
    // The table's highest login floor; the handler adds the fresh vault
    // confirm (`compliance-purge`).
    post("/cli/compliance/purge", Owner),
    post("/cli/compliance/run", Admin),
    get("/cli/compliance/runs", Admin),
    // `compliance.enabled` and its days: the Owner only.
    post("/cli/compliance/settings", Owner),
];
