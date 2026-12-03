//! `k5 home-group`: the shell CLI answers it (`cli/src/home-group.sh`,
//! 0.47.1). Its lane makes it native here, and only here: the family's
//! words, owner, verb rows and `run` live in this module, and
//! `route::TABLE` reads them.

crate::route::shell_family!(&["home-group", "home-groups"]);
