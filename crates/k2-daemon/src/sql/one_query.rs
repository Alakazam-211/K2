//! SQL a role runs goes to Postgres as one query, never through psql.
//!
//! psql reads its own meta-commands (`\` then a word) in what it is given,
//! anywhere outside a quoted literal, a quoted name or a comment: they act
//! on the machine psql runs on, not in the database. Postgres has none:
//! a backslash there is a syntax error. So the role-level runs (`k2 db
//! migrate`'s files, the import's statements, the store and rows doors,
//! K2's own role SQL) connect with tokio-postgres and send the text as one
//! simple query: one implicit transaction, the server's own error.
//!
//! [`meta_command_at`] finds the first backslash outside a literal, name or
//! comment, as psql's lexer would see it. `k2 db migrate` refuses a file
//! with one and names its line; K2's superuser runs (through the root
//! helper, which still uses psql, with `-X`) refuse one before sending.

use std::time::Duration;

/// One role-level run: where it connects and as whom. `psql` is the
/// client binary the test double records (the real run doesn't use it).
pub struct RoleSql<'a> {
    #[cfg_attr(not(test), allow(dead_code))]
    pub psql: &'a str,
    pub port: u16,
    pub db: &'a str,
    pub user: &'a str,
    pub password: &'a str,
    /// `SET ROLE` first, on the same connection.
    pub set_role: Option<&'a str>,
}

/// The first psql meta-command in `sql`: its 1-based line and the command
/// (`\!`, `\o`, …). `None` when every backslash is inside a literal
/// (`'…'`, `E'…'`, `$tag$…$tag$`), a quoted name (`"…"`) or a comment.
///
/// psql reads `'…'` by the server's `standard_conforming_strings`: on, a
/// backslash in it is a character; off, it starts a sequence as in `E'…'`.
/// This is the reading with it on: every session K2 sends text through
/// psql in sets it on first ([`super::PIN_SEARCH_PATH`], `PGOPTIONS` on
/// the session lane), whatever the database's own setting says.
pub(crate) fn meta_command_at(sql: &str) -> Option<(usize, String)> {
    scan(sql, true)
}

