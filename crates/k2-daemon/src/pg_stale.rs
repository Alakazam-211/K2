//! Re-export of [`k2_sql::pg_stale`] ensuring the daemon SQL host is installed.

pub use k2_sql::pg_stale::*;

pub fn check_all(ops: &dyn StaleOps) -> Vec<Finding> {
    crate::sql::init_host();
    k2_sql::pg_stale::check_all(ops)
}

pub fn tick() -> Vec<Finding> {
    crate::sql::init_host();
    k2_sql::pg_stale::tick()
}

pub fn spawn() {
    crate::sql::init_host();
    k2_sql::pg_stale::spawn();
}
