//! Thin daemon facade over [`k2_docs::board_file`].

pub use k2_docs::board_file::{held, map, save, stage, verbs};

pub mod routes {
    pub use k2_docs::board_file::routes::{
        max_body, meta_verb, sniff_image, BLOB, BLOB_PUT, COPY, COPY_RESCUE, CREATE, FIELDS,
        HELD_MINE, HELD_RESOLVE, INFO, LIST, MAX_OPS, MERGE, PREFIX, READ, ROUTES, SAVE, START,
        VERB,
    };

    use std::collections::HashMap;
    use crate::cli_response::CliResponse;
    use crate::docs::caller::DocCaller;

    pub fn handle(
        method: &str,
        path: &str,
        params: &HashMap<String, String>,
        body: &[u8],
        caller: &DocCaller,
    ) -> CliResponse {
        crate::docs_host::ensure_installed();
        k2_docs::board_file::routes::handle(method, path, params, body, caller)
    }
}