/// One reading of `sql` (`standard`: `standard_conforming_strings` on).
pub(crate) fn scan(sql: &str, standard: bool) -> Option<(usize, String)> {
    let b = sql.as_bytes();
    let mut i = 0;
    let mut line = 1;
    // psql: a name continues with letters, digits, `_` and `$`.
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    while i < b.len() {
        match b[i] {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b'\\' => {
                let mut j = i + 1;
                while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'\\' && j - i < 16 {
                    j += 1;
                }
                return Some((line, String::from_utf8_lossy(&b[i..j.max(i + 1)]).into_owned()));
            }
            b'\'' => {
                // In E'…' a backslash starts a sequence (\n, \'); in '…' (standard strings) it is a character.
                let e_string = !standard || (i > 0 && matches!(b[i - 1], b'E' | b'e') && (i < 2 || !ident(b[i - 2])));
                i += 1;
                while i < b.len() {
                    match b[i] {
                        b'\\' if e_string => i += 2,
                        b'\'' if i + 1 < b.len() && b[i + 1] == b'\'' => i += 2,
                        b'\'' => break,
                        c => {
                            if c == b'\n' {
                                line += 1;
                            }
                            i += 1;
                        }
                    }
                }
                i += 1;
            }
            b'"' => {
                i += 1;
                while i < b.len() {
                    if b[i] == b'"' {
                        if i + 1 < b.len() && b[i + 1] == b'"' {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    if b[i] == b'\n' {
                        line += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let mut depth = 1;
                i += 2;
                while i < b.len() && depth > 0 {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        if b[i] == b'\n' {
                            line += 1;
                        }
                        i += 1;
                    }
                }
            }
            b'$' if i == 0 || !ident(b[i - 1]) => {
                // `$tag$ … $tag$`: a tag is letters, digits and _, not
                // starting with a digit (`$1` is a parameter).
                let mut j = i + 1;
                while j < b.len() && ident(b[j]) && b[j] != b'$' {
                    j += 1;
                }
                if j < b.len() && b[j] == b'$' && !b.get(i + 1).is_some_and(u8::is_ascii_digit) {
                    let tag = &sql[i..=j];
                    let body = j + 1;
                    let end = sql[body..].find(tag).map_or(b.len(), |e| body + e + tag.len());
                    line += sql[i..end].bytes().filter(|c| *c == b'\n').count();
                    i = end;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// A migration file (`label`, workspace-relative) with a psql
/// meta-command: the refusal, naming the file and line.
pub(crate) fn refuse_in_migration(label: &str, sql: &str) -> Result<(), String> {
    match meta_command_at(sql) {
        Some((line, cmd)) => Err(format!(
            "{label}:{line}: {cmd} is a psql meta-command; migrations run directly against Postgres, which has none (a COPY … FROM stdin block too: use INSERT)"
        )),
        None => Ok(()),
    }
}

/// `s` as a string literal, as PostgreSQL's `quote_literal` writes it: with
/// a backslash in it, `E'…'` with the backslash doubled, so it reads the
/// same whatever `standard_conforming_strings` says.
pub(crate) fn quote_literal(s: &str) -> String {
    if s.contains('\\') {
        format!("E'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

/// Text for K2's superuser runs: no NUL (psql reads a line only up to
/// one, so it and the line finder would disagree) and no meta-command.
pub(crate) fn refuse_su_input(stdin: Option<&[u8]>) -> Result<(), String> {
    let Some(s) = stdin else { return Ok(()) };
    if s.contains(&0) {
        return Err("internal: SQL holds a NUL byte; refused".into());
    }
    match meta_command_at(&String::from_utf8_lossy(s)) {
        Some((line, cmd)) => Err(format!("internal: SQL line {line} holds the psql meta-command {cmd}; refused")),
        None => Ok(()),
    }
}

/// A migration (`up`: its text upper-cased, comments out) may not change
/// how strings read: K2 quotes values for standard strings.
pub(crate) fn refuse_string_settings(up: &str) -> Result<(), String> {
    match ["STANDARD_CONFORMING_STRINGS", "BACKSLASH_QUOTE", "CLIENT_ENCODING"].into_iter().find(|s| up.contains(s)) {
        Some(s) => Err(format!(
            "migrations can't set {}: {} reads every value with standard strings on",
            s.to_ascii_lowercase(),
            k2_core::brand::PRODUCT_NAME
        )),
        None => Ok(()),
    }
}

/// The database's and the roles' stored settings (`ALTER DATABASE/ROLE …
/// SET`), as one line, from inside the database.
/// What can leave App code to run at COMMIT after `SET CONSTRAINTS ALL
/// IMMEDIATE`, in this database (this session's temp tables counted, other
/// sessions' left out), as `table.name, …`, or NULL when there is none:
/// - a user-defined deferrable constraint trigger: App code it runs can
///   defer again (by name or ALL) and queue another event;
/// - a deferrable exclusion constraint: its recheck evaluates its index
///   expressions and predicate, which can be App functions that do the same.
/// Postgres's other deferrable constraints run built-in code only (a
/// foreign key's check, a unique recheck: no expressions, and operator
/// classes need a superuser), and referential actions other than NO ACTION
/// are never deferred. The App lane's wrapper and a migration's settings
/// check refuse when this is not NULL.
pub(crate) const DEFERRABLE_TRIGGERS_SQL: &str = "SELECT pg_catalog.string_agg(x.n, ', ' ORDER BY x.n) FROM ( \
     SELECT pg_catalog.quote_ident(c.relname::pg_catalog.text) OPERATOR(pg_catalog.||) '.' \
     OPERATOR(pg_catalog.||) pg_catalog.quote_ident(t.tgname::pg_catalog.text) AS n \
     FROM pg_catalog.pg_trigger t JOIN pg_catalog.pg_class c ON c.oid OPERATOR(pg_catalog.=) t.tgrelid \
     JOIN pg_catalog.pg_namespace s ON s.oid OPERATOR(pg_catalog.=) c.relnamespace \
     WHERE t.tgdeferrable AND NOT t.tgisinternal \
     AND (NOT pg_catalog.starts_with(s.nspname::pg_catalog.text, 'pg_temp') OR s.oid OPERATOR(pg_catalog.=) pg_catalog.pg_my_temp_schema()) \
     UNION ALL \
     SELECT pg_catalog.quote_ident(c.relname::pg_catalog.text) OPERATOR(pg_catalog.||) '.' \
     OPERATOR(pg_catalog.||) pg_catalog.quote_ident(k.conname::pg_catalog.text) \
     FROM pg_catalog.pg_constraint k JOIN pg_catalog.pg_class c ON c.oid OPERATOR(pg_catalog.=) k.conrelid \
     JOIN pg_catalog.pg_namespace s ON s.oid OPERATOR(pg_catalog.=) c.relnamespace \
     WHERE k.contype OPERATOR(pg_catalog.=) 'x' AND k.condeferrable \
     AND (NOT pg_catalog.starts_with(s.nspname::pg_catalog.text, 'pg_temp') OR s.oid OPERATOR(pg_catalog.=) pg_catalog.pg_my_temp_schema()) \
     ) x";

pub(crate) const SETTINGS_SQL: &str = "SELECT coalesce(pg_catalog.string_agg(s.setdatabase::pg_catalog.text OPERATOR(pg_catalog.||) '/' \
     OPERATOR(pg_catalog.||) s.setrole::pg_catalog.text OPERATOR(pg_catalog.||) '=' OPERATOR(pg_catalog.||) pg_catalog.array_to_string(s.setconfig, ','), ';' \
     ORDER BY s.setdatabase, s.setrole), '') FROM pg_catalog.pg_db_role_setting s \
     WHERE s.setdatabase OPERATOR(pg_catalog.=) ANY (ARRAY[0::pg_catalog.oid, (SELECT d.oid FROM pg_catalog.pg_database d \
     WHERE d.datname OPERATOR(pg_catalog.=) pg_catalog.current_database())])";

/// A migration's text, then a check in the same transaction: if a stored
/// setting changed (the text check before it reads text, not SQL: a name
/// split across `EXECUTE`, `U&"…"` or a literal gets past it), the whole
/// migration rolls back. `SET CONSTRAINTS ALL IMMEDIATE` first: a deferred
/// constraint trigger the migration queued fires there, before the check,
/// not at COMMIT after it. A user-defined deferrable constraint trigger or
/// a deferrable exclusion constraint ([`DEFERRABLE_TRIGGERS_SQL`]) is
/// refused there too: App code it runs can defer again and queue work for
/// COMMIT, after the check.
pub(crate) fn with_settings_check(sql: &str, before: &str) -> String {
    format!(
        "{sql}\n;\nSET CONSTRAINTS ALL IMMEDIATE;\nDO $k2settings$ DECLARE d pg_catalog.text; BEGIN PERFORM pg_catalog.set_config('search_path', 'pg_catalog, pg_temp', true); \
         IF NOT ({SETTINGS_SQL}) OPERATOR(pg_catalog.=) {} THEN \
         RAISE EXCEPTION 'the migration changed a database or role setting (ALTER DATABASE or ALTER ROLE … SET); nothing was applied'; \
         END IF; \
         d := ({DEFERRABLE_TRIGGERS_SQL}); \
         IF d IS NOT NULL THEN \
         RAISE EXCEPTION 'the database has a deferrable constraint trigger or exclusion constraint (%); migrations don''t run with one in this release; nothing was applied', d; \
         END IF; END $k2settings$;\n",
        quote_literal(before)
    )
}

/// A migration's error, with K2's word on the one that comes from running
/// each file as one transaction.
pub(crate) fn migration_hint(e: super::OpsError) -> super::OpsError {
    match e {
        super::OpsError::Engine(m) if m.contains("cannot run inside a transaction block") => super::OpsError::Engine(format!(
            "{m}\nHINT:  each migration file runs as one transaction; CREATE INDEX CONCURRENTLY and the like can't run there: use CREATE INDEX"
        )),
        other => other,
    }
}

/// Built-in functions that run SQL given to them as text (or read a whole
/// table, schema or database by name): the parse filter can't see that
/// SQL, so the App-session lane refuses them by name and K2 takes EXECUTE
/// on them from PUBLIC in every database it manages. From PG17's
/// pg_catalog (the real-Postgres check lists the catalog's candidates).
pub(crate) const STRING_RUNNERS: &[&str] = &[
    "query_to_xml",
    "query_to_xmlschema",
    "query_to_xml_and_xmlschema",
    "cursor_to_xml",
    "cursor_to_xmlschema",
    "table_to_xml",
    "table_to_xmlschema",
    "table_to_xml_and_xmlschema",
    "schema_to_xml",
    "schema_to_xmlschema",
    "schema_to_xml_and_xmlschema",
    "database_to_xml",
    "database_to_xmlschema",
    "database_to_xml_and_xmlschema",
    "ts_stat",
    "ts_rewrite",
];

/// Superuser SQL: EXECUTE on every overload of [`STRING_RUNNERS`] taken
/// from PUBLIC in this database. Idempotent.
pub(crate) fn revoke_string_runners_sql() -> String {
    let names = STRING_RUNNERS.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ");
    format!(
        "DO $k2runners$\nDECLARE f regprocedure;\nBEGIN\n  FOR f IN SELECT p.oid::regprocedure FROM pg_catalog.pg_proc p \
         WHERE (p.proname IN ({names}) OR p.proname LIKE 'crosstab%' OR p.proname = 'connectby' OR p.proname LIKE 'dblink%') \
         AND (p.pronamespace = 'pg_catalog'::regnamespace OR EXISTS (SELECT 1 FROM pg_catalog.pg_depend d \
         WHERE d.classid = 'pg_catalog.pg_proc'::regclass AND d.objid = p.oid AND d.deptype = 'e')) LOOP\n    \
         EXECUTE format('REVOKE EXECUTE ON FUNCTION %s FROM PUBLIC', f);\n  END LOOP;\nEND\n$k2runners$;\n"
    )
}

/// Comments out of `sql` (`--` to the line's end, nested `/* */`), never
/// inside a literal, a quoted name or a dollar quote: what the migration
/// text checks read. Standard strings (as every K2 session reads them).
pub(crate) fn strip_comments(sql: &str) -> String {
    let b = sql.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    while i < b.len() {
        match b[i] {
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let mut depth = 1;
                i += 2;
                while i < b.len() && depth > 0 {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                out.push(b' ');
            }
            b'\'' | b'"' => {
                let q = b[i];
                let e_string = q == b'\'' && i > 0 && matches!(b[i - 1], b'E' | b'e') && (i < 2 || !ident(b[i - 2]));
                let start = i;
                i += 1;
                while i < b.len() {
                    if e_string && b[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b[i] == q {
                        if b.get(i + 1) == Some(&q) {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                i = (i + 1).min(b.len());
                out.extend_from_slice(&b[start..i]);
            }
            b'$' if i == 0 || !ident(b[i - 1]) => {
                let mut j = i + 1;
                while j < b.len() && ident(b[j]) && b[j] != b'$' {
                    j += 1;
                }
                if j < b.len() && b[j] == b'$' && !b.get(i + 1).is_some_and(u8::is_ascii_digit) {
                    let tag = &sql[i..=j];
                    let end = sql[j + 1..].find(tag).map_or(b.len(), |e| j + 1 + e + tag.len());
                    out.extend_from_slice(&b[i..end]);
                    i = end;
                } else {
                    out.push(b[i]);
                    i += 1;
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A migration's top-level transaction control: each file is one
/// transaction (with the settings check at its end), so an outer
/// `BEGIN; … COMMIT;` is taken off and any other `COMMIT`, `ROLLBACK`,
/// `END`, `ABORT`, `BEGIN` or `START TRANSACTION` at the top level is
/// refused, naming it. `BEGIN ATOMIC` bodies and `ROLLBACK TO` are SQL.
pub(crate) fn migration_body(sql: &str) -> Result<String, String> {
    let stmts = top_level_statements(sql);
    let words: Vec<String> = stmts.iter().map(|s| strip_comments(s).split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_uppercase()).collect();
    let keep: Vec<usize> = (0..stmts.len()).filter(|i| !words[*i].is_empty()).collect();
    let begin = |w: &str| matches!(w, "BEGIN" | "BEGIN WORK" | "BEGIN TRANSACTION" | "START TRANSACTION");
    let end = |w: &str| matches!(w, "COMMIT" | "COMMIT WORK" | "COMMIT TRANSACTION" | "END" | "END WORK" | "END TRANSACTION");
    let wrapped = keep.len() >= 2 && begin(&words[keep[0]]) && end(&words[*keep.last().unwrap_or(&0)]);
    let inner: Vec<usize> = if wrapped { keep[1..keep.len() - 1].to_vec() } else { keep.clone() };
    let mut atomic = false;
    for &i in &inner {
        let w = &words[i];
        if w.contains("BEGIN ATOMIC") {
            atomic = !w.ends_with(" END");
            continue;
        }
        if atomic {
            atomic = !(w == "END" || w.ends_with(" END"));
            continue;
        }
        let first = w.split(' ').next().unwrap_or("");
        let control = begin(w)
            || matches!(first, "COMMIT" | "END" | "ABORT")
            || (first == "ROLLBACK" && !w.starts_with("ROLLBACK TO"))
            || w.starts_with("START TRANSACTION")
            || w.starts_with("PREPARE TRANSACTION");
        if control {
            return Err(format!("{first}: each migration file runs as one transaction; take it out (an outer BEGIN; … COMMIT; is fine)"));
        }
    }
    if !wrapped {
        return Ok(sql.to_string());
    }
    Ok(inner.iter().map(|i| format!("{};\n", stmts[*i])).collect())
}

/// `sql`'s top-level statements: split on `;` outside literals, names,
/// dollar quotes and comments.
pub(crate) fn top_level_statements(sql: &str) -> Vec<String> {
    let masked = strip_comments_mask(sql);
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in masked.char_indices() {
        if c == ';' {
            let piece = sql[start..i].trim();
            if !piece.is_empty() {
                out.push(piece.to_string());
            }
            start = i + 1;
        }
    }
    let piece = sql[start.min(sql.len())..].trim();
    if !piece.is_empty() {
        out.push(piece.to_string());
    }
    out
}

/// `sql` with every literal, name, dollar quote and comment byte replaced
/// by a space (same length, so positions line up).
fn strip_comments_mask(sql: &str) -> String {
    let b = sql.as_bytes();
    let mut m = b.to_vec();
    let mut i = 0;
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    let mut blank = |m: &mut Vec<u8>, a: usize, z: usize| {
        for x in m.iter_mut().take(z.min(b.len())).skip(a) {
            if *x != b'\n' {
                *x = b' ';
            }
        }
    };
    while i < b.len() {
        let start = i;
        match b[i] {
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                blank(&mut m, start, i);
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let mut depth = 1;
                i += 2;
                while i < b.len() && depth > 0 {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                blank(&mut m, start, i);
            }
            b'\'' | b'"' => {
                let q = b[i];
                let e_string = q == b'\'' && i > 0 && matches!(b[i - 1], b'E' | b'e') && (i < 2 || !ident(b[i - 2]));
                i += 1;
                while i < b.len() {
                    if e_string && b[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b[i] == q {
                        if b.get(i + 1) == Some(&q) {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                i = (i + 1).min(b.len());
                blank(&mut m, start, i);
            }
            b'$' if i == 0 || !ident(b[i - 1]) => {
                let mut j = i + 1;
                while j < b.len() && ident(b[j]) && b[j] != b'$' {
                    j += 1;
                }
                if j < b.len() && b[j] == b'$' && !b.get(i + 1).is_some_and(u8::is_ascii_digit) {
                    let tag = &sql[i..=j];
                    i = sql[j + 1..].find(tag).map_or(b.len(), |e| j + 1 + e + tag.len());
                    blank(&mut m, start, i);
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    String::from_utf8_lossy(&m).into_owned()
}

/// The rows `sql` printed, as `psql -q -tA -F '\t'` printed them: one line
/// per row, tab between columns, a NULL as nothing.
fn rows_text(msgs: &[tokio_postgres::SimpleQueryMessage]) -> Vec<u8> {
    let mut out = String::new();
    for m in msgs {
        if let tokio_postgres::SimpleQueryMessage::Row(r) = m {
            let cols: Vec<&str> = (0..r.len()).map(|i| r.get(i).unwrap_or("")).collect();
            out.push_str(&cols.join("\t"));
            out.push('\n');
        }
    }
    out.into_bytes()
}

/// Postgres's own error as psql printed it (`ERROR:  …`, then its detail
/// and hint), so the callers that read those words keep working.
fn error_text(e: &tokio_postgres::Error) -> String {
    match e.as_db_error() {
        Some(d) => {
            let mut m = format!("ERROR:  {}", d.message());
            if let Some(x) = d.detail() {
                m.push_str(&format!("\nDETAIL:  {x}"));
            }
            if let Some(x) = d.hint() {
                m.push_str(&format!("\nHINT:  {x}"));
            }
            m
        }
        None => format!("database connection: {e}"),
    }
}

/// Run `sql` as `c.user` on loopback (scram, as psql did), `SET ROLE`
/// first when asked. On a thread of its own with its own runtime, so it
/// works from async and blocking callers alike.
pub(crate) fn run(c: &RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
    std::thread::scope(|s| {
        s.spawn(|| -> Result<Vec<u8>, String> {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("database runtime: {e}"))?;
            rt.block_on(async {
                let mut cfg = tokio_postgres::Config::new();
                cfg.host("127.0.0.1")
                    .port(c.port)
                    .user(c.user)
                    .password(c.password)
                    .dbname(c.db)
                    .application_name(k2_core::brand::CLI_NAME)
                    // A database's own setting can't change how K2's quoted
                    // values read.
                    .options(k2_root_proto::pg_major::STANDARD_STRINGS)
                    .connect_timeout(Duration::from_secs(10));
                let (client, conn) = cfg.connect(tokio_postgres::NoTls).await.map_err(|e| error_text(&e))?;
                let driver = tokio::spawn(conn);
                let ran = async {
                    if let Some(role) = c.set_role {
                        client.batch_execute(&format!("SET ROLE {}", super::pg_quote_ident(role))).await.map_err(|e| error_text(&e))?;
                    }
                    client.simple_query(sql).await.map(|m| rows_text(&m)).map_err(|e| error_text(&e))
                }
                .await;
                drop(client);
                let _ = driver.await;
                ran
            })
        })
        .join()
        .unwrap_or_else(|_| Err("the database call's thread stopped".into()))
    })
}

#[cfg(test)]
#[path = "one_query_real_pg.rs"]
mod real_pg;

#[cfg(test)]
mod tests {
    use super::meta_command_at as at;

    /// The App-session lane still uses psql (`-c` only, parsed SQL): it
    /// reads no psqlrc (`-X`) and a meta-command never reaches it.
    #[test]
    fn the_session_lane_reads_no_psqlrc_and_refuses_a_meta_command() {
        use super::super::{guest_psql_args, run_guest_psql, GuestConn};
        let g = GuestConn {
            db: "ws_x".into(),
            cluster: crate::sql::cluster::Cluster::layout(17, 5432, "test"),
            mig_user: "ws_x_migrator".into(),
            mig_pw: "pw".into(),
            login: "ws_x_app".into(),
            actor: crate::sql::actor::GuestActor {
                principal: "00000000-0000-4000-8000-000000000001".into(),
                kind: crate::sql::actor::ACTOR_KIND_GUEST,
                actor: "guest:1".into(),
                pass: "p1".into(),
                workspace: None,
                on_behalf_of: None,
            },
            internal: vec![],
            claims: None,
        };
        for rows_only in [true, false] {
            assert!(guest_psql_args(&g, rows_only).iter().any(|a| a == "-X"), "rows_only={rows_only}");
        }
        let ops = crate::sql::sysops::FakeSystemOps::default();
        let mut args = guest_psql_args(&g, true);
        args.extend(["-c".to_string(), "SELECT 1 \\! id".to_string()]);
        let e = run_guest_psql(&ops, &g, &args).expect_err("refused");
        assert!(format!("{e:?}").contains("\\!"), "{e:?}");
        assert!(ops.recorded().iter().all(|l| !l.starts_with("cmd ")), "no psql ran: {:?}", ops.recorded());
    }

    #[test]
    fn a_backslash_outside_literals_names_its_line_and_command() {
        assert_eq!(at("SELECT 1;\n\\! id\n"), Some((2, "\\!".into())));
        assert_eq!(at("CREATE TABLE t (x int);\n\\o /tmp/out\nSELECT 1;"), Some((2, "\\o".into())));
        // Mid-line is a meta-command too, for psql.
        assert_eq!(at("SELECT 1; \\gexec"), Some((1, "\\gexec".into())));
        assert_eq!(at("SELECT 1 \\g"), Some((1, "\\g".into())));
        // COPY … FROM stdin's data block ends with one.
        assert_eq!(at("COPY t FROM stdin;\n1\tx\n\\.\n"), Some((3, "\\.".into())));
        // After a literal on an earlier line, the line count holds.
        assert_eq!(at("SELECT 'a\nb';\n\\c other"), Some((3, "\\c".into())));
    }

    /// What psql's lexer does, case by case, including the texts a lexer
    /// that reads one of these wrongly would pass while psql runs a
    /// meta-command.
    #[test]
    fn the_line_finder_reads_as_psql_does() {
        // E'…': a backslash starts a sequence, so `\'` doesn't end it. A
        // lexer that read E'…' as a standard string would see the `\!`
        // inside it.
        assert_eq!(at("SELECT E'\\'' \\! id'"), Some((1, "\\!".into())));
        assert_eq!(at("SELECT E'a\\'b', 1;"), None);
        // standard_conforming_strings off: psql reads '…' like E'…', and
        // the same text is a literal with it on. K2 sets it on before
        // sending, so the on reading is the one that applies; each
        // reading matches psql's under its own setting.
        let hidden = "SELECT '\\'' \\! id'";
        assert_eq!(super::scan(hidden, true), None);
        assert_eq!(super::scan(hidden, false), Some((1, "\\!".into())));
        assert_eq!(super::scan("SELECT 'C:\\temp\\', 'x';", false), None, "off: \\' stays in the literal");
        // Tagged dollar quotes close only on the same tag; `$1` is a
        // parameter and `a$b$` a name, neither opens one.
        assert_eq!(at("SELECT $a$ x $b$ \\! y $a$;"), None);
        assert_eq!(at("SELECT $a$ x $a$ \\! y $a$"), Some((1, "\\!".into())));
        assert_eq!(at("SELECT $1 \\! x $1"), Some((1, "\\!".into())));
        assert_eq!(at("SELECT a$b$ \\! x $b$"), Some((1, "\\!".into())));
        // Nested comments end at their own depth, not the last `*/`.
        assert_eq!(at("/* a /* b */ \\! c */ SELECT 1;"), None);
        assert_eq!(at("/* a /* b */ */ \\! c"), Some((1, "\\!".into())));
        assert_eq!(at("/* x */ \\! y /* z */"), Some((1, "\\!".into())));
        // `$` continues a name: `a$e'…'` is a name then a standard string,
        // and `x$$` a name, not the start of a dollar quote.
        assert_eq!(at("SELECT a$e'x\\' \\! y"), Some((1, "\\!".into())));
        assert_eq!(at("SELECT x$$ \\! y $$"), Some((1, "\\!".into())));
        // A quoted name ends at `"` (doubled to stay in it).
        assert_eq!(at("SELECT \"a\"\"b\" \\! c"), Some((1, "\\!".into())));
    }

    #[test]
    fn quoting_reads_the_same_whatever_the_string_setting() {
        use super::quote_literal as q;
        assert_eq!(q("plain"), "'plain'");
        assert_eq!(q("it's"), "'it''s'");
        assert_eq!(q("a\\b"), "E'a\\\\b'");
        assert_eq!(q("x\\'); DROP TABLE t; --"), "E'x\\\\''); DROP TABLE t; --'");
        // Both readings of the quoted text keep it one literal.
        for v in ["x\\'); \\! id", "C:\\temp\\", "a''\\''b"] {
            let sql = format!("SELECT {};", q(v));
            assert_eq!(super::scan(&sql, true), None, "{sql}");
            assert_eq!(super::scan(&sql, false), None, "{sql}");
        }
    }

    #[test]
    fn comments_go_but_never_inside_a_literal() {
        use super::strip_comments as s;
        assert_eq!(s("SELECT 1; -- note\nSELECT 2;"), "SELECT 1; \nSELECT 2;");
        assert_eq!(s("SELECT '--x'; ALTER DATABASE d SET standard_conforming_strings = off;"), "SELECT '--x'; ALTER DATABASE d SET standard_conforming_strings = off;");
        assert_eq!(s("SELECT $$ -- in $$; /* a /* b */ c */ SELECT \"--\";"), "SELECT $$ -- in $$;   SELECT \"--\";");
        assert_eq!(s("SELECT E'\\'--'; -- gone"), "SELECT E'\\'--'; ");
    }

    #[test]
    fn a_migration_is_one_transaction() {
        use super::migration_body as m;
        assert_eq!(m("CREATE TABLE t (x int);").unwrap(), "CREATE TABLE t (x int);");
        assert_eq!(m("BEGIN;\nCREATE TABLE t (x int);\nCOMMIT;\n").unwrap(), "CREATE TABLE t (x int);\n");
        for bad in ["CREATE TABLE t (x int);\nCOMMIT;\nCREATE TABLE u (x int);", "SELECT 1; ROLLBACK; SELECT 2;", "END; SELECT 1;", "SELECT 1; START TRANSACTION; SELECT 2;"] {
            assert!(m(bad).is_err(), "{bad}");
        }
        assert!(m("SAVEPOINT a; SELECT 1; ROLLBACK TO a;").is_ok());
        assert!(m("CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; END; SELECT 2;").is_ok());
        assert!(m("SELECT 'COMMIT; ROLLBACK;';").is_ok());
        assert!(m("DO $$ BEGIN COMMIT; END $$;").is_ok(), "a COMMIT inside a body is the body's");
    }

    #[test]
    fn superuser_input_refuses_nul_and_meta_commands() {
        assert!(super::refuse_su_input(Some(b"SELECT 1;")).is_ok());
        assert!(super::refuse_su_input(Some(b"SELECT 'a\0b';")).unwrap_err().contains("NUL"));
        assert!(super::refuse_su_input(Some(b"SELECT 1;\n\\! id")).unwrap_err().contains("line 2"));
        assert!(super::refuse_string_settings("ALTER DATABASE X SET STANDARD_CONFORMING_STRINGS = OFF;").is_err());
        assert!(super::refuse_string_settings("ALTER ROLE X SET BACKSLASH_QUOTE = ON;").is_err());
        assert!(super::refuse_string_settings("CREATE TABLE T (X INT);").is_ok());
        assert!(super::revoke_string_runners_sql().contains("'query_to_xml', 'query_to_xmlschema'"));
    }

    #[test]
    fn backslashes_inside_literals_names_and_comments_are_sql() {
        for ok in [
            "SELECT 'C:\\temp', '\\d+';",
            "SELECT E'it\\'s \\n', E'\\\\';",
            "SELECT \"we\\ird\" FROM t;",
            "-- a comment with \\! in it\nSELECT 1;",
            "/* outer /* \\o nested */ still */ SELECT 1;",
            "CREATE FUNCTION f() RETURNS text LANGUAGE sql AS $$ SELECT '\\!' $$;",
            "DO $k2$ BEGIN RAISE NOTICE '\\o'; END $k2$;",
            "SELECT $1::text;",
            "SELECT 'it''s', 'a''\\';",
        ] {
            assert_eq!(at(ok), None, "{ok}");
        }
        // A standard string ends at its quote: a backslash after it counts.
        assert_eq!(at("SELECT 'x\\'; \\! id"), Some((1, "\\!".into())));
        // E'…' only right after a lone E: `ce'…'` is a name then a string.
        assert_eq!(at("SELECT ce'x\\' \\q"), Some((1, "\\q".into())));
    }
}
