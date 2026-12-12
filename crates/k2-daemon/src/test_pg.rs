//! Re-export of [`k2_sql::test_pg`] for daemon real-Postgres tests.

#![cfg(test)]

pub(crate) use k2_sql::test_pg::*;
