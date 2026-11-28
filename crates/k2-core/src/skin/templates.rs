use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::{
    blank_to_none, create_grant, grant_kind, now_secs, principal_id_exists, role_by_id_or_name,
    with_conn, SkinGrant, SkinGrantWrite,
};

// ── Access templates ─────────────────────────────────────────────────
// A line is kind + optional role. Apply copies that into real grants
// with the target (and scope) supplied on the POST. Later edits of the
// template do not rewrite grants already written.

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccessTemplateLine {
    pub id: String,
    pub template_id: String,
    pub kind: String,
    pub role_id: Option<String>,
    pub position: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccessTemplate {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub lines: Vec<AccessTemplateLine>,
}

/// One apply binding. `role` is rejected for mailbox, database, and cli.
/// App role comes from the template line, not this field.
#[derive(Debug, Clone)]
pub struct TemplateApplyLine {
    pub line_id: String,
    pub target_id: String,
    pub scope: Option<String>,
    pub role: Option<String>,
}

fn normalize_template_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("missing template name".to_string());
    }
    Ok(name.to_string())
}

fn map_template_line(r: &rusqlite::Row<'_>) -> rusqlite::Result<AccessTemplateLine> {
    let role_id: Option<String> = r.get(3)?;
    Ok(AccessTemplateLine {
        id: r.get(0)?,
        template_id: r.get(1)?,
        kind: r.get(2)?,
        role_id: blank_to_none(role_id),
        position: r.get(4)?,
    })
}

fn template_lines(conn: &Connection, template_id: &str) -> Result<Vec<AccessTemplateLine>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, template_id, kind, role_id, position
             FROM access_template_lines
             WHERE template_id = ?1
             ORDER BY position, id",
        )
        .map_err(|e| format!("skin template lines: {e}"))?;
    let rows = stmt
        .query_map(params![template_id], map_template_line)
        .map_err(|e| format!("skin template lines: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("skin template line: {e}"))?);
    }
    Ok(out)
}

fn template_by_id(conn: &Connection, id: &str) -> Result<Option<AccessTemplate>, String> {
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT id, name, created_at FROM access_templates WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| format!("skin template lookup: {e}"))?;
    let Some((id, name, created_at)) = row else {
        return Ok(None);
    };
    let lines = template_lines(conn, &id)?;
    Ok(Some(AccessTemplate {
        id,
        name,
        created_at,
        lines,
    }))
}

fn unique_template_err(name: &str, e: rusqlite::Error) -> String {
    let s = e.to_string();
    if s.contains("UNIQUE") {
        format!("template '{name}' already exists")
    } else {
        format!("skin template insert: {e}")
    }
}

pub fn list_access_templates() -> Result<Vec<AccessTemplate>, String> {
    with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT id, name, created_at FROM access_templates ORDER BY name COLLATE NOCASE",
            )
            .map_err(|e| format!("skin template list: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| format!("skin template list: {e}"))?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row.map_err(|e| format!("skin template row: {e}"))?);
        }
        drop(stmt);
        let mut out = Vec::new();
        for (id, name, created_at) in ids {
            out.push(AccessTemplate {
                lines: template_lines(conn, &id)?,
                id,
                name,
                created_at,
            });
        }
        Ok(out)
    })
}

pub fn create_access_template(name: &str) -> Result<AccessTemplate, String> {
    let name = normalize_template_name(name)?;
    let id = uuid::Uuid::new_v4().to_string();
    let created_at = now_secs().to_string();
    with_conn(|conn| {
        conn.execute(
            "INSERT INTO access_templates (id, name, created_at) VALUES (?1, ?2, ?3)",
            params![id, name, created_at],
        )
        .map_err(|e| unique_template_err(&name, e))?;
        Ok(AccessTemplate {
            id,
            name,
            created_at,
            lines: Vec::new(),
        })
    })
}

pub fn update_access_template(id: &str, name: &str) -> Result<AccessTemplate, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("missing template id".to_string());
    }
    let name = normalize_template_name(name)?;
    with_conn(|conn| {
        let n = conn
            .execute(
                "UPDATE access_templates SET name = ?1 WHERE id = ?2",
                params![name, id],
            )
            .map_err(|e| unique_template_err(&name, e))?;
        if n == 0 {
            return Err("unknown template".to_string());
        }
        template_by_id(conn, id)?.ok_or_else(|| "unknown template".to_string())
    })
}

pub fn delete_access_template(id: &str) -> Result<bool, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("missing template id".to_string());
    }
    with_conn(|conn| {
        conn.execute(
            "DELETE FROM access_template_lines WHERE template_id = ?1",
            params![id],
        )
        .map_err(|e| format!("skin template lines delete: {e}"))?;
        let n = conn
            .execute("DELETE FROM access_templates WHERE id = ?1", params![id])
            .map_err(|e| format!("skin template delete: {e}"))?;
        Ok(n > 0)
    })
}

