//! `k5 server-login`: the shell CLI answers it (`cli/src/sudo.sh`). Its
//! lane makes it native here, and only here: the family's words, owner,
//! verb rows and `run` live in this module, and `route::TABLE` reads them.

crate::route::shell_family!(&["server-login"]);