fn resolve_line_role(
    conn: &Connection,
    kind: &str,
    role: Option<&str>,
) -> Result<Option<String>, String> {
    let role = role.map(str::trim).filter(|s| !s.is_empty());
    if kind == "app" {
        let Some(token) = role else {
            return Err("kind=app requires roleId".to_string());
        };
        let Some(found) = role_by_id_or_name(conn, token)? else {
            return Err(format!("unknown skin role '{token}'"));
        };
        Ok(Some(found.id))
    } else if role.is_some() {
        Err("roleId is only set for kind=app".to_string())
    } else {
        Ok(None)
    }
}

pub fn create_template_line(
    template_id: &str,
    kind: &str,
    role: Option<&str>,
) -> Result<AccessTemplateLine, String> {
    let template_id = template_id.trim();
    if template_id.is_empty() {
        return Err("missing template id".to_string());
    }
    let kind = grant_kind(kind)?;
    with_conn(|conn| {
        if template_by_id(conn, template_id)?.is_none() {
            return Err("unknown template".to_string());
        }
        let role_id = resolve_line_role(conn, &kind, role)?;
        let position: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(position), -1) + 1 FROM access_template_lines WHERE template_id = ?1",
                params![template_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("skin template line position: {e}"))?;
        let id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO access_template_lines (id, template_id, kind, role_id, position)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, template_id, kind, role_id, position],
        )
        .map_err(|e| format!("skin template line insert: {e}"))?;
        Ok(AccessTemplateLine {
            id,
            template_id: template_id.to_string(),
            kind,
            role_id,
            position,
        })
    })
}

pub fn update_template_line(
    id: &str,
    kind: &str,
    role: Option<&str>,
) -> Result<AccessTemplateLine, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("missing template line id".to_string());
    }
    let kind = grant_kind(kind)?;
    with_conn(|conn| {
        let existing: Option<String> = conn
            .query_row(
                "SELECT template_id FROM access_template_lines WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("skin template line lookup: {e}"))?;
        let Some(template_id) = existing else {
            return Err("unknown template line".to_string());
        };
        let role_id = resolve_line_role(conn, &kind, role)?;
        conn.execute(
            "UPDATE access_template_lines SET kind = ?1, role_id = ?2 WHERE id = ?3",
            params![kind, role_id, id],
        )
        .map_err(|e| format!("skin template line update: {e}"))?;
        let position: i64 = conn
            .query_row(
                "SELECT position FROM access_template_lines WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .map_err(|e| format!("skin template line lookup: {e}"))?;
        Ok(AccessTemplateLine {
            id: id.to_string(),
            template_id,
            kind,
            role_id,
            position,
        })
    })
}

pub fn delete_template_line(id: &str) -> Result<bool, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("missing template line id".to_string());
    }
    with_conn(|conn| {
        let n = conn
            .execute(
                "DELETE FROM access_template_lines WHERE id = ?1",
                params![id],
            )
            .map_err(|e| format!("skin template line delete: {e}"))?;
        Ok(n > 0)
    })
}

/// Insert grants for the person's id. Does not update those rows when
/// the template changes later. Mailbox, database, and cli require scope
/// and reject a role. App uses the line's role_id.
pub fn apply_access_template(
    principal_id: &str,
    template_id: &str,
    lines: &[TemplateApplyLine],
) -> Result<Vec<SkinGrant>, String> {
    let principal_id = principal_id.trim();
    if principal_id.is_empty() {
        return Err("missing subject id".to_string());
    }
    let template_id = template_id.trim();
    if template_id.is_empty() {
        return Err("missing template id".to_string());
    }
    if lines.is_empty() {
        return Err("missing lines".to_string());
    }
    let planned = with_conn(|conn| {
        if !principal_id_exists(conn, principal_id)? {
            return Err(format!("unknown principal id '{principal_id}'"));
        }
        let Some(template) = template_by_id(conn, template_id)? else {
            return Err("unknown template".to_string());
        };
        let mut writes = Vec::new();
        for binding in lines {
            let line_id = binding.line_id.trim();
            let Some(line) = template.lines.iter().find(|l| l.id == line_id) else {
                return Err(format!("unknown template line '{line_id}'"));
            };
            let target_id = binding.target_id.trim();
            if target_id.is_empty() {
                return Err("missing target id".to_string());
            }
            let scope = binding
                .scope
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let binding_role = binding
                .role
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if line.kind != "app" {
                if binding_role.is_some() || line.role_id.is_some() {
                    return Err("roleId is only set for kind=app".to_string());
                }
                if scope.is_none() {
                    return Err(format!("kind={} requires scope", line.kind));
                }
                writes.push(SkinGrantWrite {
                    subject_kind: "principal".to_string(),
                    subject_id: principal_id.to_string(),
                    kind: line.kind.clone(),
                    target_id: target_id.to_string(),
                    role: None,
                    scope,
                    created_by: None,
                });
            } else {
                let Some(role_id) = line.role_id.clone() else {
                    return Err("kind=app requires roleId".to_string());
                };
                writes.push(SkinGrantWrite {
                    subject_kind: "principal".to_string(),
                    subject_id: principal_id.to_string(),
                    kind: "app".to_string(),
                    target_id: target_id.to_string(),
                    role: Some(role_id),
                    scope: None,
                    created_by: None,
                });
            }
        }
        Ok(writes)
    })?;
    let mut out = Vec::new();
    for write in &planned {
        out.push(create_grant(write)?);
    }
    Ok(out)
}
