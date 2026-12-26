use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

use super::{open, state_path};
use crate::error::CoreError;
use crate::host_credentials::secure_storage_label;
use crate::jira::{
    jira_site_host, AtlassianAccount, AtlassianAuthKind, JiraAttachment, JiraAuthMethod, JiraBoard,
    JiraBoardColumn, JiraCapabilities, JiraComment, JiraConnection, JiraIssueDetail,
    JiraIssueDraft, JiraIssueUpdateInput, JiraKind, JiraOutboxItem, JiraOutboxOp, JiraOutboxStatus,
    JiraProject, JiraRemoteLink, JiraSprint, JiraStatusCategory, JiraSyncState, RepoJiraBinding,
};
use crate::sqlite::{failure, unix_now};

const COLUMNS: &str = "id, kind, auth_method, account_id, cloud_id, site, email, display_name, projects, enabled, last_synced_at, sync_error, capabilities_json, created_at";

type StoredConnection = (String, String, String, String, JiraConnection);

fn sql(dir: &Path) -> impl FnOnce(rusqlite::Error) -> CoreError + '_ {
    move |error| failure(&state_path(dir), error)
}

fn read_connection_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredConnection> {
    let site: String = row.get(5)?;
    let kind: String = row.get(1)?;
    let auth_method: String = row.get(2)?;
    let projects: String = row.get(8)?;
    let enabled: i64 = row.get(9)?;
    let capabilities_json: String = row.get(12)?;
    let connection = JiraConnection {
        id: row.get(0)?,
        kind: JiraKind::Cloud,
        auth_method: JiraAuthMethod::ApiToken,
        account_id: row.get(3)?,
        cloud_id: row.get(4)?,
        host: jira_site_host(&site),
        site,
        email: row.get(6)?,
        display_name: row.get(7)?,
        projects: Vec::new(),
        enabled: enabled != 0,
        last_synced_at: row.get(10)?,
        sync_error: row.get(11)?,
        capabilities: JiraCapabilities::default(),
        created_at: row.get(13)?,
    };
    Ok((kind, auth_method, projects, capabilities_json, connection))
}

fn decode_capabilities(json: &str, auth_method: JiraAuthMethod) -> JiraCapabilities {
    let trimmed = json.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return JiraCapabilities::for_auth_method(auth_method);
    }
    serde_json::from_str(trimmed).unwrap_or_else(|_| JiraCapabilities::for_auth_method(auth_method))
}

fn decode_connection(
    dir: &Path,
    (kind, auth_method, projects, capabilities_json, mut connection): StoredConnection,
) -> Result<JiraConnection, CoreError> {
    let broken = |detail: String| failure(&state_path(dir), detail);
    connection.kind = JiraKind::parse(&kind).ok_or_else(|| {
        broken(format!(
            "jira connection {} has an unknown kind `{kind}`",
            connection.id
        ))
    })?;
    connection.auth_method = JiraAuthMethod::parse(&auth_method).ok_or_else(|| {
        broken(format!(
            "jira connection {} has an unknown auth method `{auth_method}`",
            connection.id
        ))
    })?;
    connection.projects = serde_json::from_str(&projects).map_err(|error| {
        broken(format!(
            "jira connection {} has unreadable projects: {error}",
            connection.id
        ))
    })?;
    connection.capabilities = decode_capabilities(&capabilities_json, connection.auth_method);
    Ok(connection)
}

fn encode_json<T: serde::Serialize + ?Sized>(dir: &Path, value: &T) -> Result<String, CoreError> {
    serde_json::to_string(value).map_err(|error| failure(&state_path(dir), error))
}

fn fresh_id(conn: &Connection, kind: JiraKind) -> rusqlite::Result<String> {
    let mut stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    loop {
        let id = format!("jira-{}-{stamp:x}", kind.as_str());
        let taken: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM jira_connections WHERE id = ?1)",
            [&id],
            |row| row.get(0),
        )?;
        if !taken {
            return Ok(id);
        }
        stamp += 1;
    }
}

fn fresh_outbox_id(conn: &Connection) -> rusqlite::Result<String> {
    let mut stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    loop {
        let id = format!("outbox-{stamp:x}");
        let taken: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM jira_outbox WHERE id = ?1)",
            [&id],
            |row| row.get(0),
        )?;
        if !taken {
            return Ok(id);
        }
        stamp += 1;
    }
}

pub fn jira_connections_list(dir: &Path) -> Result<Vec<JiraConnection>, CoreError> {
    let conn = open(dir)?;
    let rows = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM jira_connections ORDER BY seq"
        ))
        .and_then(|mut statement| {
            statement
                .query_map([], read_connection_row)?
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(sql(dir))?;
    rows.into_iter()
        .map(|row| decode_connection(dir, row))
        .collect()
}

pub fn jira_connection_add(
    dir: &Path,
    kind: JiraKind,
    site: &str,
    email: Option<&str>,
    display_name: &str,
    projects: &[JiraProject],
) -> Result<JiraConnection, CoreError> {
    let auth_method = match kind {
        JiraKind::Cloud => JiraAuthMethod::ApiToken,
        JiraKind::DataCenter => JiraAuthMethod::Pat,
    };
    let capabilities = JiraCapabilities::for_auth_method(auth_method);
    let conn = open(dir)?;
    let id = fresh_id(&conn, kind).map_err(sql(dir))?;
    let created_at = unix_now();
    conn.execute(
        "INSERT INTO jira_connections (id, kind, auth_method, account_id, cloud_id, site, email, display_name, projects, enabled, last_synced_at, sync_error, capabilities_json, created_at)
         VALUES (?1, ?2, ?3, NULL, NULL, ?4, ?5, ?6, ?7, 1, NULL, NULL, ?8, ?9)",
        params![
            id,
            kind.as_str(),
            auth_method.as_str(),
            site,
            email,
            display_name,
            encode_json(dir, projects)?,
            encode_json(dir, &capabilities)?,
            created_at
        ],
    )
    .map_err(sql(dir))?;
    Ok(JiraConnection {
        id,
        kind,
        auth_method,
        account_id: None,
        cloud_id: None,
        host: jira_site_host(site),
        site: site.to_owned(),
        email: email.map(str::to_owned),
        display_name: display_name.to_owned(),
        projects: projects.to_vec(),
        enabled: true,
        last_synced_at: None,
        sync_error: None,
        capabilities,
        created_at,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn jira_connection_upsert_oauth(
    dir: &Path,
    kind: JiraKind,
    auth_method: JiraAuthMethod,
    account_id: &str,
    cloud_id: Option<&str>,
    site: &str,
    email: Option<&str>,
    display_name: &str,
    projects: &[JiraProject],
    enabled: bool,
) -> Result<JiraConnection, CoreError> {
    let conn = open(dir)?;
    let capabilities = JiraCapabilities::for_auth_method(auth_method);
    let capabilities_json = encode_json(dir, &capabilities)?;
    let existing: Option<String> = conn
        .query_row(
            "SELECT id FROM jira_connections WHERE account_id = ?1 AND site = ?2 AND COALESCE(cloud_id, '') = COALESCE(?3, '')",
            params![account_id, site, cloud_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql(dir))?;
    let projects_json = encode_json(dir, projects)?;
    let id = if let Some(existing_id) = existing {
        conn.execute(
            "UPDATE jira_connections SET display_name = ?2, email = ?3, projects = ?4, enabled = ?5, auth_method = ?6, capabilities_json = ?7 WHERE id = ?1",
            params![
                existing_id,
                display_name,
                email,
                projects_json,
                i64::from(enabled),
                auth_method.as_str(),
                capabilities_json
            ],
        )
        .map_err(sql(dir))?;
        existing_id
    } else {
        let new_id = fresh_id(&conn, kind).map_err(sql(dir))?;
        let created_at = unix_now();
        conn.execute(
            "INSERT INTO jira_connections (id, kind, auth_method, account_id, cloud_id, site, email, display_name, projects, enabled, last_synced_at, sync_error, capabilities_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, NULL, ?11, ?12)",
            params![
                new_id,
                kind.as_str(),
                auth_method.as_str(),
                account_id,
                cloud_id,
                site,
                email,
                display_name,
                projects_json,
                i64::from(enabled),
                capabilities_json,
                created_at
            ],
        )
        .map_err(sql(dir))?;
        new_id
    };
    let row = conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM jira_connections WHERE id = ?1"),
            [&id],
            read_connection_row,
        )
        .map_err(sql(dir))?;
    decode_connection(dir, row)
}

pub fn jira_connection_update(
    dir: &Path,
    id: &str,
    display_name: &str,
    projects: &[JiraProject],
) -> Result<(), CoreError> {
    let changed = open(dir)?
        .execute(
            "UPDATE jira_connections SET display_name = ?2, projects = ?3 WHERE id = ?1",
            params![id, display_name, encode_json(dir, projects)?],
        )
        .map_err(sql(dir))?;
    missing_unless_changed(changed, id)
}

pub fn jira_connection_set_enabled(dir: &Path, id: &str, enabled: bool) -> Result<(), CoreError> {
    let changed = open(dir)?
        .execute(
            "UPDATE jira_connections SET enabled = ?2 WHERE id = ?1",
            params![id, i64::from(enabled)],
        )
        .map_err(sql(dir))?;
    missing_unless_changed(changed, id)
}

pub fn jira_connection_set_sync_status(
    dir: &Path,
    id: &str,
    last_synced_at: Option<i64>,
    sync_error: Option<&str>,
) -> Result<(), CoreError> {
    let changed = open(dir)?
        .execute(
            "UPDATE jira_connections SET last_synced_at = COALESCE(?2, last_synced_at), sync_error = ?3 WHERE id = ?1",
            params![id, last_synced_at, sync_error],
        )
        .map_err(sql(dir))?;
    missing_unless_changed(changed, id)
}

pub fn jira_connection_remove(dir: &Path, id: &str) -> Result<(), CoreError> {
    let changed = open(dir)?
        .execute("DELETE FROM jira_connections WHERE id = ?1", [id])
        .map_err(sql(dir))?;
    missing_unless_changed(changed, id)
}

fn missing_unless_changed(changed: usize, id: &str) -> Result<(), CoreError> {
    if changed == 0 {
        return Err(CoreError::invalid_request(format!(
            "there is no Jira connection `{id}`"
        )));
    }
    Ok(())
}

// --- Atlassian Accounts ---

pub fn atlassian_accounts_list(dir: &Path) -> Result<Vec<AtlassianAccount>, CoreError> {
    let conn = open(dir)?;
    let storage = secure_storage_label().to_owned();
    let mut stmt = conn
        .prepare(
            "SELECT id, account_id, display_name, email, avatar_url, auth_kind, client_id, exchange_url, callback_port, scopes, created_at, updated_at
             FROM atlassian_accounts ORDER BY created_at",
        )
        .map_err(sql(dir))?;
    let rows = stmt
        .query_map([], |row| {
            let auth_kind_str: String = row.get(5)?;
            let port: i64 = row.get(8)?;
            Ok((
                auth_kind_str,
                AtlassianAccount {
                    id: row.get(0)?,
                    account_id: row.get(1)?,
                    display_name: row.get(2)?,
                    email: row.get(3)?,
                    avatar_url: row.get(4)?,
                    auth_kind: AtlassianAuthKind::Hosted,
                    client_id: row.get(6)?,
                    exchange_url: row.get(7)?,
                    callback_port: u16::try_from(port).unwrap_or(0),
                    scopes: row.get(9)?,
                    storage_label: storage.clone(),
                    created_at: row.get(10)?,
                    updated_at: row.get(11)?,
                },
            ))
        })
        .map_err(sql(dir))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(sql(dir))?;
    rows.into_iter()
        .map(|(auth_kind_str, mut account)| {
            account.auth_kind = AtlassianAuthKind::parse(&auth_kind_str).ok_or_else(|| {
                failure(
                    &state_path(dir),
                    format!(
                        "atlassian account {} has unknown auth_kind `{auth_kind_str}`",
                        account.id
                    ),
                )
            })?;
            Ok(account)
        })
        .collect()
}

pub fn atlassian_account_get(dir: &Path, id: &str) -> Result<Option<AtlassianAccount>, CoreError> {
    Ok(atlassian_accounts_list(dir)?
        .into_iter()
        .find(|account| account.id == id))
}

#[allow(clippy::too_many_arguments)]
pub fn atlassian_account_upsert(
    dir: &Path,
    account_id: &str,
    display_name: &str,
    email: Option<&str>,
    avatar_url: Option<&str>,
    auth_kind: AtlassianAuthKind,
    client_id: &str,
    exchange_url: Option<&str>,
    callback_port: u16,
    scopes: &str,
) -> Result<AtlassianAccount, CoreError> {
    let conn = open(dir)?;
    let now = unix_now();
    let id = format!("atlassian-{account_id}");
    conn.execute(
        "INSERT INTO atlassian_accounts (id, account_id, display_name, email, avatar_url, auth_kind, client_id, exchange_url, callback_port, scopes, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)
         ON CONFLICT (id) DO UPDATE SET
           display_name = excluded.display_name,
           email = excluded.email,
           avatar_url = excluded.avatar_url,
           auth_kind = excluded.auth_kind,
           client_id = excluded.client_id,
           exchange_url = excluded.exchange_url,
           callback_port = excluded.callback_port,
           scopes = excluded.scopes,
           updated_at = excluded.updated_at",
        params![
            id,
            account_id,
            display_name,
            email,
            avatar_url,
            auth_kind.as_str(),
            client_id,
            exchange_url,
            i64::from(callback_port),
            scopes,
            now
        ],
    )
    .map_err(sql(dir))?;
    atlassian_account_get(dir, &id)?.ok_or_else(|| {
        failure(
            &state_path(dir),
            format!("atlassian account `{id}` missing after upsert"),
        )
    })
}

pub fn atlassian_account_remove(dir: &Path, id: &str) -> Result<(), CoreError> {
    let changed = open(dir)?
        .execute("DELETE FROM atlassian_accounts WHERE id = ?1", [id])
        .map_err(sql(dir))?;
    if changed == 0 {
        return Err(CoreError::invalid_request(format!(
            "there is no Atlassian account `{id}`"
        )));
    }
    Ok(())
}

// --- Repo Jira Bindings ---

type RepoJiraBindingRow = (
    String,
    String,
    String,
    Option<i64>,
    String,
    Option<String>,
    i64,
);

pub fn repo_jira_binding_get(
    dir: &Path,
    repo_path: &str,
) -> Result<Option<RepoJiraBinding>, CoreError> {
    let conn = open(dir)?;
    let row: Option<RepoJiraBindingRow> = conn
        .query_row(
            "SELECT repo_path, connection_id, project_keys, default_board_id, branch_template, auto_transition_on_branch, updated_at
             FROM repo_jira_bindings WHERE repo_path = ?1",
            [repo_path],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()
        .map_err(sql(dir))?;
    row.map(
        |(
            repo_path,
            connection_id,
            project_keys,
            default_board_id,
            branch_template,
            auto_transition_on_branch,
            updated_at,
        )| {
            let keys: Vec<String> = serde_json::from_str(&project_keys).map_err(|error| {
                failure(
                    &state_path(dir),
                    format!("repo jira binding project_keys unreadable: {error}"),
                )
            })?;
            Ok(RepoJiraBinding {
                repo_path,
                connection_id,
                project_keys: keys,
                default_board_id,
                branch_template,
                auto_transition_on_branch,
                updated_at,
            })
        },
    )
    .transpose()
}

pub fn repo_jira_bindings_list(dir: &Path) -> Result<Vec<RepoJiraBinding>, CoreError> {
    let conn = open(dir)?;
    let mut stmt = conn
        .prepare(
            "SELECT repo_path, connection_id, project_keys, default_board_id, branch_template, auto_transition_on_branch, updated_at
             FROM repo_jira_bindings ORDER BY repo_path",
        )
        .map_err(sql(dir))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })
        .map_err(sql(dir))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(sql(dir))?;
    rows.into_iter()
        .map(
            |(
                repo_path,
                connection_id,
                project_keys,
                default_board_id,
                branch_template,
                auto_transition_on_branch,
                updated_at,
            )| {
                let keys: Vec<String> = serde_json::from_str(&project_keys).map_err(|error| {
                    failure(
                        &state_path(dir),
                        format!("repo jira binding project_keys unreadable: {error}"),
                    )
                })?;
                Ok(RepoJiraBinding {
                    repo_path,
                    connection_id,
                    project_keys: keys,
                    default_board_id,
                    branch_template,
                    auto_transition_on_branch,
                    updated_at,
                })
            },
        )
        .collect()
}

pub fn repo_jira_binding_set(
    dir: &Path,
    repo_path: &str,
    connection_id: &str,
    project_keys: &[String],
    default_board_id: Option<i64>,
    branch_template: &str,
    auto_transition_on_branch: Option<&str>,
) -> Result<RepoJiraBinding, CoreError> {
    let conn = open(dir)?;
    let now = unix_now();
    let template = if branch_template.trim().is_empty() {
        "{key}-{slug}"
    } else {
        branch_template.trim()
    };
    let auto_tr = auto_transition_on_branch
        .map(str::trim)
        .filter(|value| !value.is_empty());
    conn.execute(
        "INSERT INTO repo_jira_bindings (repo_path, connection_id, project_keys, default_board_id, branch_template, auto_transition_on_branch, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (repo_path) DO UPDATE SET
           connection_id = excluded.connection_id,
           project_keys = excluded.project_keys,
           default_board_id = excluded.default_board_id,
           branch_template = excluded.branch_template,
           auto_transition_on_branch = excluded.auto_transition_on_branch,
           updated_at = excluded.updated_at",
        params![
            repo_path,
            connection_id,
            encode_json(dir, project_keys)?,
            default_board_id,
            template,
            auto_tr,
            now
        ],
    )
    .map_err(sql(dir))?;
    Ok(RepoJiraBinding {
        repo_path: repo_path.to_owned(),
        connection_id: connection_id.to_owned(),
        project_keys: project_keys.to_vec(),
        default_board_id,
        branch_template: template.to_owned(),
        auto_transition_on_branch: auto_tr.map(str::to_owned),
        updated_at: now,
    })
}

pub fn repo_jira_binding_remove(dir: &Path, repo_path: &str) -> Result<(), CoreError> {
    open(dir)?
        .execute(
            "DELETE FROM repo_jira_bindings WHERE repo_path = ?1",
            [repo_path],
        )
        .map(drop)
        .map_err(sql(dir))
}

// --- Boards & Sprints Cache ---

pub fn jira_boards_replace(
    dir: &Path,
    connection_id: &str,
    boards: &[JiraBoard],
) -> Result<(), CoreError> {
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
    tx.execute(
        "DELETE FROM jira_boards WHERE connection_id = ?1",
        [connection_id],
    )
    .map_err(sql(dir))?;
    for board in boards {
        let cols_json = encode_json(dir, &board.columns)?;
        tx.execute(
            "INSERT INTO jira_boards (connection_id, board_id, name, board_type, project_key, columns_json, synced_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                connection_id,
                board.board_id,
                board.name,
                board.board_type,
                board.project_key,
                cols_json,
                board.synced_at
            ],
        )
        .map_err(sql(dir))?;
    }
    tx.commit().map_err(sql(dir))
}

pub fn jira_board_update_columns(
    dir: &Path,
    connection_id: &str,
    board_id: i64,
    columns: &[JiraBoardColumn],
) -> Result<(), CoreError> {
    let cols_json = encode_json(dir, columns)?;
    open(dir)?
        .execute(
            "UPDATE jira_boards SET columns_json = ?3, synced_at = ?4 WHERE connection_id = ?1 AND board_id = ?2",
            params![connection_id, board_id, cols_json, unix_now()],
        )
        .map(drop)
        .map_err(sql(dir))
}

pub fn jira_boards_list(dir: &Path, connection_id: &str) -> Result<Vec<JiraBoard>, CoreError> {
    let conn = open(dir)?;
    let mut stmt = conn
        .prepare(
            "SELECT connection_id, board_id, name, board_type, project_key, columns_json, synced_at
             FROM jira_boards WHERE connection_id = ?1 ORDER BY name COLLATE NOCASE",
        )
        .map_err(sql(dir))?;
    let rows = stmt
        .query_map([connection_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })
        .map_err(sql(dir))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(sql(dir))?;
    rows.into_iter()
        .map(
            |(connection_id, board_id, name, board_type, project_key, columns_json, synced_at)| {
                let columns: Vec<JiraBoardColumn> =
                    serde_json::from_str(&columns_json).unwrap_or_default();
                Ok(JiraBoard {
                    connection_id,
                    board_id,
                    name,
                    board_type,
                    project_key,
                    columns,
                    synced_at,
                })
            },
        )
        .collect()
}

pub fn jira_sprints_replace(
    dir: &Path,
    connection_id: &str,
    board_id: i64,
    sprints: &[JiraSprint],
) -> Result<(), CoreError> {
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
    tx.execute(
        "DELETE FROM jira_sprints WHERE connection_id = ?1 AND board_id = ?2",
        params![connection_id, board_id],
    )
    .map_err(sql(dir))?;
    for sprint in sprints {
        tx.execute(
            "INSERT INTO jira_sprints (connection_id, sprint_id, board_id, name, state, start_date, end_date, synced_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                connection_id,
                sprint.sprint_id,
                board_id,
                sprint.name,
                sprint.state,
                sprint.start_date,
                sprint.end_date,
                sprint.synced_at
            ],
        )
        .map_err(sql(dir))?;
    }
    tx.commit().map_err(sql(dir))
}

pub fn jira_sprints_list(
    dir: &Path,
    connection_id: &str,
    board_id: i64,
) -> Result<Vec<JiraSprint>, CoreError> {
    let conn = open(dir)?;
    let mut stmt = conn
        .prepare(
            "SELECT connection_id, sprint_id, board_id, name, state, start_date, end_date, synced_at
             FROM jira_sprints WHERE connection_id = ?1 AND board_id = ?2
             ORDER BY CASE state WHEN 'active' THEN 0 WHEN 'future' THEN 1 ELSE 2 END, sprint_id DESC",
        )
        .map_err(sql(dir))?;
    let rows = stmt
        .query_map(params![connection_id, board_id], |row| {
            Ok(JiraSprint {
                connection_id: row.get(0)?,
                sprint_id: row.get(1)?,
                board_id: row.get(2)?,
                name: row.get(3)?,
                state: row.get(4)?,
                start_date: row.get(5)?,
                end_date: row.get(6)?,
                synced_at: row.get(7)?,
            })
        })
        .map_err(sql(dir))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(sql(dir))?;
    Ok(rows)
}

// --- Issues Cache ---

fn read_issue_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String, JiraIssueDetail)> {
    let category_str: String = row.get(8)?;
    let labels_json: String = row.get(16)?;
    let detail = JiraIssueDetail {
        connection_id: row.get(0)?,
        key: row.get(1)?,
        issue_id: row.get(2)?,
        summary: row.get(3)?,
        description_adf: row.get(4)?,
        description_text: row.get(5)?,
        status_id: row.get(6)?,
        status: row.get(7)?,
        status_category: JiraStatusCategory::ToDo,
        issue_type: row.get(9)?,
        priority: row.get(10)?,
        project: row.get(11)?,
        assignee_id: row.get(12)?,
        assignee: row.get(13)?,
        reporter_name: row.get(21)?,
        reporter_avatar: row.get(22)?,
        created_at: row.get(23)?,
        updated_at_remote: row.get(24)?,
        sprint_id: row.get(14)?,
        board_id: row.get(15)?,
        labels: Vec::new(),
        parent_key: row.get(17)?,
        parent_summary: row.get(25)?,
        updated_at: row.get(18)?,
        web_url: row.get(19)?,
        synced_at: row.get(20)?,
        attachments: Vec::new(),
        remote_links: Vec::new(),
        capabilities: JiraCapabilities::default(),
    };
    Ok((category_str, labels_json, detail))
}

fn decode_issue(
    (category_str, labels_json, mut detail): (String, String, JiraIssueDetail),
) -> JiraIssueDetail {
    detail.status_category =
        JiraStatusCategory::parse(&category_str).unwrap_or(JiraStatusCategory::ToDo);
    detail.labels = serde_json::from_str(&labels_json).unwrap_or_default();
    detail
}

fn connection_capabilities(conn: &Connection, connection_id: &str) -> JiraCapabilities {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT auth_method, capabilities_json FROM jira_connections WHERE id = ?1",
            [connection_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    match row {
        Some((auth_str, caps_json)) => {
            let method = JiraAuthMethod::parse(&auth_str).unwrap_or_default();
            decode_capabilities(&caps_json, method)
        }
        None => JiraCapabilities::default(),
    }
}

fn read_attachments(
    conn: &Connection,
    connection_id: &str,
    issue_key: &str,
) -> rusqlite::Result<Vec<JiraAttachment>> {
    let mut stmt = conn.prepare(
        "SELECT attachment_id, filename, mime_type, size_bytes, author_name, created_at, content_url, thumbnail_url, downloadable
         FROM jira_attachments WHERE connection_id = ?1 AND issue_key = ?2 ORDER BY filename ASC, attachment_id ASC",
    )?;
    let rows = stmt
        .query_map(params![connection_id, issue_key], |row| {
            let size: i64 = row.get(3)?;
            let downloadable: i64 = row.get(8)?;
            Ok(JiraAttachment {
                id: row.get(0)?,
                filename: row.get(1)?,
                mime_type: row.get(2)?,
                size_bytes: u64::try_from(size).unwrap_or(0),
                author_name: row.get(4)?,
                created_at: row.get(5)?,
                content_url: row.get(6)?,
                thumbnail_url: row.get(7)?,
                downloadable: downloadable != 0,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn read_remote_links(
    conn: &Connection,
    connection_id: &str,
    issue_key: &str,
) -> rusqlite::Result<Vec<JiraRemoteLink>> {
    let mut stmt = conn.prepare(
        "SELECT link_id, title, url, relationship, icon_url, summary
         FROM jira_remote_links WHERE connection_id = ?1 AND issue_key = ?2 ORDER BY title ASC, link_id ASC",
    )?;
    let rows = stmt
        .query_map(params![connection_id, issue_key], |row| {
            Ok(JiraRemoteLink {
                id: row.get(0)?,
                title: row.get(1)?,
                url: row.get(2)?,
                relationship: row.get(3)?,
                icon_url: row.get(4)?,
                summary: row.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn hydrate_issue(
    dir: &Path,
    conn: &Connection,
    mut detail: JiraIssueDetail,
) -> Result<JiraIssueDetail, CoreError> {
    detail.attachments =
        read_attachments(conn, &detail.connection_id, &detail.key).map_err(sql(dir))?;
    detail.remote_links =
        read_remote_links(conn, &detail.connection_id, &detail.key).map_err(sql(dir))?;
    detail.capabilities = connection_capabilities(conn, &detail.connection_id);
    Ok(detail)
}

const ISSUE_COLUMNS: &str = "connection_id, issue_key, issue_id, summary, description_adf, description_text, status_id, status_name, status_category, issue_type, priority, project_key, assignee_id, assignee_name, sprint_id, board_id, labels_json, parent_key, updated_at, web_url, synced_at, reporter_name, reporter_avatar, created_at, updated_at_remote, parent_summary";

pub fn jira_issues_upsert(dir: &Path, issues: &[JiraIssueDetail]) -> Result<(), CoreError> {
    if issues.is_empty() {
        return Ok(());
    }
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
    for issue in issues {
        let labels_json = encode_json(dir, &issue.labels)?;
        tx.execute(
            "INSERT INTO jira_issues (
                connection_id, issue_key, issue_id, summary, description_adf, description_text,
                status_id, status_name, status_category, issue_type, priority, project_key,
                assignee_id, assignee_name, sprint_id, board_id, labels_json, parent_key,
                updated_at, web_url, synced_at, reporter_name, reporter_avatar, created_at,
                updated_at_remote, parent_summary
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26)
             ON CONFLICT (connection_id, issue_key) DO UPDATE SET
                issue_id = CASE WHEN excluded.issue_id != '' THEN excluded.issue_id ELSE jira_issues.issue_id END,
                summary = excluded.summary,
                description_adf = COALESCE(excluded.description_adf, jira_issues.description_adf),
                description_text = CASE WHEN excluded.description_text != '' THEN excluded.description_text ELSE jira_issues.description_text END,
                status_id = CASE WHEN excluded.status_id != '' THEN excluded.status_id ELSE jira_issues.status_id END,
                status_name = excluded.status_name,
                status_category = excluded.status_category,
                issue_type = excluded.issue_type,
                priority = COALESCE(excluded.priority, jira_issues.priority),
                project_key = excluded.project_key,
                assignee_id = excluded.assignee_id,
                assignee_name = excluded.assignee_name,
                sprint_id = COALESCE(excluded.sprint_id, jira_issues.sprint_id),
                board_id = COALESCE(excluded.board_id, jira_issues.board_id),
                labels_json = excluded.labels_json,
                parent_key = COALESCE(excluded.parent_key, jira_issues.parent_key),
                updated_at = excluded.updated_at,
                web_url = excluded.web_url,
                synced_at = excluded.synced_at,
                reporter_name = COALESCE(excluded.reporter_name, jira_issues.reporter_name),
                reporter_avatar = COALESCE(excluded.reporter_avatar, jira_issues.reporter_avatar),
                created_at = COALESCE(excluded.created_at, jira_issues.created_at),
                updated_at_remote = COALESCE(excluded.updated_at_remote, jira_issues.updated_at_remote),
                parent_summary = COALESCE(excluded.parent_summary, jira_issues.parent_summary)",
            params![
                issue.connection_id,
                issue.key,
                issue.issue_id,
                issue.summary,
                issue.description_adf,
                issue.description_text,
                issue.status_id,
                issue.status,
                issue.status_category.as_str(),
                issue.issue_type,
                issue.priority,
                issue.project,
                issue.assignee_id,
                issue.assignee,
                issue.sprint_id,
                issue.board_id,
                labels_json,
                issue.parent_key,
                issue.updated_at,
                issue.web_url,
                issue.synced_at,
                issue.reporter_name,
                issue.reporter_avatar,
                issue.created_at,
                issue.updated_at_remote,
                issue.parent_summary
            ],
        )
        .map_err(sql(dir))?;
        if !issue.attachments.is_empty() {
            tx.execute(
                "DELETE FROM jira_attachments WHERE connection_id = ?1 AND issue_key = ?2",
                params![issue.connection_id, issue.key],
            )
            .map_err(sql(dir))?;
            for attachment in &issue.attachments {
                tx.execute(
                    "INSERT INTO jira_attachments (connection_id, issue_key, attachment_id, filename, mime_type, size_bytes, author_name, created_at, content_url, thumbnail_url, downloadable)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        issue.connection_id,
                        issue.key,
                        attachment.id,
                        attachment.filename,
                        attachment.mime_type,
                        i64::try_from(attachment.size_bytes).unwrap_or(i64::MAX),
                        attachment.author_name,
                        attachment.created_at,
                        attachment.content_url,
                        attachment.thumbnail_url,
                        i64::from(attachment.downloadable)
                    ],
                )
                .map_err(sql(dir))?;
            }
        }
        if !issue.remote_links.is_empty() {
            tx.execute(
                "DELETE FROM jira_remote_links WHERE connection_id = ?1 AND issue_key = ?2",
                params![issue.connection_id, issue.key],
            )
            .map_err(sql(dir))?;
            for link in &issue.remote_links {
                tx.execute(
                    "INSERT INTO jira_remote_links (connection_id, issue_key, link_id, title, url, relationship, icon_url, summary)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        issue.connection_id,
                        issue.key,
                        link.id,
                        link.title,
                        link.url,
                        link.relationship,
                        link.icon_url,
                        link.summary
                    ],
                )
                .map_err(sql(dir))?;
            }
        }
    }
    tx.commit().map_err(sql(dir))
}

pub fn jira_issues_list_for_board(
    dir: &Path,
    connection_id: &str,
    board_id: Option<i64>,
    sprint_id: Option<i64>,
) -> Result<Vec<JiraIssueDetail>, CoreError> {
    let conn = open(dir)?;
    let capabilities = connection_capabilities(&conn, connection_id);
    let rows = match (board_id, sprint_id) {
        (Some(bid), Some(sid)) => conn
            .prepare(&format!(
                "SELECT {ISSUE_COLUMNS} FROM jira_issues WHERE connection_id = ?1 AND board_id = ?2 AND sprint_id = ?3 ORDER BY updated_at DESC"
            ))
            .and_then(|mut s| {
                s.query_map(params![connection_id, bid, sid], read_issue_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(sql(dir))?,
        (Some(bid), None) => conn
            .prepare(&format!(
                "SELECT {ISSUE_COLUMNS} FROM jira_issues WHERE connection_id = ?1 AND board_id = ?2 ORDER BY updated_at DESC"
            ))
            .and_then(|mut s| {
                s.query_map(params![connection_id, bid], read_issue_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(sql(dir))?,
        (None, _) => conn
            .prepare(&format!(
                "SELECT {ISSUE_COLUMNS} FROM jira_issues WHERE connection_id = ?1 ORDER BY updated_at DESC"
            ))
            .and_then(|mut s| {
                s.query_map(params![connection_id], read_issue_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(sql(dir))?,
    };
    Ok(rows
        .into_iter()
        .map(decode_issue)
        .map(|mut detail| {
            detail.capabilities = capabilities;
            detail
        })
        .collect())
}

pub fn jira_issues_search_cached(
    dir: &Path,
    connection_id: &str,
    query: &str,
    project_key: Option<&str>,
    limit: usize,
) -> Result<Vec<JiraIssueDetail>, CoreError> {
    let conn = open(dir)?;
    let capabilities = connection_capabilities(&conn, connection_id);
    let needle = format!("%{}%", query.trim().to_ascii_lowercase());
    let project = project_key
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_uppercase);
    let capped = i64::try_from(limit.clamp(1, 200)).unwrap_or(50);
    let rows = match project {
        Some(project) => conn
            .prepare(&format!(
                "SELECT {ISSUE_COLUMNS} FROM jira_issues
                 WHERE connection_id = ?1 AND UPPER(project_key) = ?2
                   AND (LOWER(issue_key) LIKE ?3 OR LOWER(summary) LIKE ?3 OR LOWER(description_text) LIKE ?3 OR LOWER(labels_json) LIKE ?3)
                 ORDER BY updated_at DESC LIMIT ?4"
            ))
            .and_then(|mut s| {
                s.query_map(params![connection_id, project, needle, capped], read_issue_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(sql(dir))?,
        None => conn
            .prepare(&format!(
                "SELECT {ISSUE_COLUMNS} FROM jira_issues
                 WHERE connection_id = ?1
                   AND (LOWER(issue_key) LIKE ?2 OR LOWER(summary) LIKE ?2 OR LOWER(description_text) LIKE ?2 OR LOWER(labels_json) LIKE ?2)
                 ORDER BY updated_at DESC LIMIT ?3"
            ))
            .and_then(|mut s| {
                s.query_map(params![connection_id, needle, capped], read_issue_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(sql(dir))?,
    };
    Ok(rows
        .into_iter()
        .map(decode_issue)
        .map(|mut detail| {
            detail.capabilities = capabilities;
            detail
        })
        .collect())
}

pub fn jira_issue_get(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
) -> Result<Option<JiraIssueDetail>, CoreError> {
    let conn = open(dir)?;
    let row = conn
        .query_row(
            &format!(
                "SELECT {ISSUE_COLUMNS} FROM jira_issues WHERE connection_id = ?1 AND issue_key = ?2"
            ),
            params![connection_id, issue_key],
            read_issue_row,
        )
        .optional()
        .map_err(sql(dir))?;
    row.map(decode_issue)
        .map(|detail| hydrate_issue(dir, &conn, detail))
        .transpose()
}

pub fn jira_issue_find_any(
    dir: &Path,
    issue_key: &str,
) -> Result<Option<JiraIssueDetail>, CoreError> {
    let conn = open(dir)?;
    let row = conn
        .query_row(
            &format!(
                "SELECT {ISSUE_COLUMNS} FROM jira_issues WHERE issue_key = ?1 ORDER BY synced_at DESC LIMIT 1"
            ),
            [issue_key],
            read_issue_row,
        )
        .optional()
        .map_err(sql(dir))?;
    row.map(decode_issue)
        .map(|detail| hydrate_issue(dir, &conn, detail))
        .transpose()
}

// --- Attachments, Remote Links & Drafts ---

pub fn jira_attachments_replace(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    attachments: &[JiraAttachment],
) -> Result<(), CoreError> {
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
    tx.execute(
        "DELETE FROM jira_attachments WHERE connection_id = ?1 AND issue_key = ?2",
        params![connection_id, issue_key],
    )
    .map_err(sql(dir))?;
    for attachment in attachments {
        tx.execute(
            "INSERT INTO jira_attachments (connection_id, issue_key, attachment_id, filename, mime_type, size_bytes, author_name, created_at, content_url, thumbnail_url, downloadable)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                connection_id,
                issue_key,
                attachment.id,
                attachment.filename,
                attachment.mime_type,
                i64::try_from(attachment.size_bytes).unwrap_or(i64::MAX),
                attachment.author_name,
                attachment.created_at,
                attachment.content_url,
                attachment.thumbnail_url,
                i64::from(attachment.downloadable)
            ],
        )
        .map_err(sql(dir))?;
    }
    tx.commit().map_err(sql(dir))
}

pub fn jira_attachments_list(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
) -> Result<Vec<JiraAttachment>, CoreError> {
    let conn = open(dir)?;
    read_attachments(&conn, connection_id, issue_key).map_err(sql(dir))
}

pub fn jira_remote_links_replace(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    links: &[JiraRemoteLink],
) -> Result<(), CoreError> {
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
    tx.execute(
        "DELETE FROM jira_remote_links WHERE connection_id = ?1 AND issue_key = ?2",
        params![connection_id, issue_key],
    )
    .map_err(sql(dir))?;
    for link in links {
        tx.execute(
            "INSERT INTO jira_remote_links (connection_id, issue_key, link_id, title, url, relationship, icon_url, summary)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                connection_id,
                issue_key,
                link.id,
                link.title,
                link.url,
                link.relationship,
                link.icon_url,
                link.summary
            ],
        )
        .map_err(sql(dir))?;
    }
    tx.commit().map_err(sql(dir))
}

pub fn jira_remote_links_list(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
) -> Result<Vec<JiraRemoteLink>, CoreError> {
    let conn = open(dir)?;
    read_remote_links(&conn, connection_id, issue_key).map_err(sql(dir))
}

pub fn jira_draft_get(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    kind: &str,
) -> Result<Option<JiraIssueDraft>, CoreError> {
    let conn = open(dir)?;
    conn.query_row(
        "SELECT connection_id, issue_key, kind, body_text, payload_json, updated_at
         FROM jira_drafts WHERE connection_id = ?1 AND issue_key = ?2 AND kind = ?3",
        params![connection_id, issue_key, kind],
        |row| {
            Ok(JiraIssueDraft {
                connection_id: row.get(0)?,
                issue_key: row.get(1)?,
                kind: row.get(2)?,
                body_text: row.get(3)?,
                payload_json: row.get(4)?,
                updated_at: row.get(5)?,
            })
        },
    )
    .optional()
    .map_err(sql(dir))
}

pub fn jira_draft_save(dir: &Path, draft: &JiraIssueDraft) -> Result<JiraIssueDraft, CoreError> {
    let updated_at = if draft.updated_at > 0 {
        draft.updated_at
    } else {
        unix_now()
    };
    open(dir)?
        .execute(
            "INSERT INTO jira_drafts (connection_id, issue_key, kind, body_text, payload_json, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (connection_id, issue_key, kind) DO UPDATE SET
               body_text = excluded.body_text,
               payload_json = excluded.payload_json,
               updated_at = excluded.updated_at",
            params![
                draft.connection_id,
                draft.issue_key,
                draft.kind,
                draft.body_text,
                draft.payload_json,
                updated_at
            ],
        )
        .map_err(sql(dir))?;
    Ok(JiraIssueDraft {
        updated_at,
        ..draft.clone()
    })
}

pub fn jira_draft_delete(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    kind: &str,
) -> Result<(), CoreError> {
    open(dir)?
        .execute(
            "DELETE FROM jira_drafts WHERE connection_id = ?1 AND issue_key = ?2 AND kind = ?3",
            params![connection_id, issue_key, kind],
        )
        .map(drop)
        .map_err(sql(dir))
}

// --- Comments Cache ---

pub fn jira_comments_replace(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    comments: &[JiraComment],
) -> Result<(), CoreError> {
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
    tx.execute(
        "DELETE FROM jira_comments WHERE connection_id = ?1 AND issue_key = ?2 AND pending_outbox_id IS NULL",
        params![connection_id, issue_key],
    )
    .map_err(sql(dir))?;
    for comment in comments {
        tx.execute(
            "INSERT INTO jira_comments (connection_id, comment_id, issue_key, author_id, author_name, body_adf, body_text, created_at, updated_at, is_mine, pending_outbox_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT (connection_id, comment_id) DO UPDATE SET
               author_id = excluded.author_id,
               author_name = excluded.author_name,
               body_adf = excluded.body_adf,
               body_text = excluded.body_text,
               updated_at = excluded.updated_at,
               is_mine = excluded.is_mine,
               pending_outbox_id = excluded.pending_outbox_id",
            params![
                connection_id,
                comment.comment_id,
                issue_key,
                comment.author_id,
                comment.author_name,
                comment.body_adf,
                comment.body_text,
                comment.created_at,
                comment.updated_at,
                i64::from(comment.is_mine),
                comment.pending_outbox_id
            ],
        )
        .map_err(sql(dir))?;
    }
    tx.commit().map_err(sql(dir))
}

pub fn jira_comments_list(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
) -> Result<Vec<JiraComment>, CoreError> {
    let conn = open(dir)?;
    let mut stmt = conn
        .prepare(
            "SELECT connection_id, comment_id, issue_key, author_id, author_name, body_adf, body_text, created_at, updated_at, is_mine, pending_outbox_id
             FROM jira_comments WHERE connection_id = ?1 AND issue_key = ?2 ORDER BY created_at ASC, comment_id ASC",
        )
        .map_err(sql(dir))?;
    let rows = stmt
        .query_map(params![connection_id, issue_key], |row| {
            let is_mine: i64 = row.get(9)?;
            Ok(JiraComment {
                connection_id: row.get(0)?,
                comment_id: row.get(1)?,
                issue_key: row.get(2)?,
                author_id: row.get(3)?,
                author_name: row.get(4)?,
                body_adf: row.get(5)?,
                body_text: row.get(6)?,
                created_at: row.get(7)?,
                updated_at: row.get(8)?,
                is_mine: is_mine != 0,
                pending_outbox_id: row.get(10)?,
            })
        })
        .map_err(sql(dir))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(sql(dir))?;
    Ok(rows)
}

pub fn jira_comment_delete_by_outbox(
    dir: &Path,
    connection_id: &str,
    outbox_id: &str,
) -> Result<(), CoreError> {
    open(dir)?
        .execute(
            "DELETE FROM jira_comments WHERE connection_id = ?1 AND pending_outbox_id = ?2",
            params![connection_id, outbox_id],
        )
        .map(drop)
        .map_err(sql(dir))
}

pub fn jira_comment_delete_local(
    dir: &Path,
    connection_id: &str,
    comment_id: &str,
) -> Result<(), CoreError> {
    open(dir)?
        .execute(
            "DELETE FROM jira_comments WHERE connection_id = ?1 AND comment_id = ?2",
            params![connection_id, comment_id],
        )
        .map(drop)
        .map_err(sql(dir))
}

// --- Transactional Outbox & Optimistic Mutations ---

const OUTBOX_COLUMNS: &str = "id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, client_op_id, created_at, updated_at";

fn read_outbox_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String, JiraOutboxItem)> {
    let op_str: String = row.get(3)?;
    let status_str: String = row.get(5)?;
    let attempts: i64 = row.get(6)?;
    let item = JiraOutboxItem {
        id: row.get(0)?,
        connection_id: row.get(1)?,
        issue_key: row.get(2)?,
        op: JiraOutboxOp::Transition,
        payload_json: row.get(4)?,
        status: JiraOutboxStatus::Pending,
        attempts: u32::try_from(attempts).unwrap_or(0),
        next_retry_at: row.get(7)?,
        last_error: row.get(8)?,
        client_op_id: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    };
    Ok((op_str, status_str, item))
}

fn find_outbox_by_client_op_tx(
    dir: &Path,
    conn: &Connection,
    connection_id: &str,
    client_op_id: &str,
) -> Result<Option<JiraOutboxItem>, CoreError> {
    let row = conn
        .query_row(
            &format!(
                "SELECT {OUTBOX_COLUMNS} FROM jira_outbox WHERE connection_id = ?1 AND client_op_id = ?2"
            ),
            params![connection_id, client_op_id],
            read_outbox_row,
        )
        .optional()
        .map_err(sql(dir))?;
    row.map(|entry| decode_outbox(dir, entry)).transpose()
}

pub fn jira_outbox_find_by_client_op(
    dir: &Path,
    connection_id: &str,
    client_op_id: &str,
) -> Result<Option<JiraOutboxItem>, CoreError> {
    let trimmed = client_op_id.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let conn = open(dir)?;
    find_outbox_by_client_op_tx(dir, &conn, connection_id, trimmed)
}

fn decode_outbox(
    dir: &Path,
    (op_str, status_str, mut item): (String, String, JiraOutboxItem),
) -> Result<JiraOutboxItem, CoreError> {
    item.op = JiraOutboxOp::parse(&op_str).ok_or_else(|| {
        failure(
            &state_path(dir),
            format!("outbox {} has unknown op `{op_str}`", item.id),
        )
    })?;
    item.status = JiraOutboxStatus::parse(&status_str).ok_or_else(|| {
        failure(
            &state_path(dir),
            format!("outbox {} has unknown status `{status_str}`", item.id),
        )
    })?;
    Ok(item)
}

fn normalize_client_op_id(client_op_id: Option<&str>) -> Option<&str> {
    client_op_id.map(str::trim).filter(|id| !id.is_empty())
}

#[allow(clippy::too_many_arguments)]
pub fn jira_outbox_enqueue_transition(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    transition_id: &str,
    to_status_id: &str,
    to_status_name: &str,
    to_status_category: JiraStatusCategory,
) -> Result<JiraOutboxItem, CoreError> {
    jira_outbox_enqueue_transition_idempotent(
        dir,
        connection_id,
        issue_key,
        transition_id,
        to_status_id,
        to_status_name,
        to_status_category,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn jira_outbox_enqueue_transition_idempotent(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    transition_id: &str,
    to_status_id: &str,
    to_status_name: &str,
    to_status_category: JiraStatusCategory,
    client_op_id: Option<&str>,
) -> Result<JiraOutboxItem, CoreError> {
    let op_id = normalize_client_op_id(client_op_id);
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
    if let Some(op_id) = op_id {
        if let Some(existing) = find_outbox_by_client_op_tx(dir, &tx, connection_id, op_id)? {
            return Ok(existing);
        }
    }
    let id = fresh_outbox_id(&tx).map_err(sql(dir))?;
    let now = unix_now();
    let payload = serde_json::json!({
        "transition_id": transition_id,
        "to_status_id": to_status_id,
        "to_status_name": to_status_name,
        "to_status_category": to_status_category.as_str(),
    })
    .to_string();
    tx.execute(
        "UPDATE jira_issues SET status_id = ?3, status_name = ?4, status_category = ?5 WHERE connection_id = ?1 AND issue_key = ?2",
        params![
            connection_id,
            issue_key,
            to_status_id,
            to_status_name,
            to_status_category.as_str()
        ],
    )
    .map_err(sql(dir))?;
    tx.execute(
        "INSERT INTO jira_outbox (id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, client_op_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'transition', ?4, 'pending', 0, 0, NULL, ?5, ?6, ?6)",
        params![id, connection_id, issue_key, payload, op_id, now],
    )
    .map_err(sql(dir))?;
    tx.commit().map_err(sql(dir))?;
    Ok(JiraOutboxItem {
        id,
        connection_id: connection_id.to_owned(),
        issue_key: issue_key.to_owned(),
        op: JiraOutboxOp::Transition,
        payload_json: payload,
        status: JiraOutboxStatus::Pending,
        attempts: 0,
        next_retry_at: 0,
        last_error: None,
        client_op_id: op_id.map(str::to_owned),
        created_at: now,
        updated_at: now,
    })
}

pub fn jira_outbox_enqueue_add_comment(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    author_name: &str,
    body_text: &str,
    created_at_iso: &str,
) -> Result<(JiraOutboxItem, JiraComment), CoreError> {
    jira_outbox_enqueue_add_comment_idempotent(
        dir,
        connection_id,
        issue_key,
        author_name,
        body_text,
        created_at_iso,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn jira_outbox_enqueue_add_comment_idempotent(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    author_name: &str,
    body_text: &str,
    created_at_iso: &str,
    client_op_id: Option<&str>,
) -> Result<(JiraOutboxItem, JiraComment), CoreError> {
    let op_id = normalize_client_op_id(client_op_id);
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
    if let Some(op_id) = op_id {
        if let Some(existing) = find_outbox_by_client_op_tx(dir, &tx, connection_id, op_id)? {
            let local_comment_id = format!("local:{}", existing.id);
            let comment = JiraComment {
                connection_id: connection_id.to_owned(),
                comment_id: local_comment_id,
                issue_key: issue_key.to_owned(),
                author_id: None,
                author_name: author_name.to_owned(),
                body_adf: None,
                body_text: body_text.to_owned(),
                created_at: created_at_iso.to_owned(),
                updated_at: created_at_iso.to_owned(),
                is_mine: true,
                pending_outbox_id: Some(existing.id.clone()),
            };
            return Ok((existing, comment));
        }
    }
    let id = fresh_outbox_id(&tx).map_err(sql(dir))?;
    let local_comment_id = format!("local:{id}");
    let now = unix_now();
    let payload = serde_json::json!({
        "local_comment_id": local_comment_id,
        "body_text": body_text,
    })
    .to_string();
    tx.execute(
        "INSERT INTO jira_comments (connection_id, comment_id, issue_key, author_id, author_name, body_adf, body_text, created_at, updated_at, is_mine, pending_outbox_id)
         VALUES (?1, ?2, ?3, NULL, ?4, NULL, ?5, ?6, ?6, 1, ?7)",
        params![
            connection_id,
            local_comment_id,
            issue_key,
            author_name,
            body_text,
            created_at_iso,
            id
        ],
    )
    .map_err(sql(dir))?;
    tx.execute(
        "INSERT INTO jira_outbox (id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, client_op_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'add_comment', ?4, 'pending', 0, 0, NULL, ?5, ?6, ?6)",
        params![id, connection_id, issue_key, payload, op_id, now],
    )
    .map_err(sql(dir))?;
    tx.commit().map_err(sql(dir))?;
    let item = JiraOutboxItem {
        id: id.clone(),
        connection_id: connection_id.to_owned(),
        issue_key: issue_key.to_owned(),
        op: JiraOutboxOp::AddComment,
        payload_json: payload,
        status: JiraOutboxStatus::Pending,
        attempts: 0,
        next_retry_at: 0,
        last_error: None,
        client_op_id: op_id.map(str::to_owned),
        created_at: now,
        updated_at: now,
    };
    let comment = JiraComment {
        connection_id: connection_id.to_owned(),
        comment_id: local_comment_id,
        issue_key: issue_key.to_owned(),
        author_id: None,
        author_name: author_name.to_owned(),
        body_adf: None,
        body_text: body_text.to_owned(),
        created_at: created_at_iso.to_owned(),
        updated_at: created_at_iso.to_owned(),
        is_mine: true,
        pending_outbox_id: Some(id),
    };
    Ok((item, comment))
}

pub fn jira_outbox_enqueue_edit_comment(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    comment_id: &str,
    body_text: &str,
) -> Result<JiraOutboxItem, CoreError> {
    jira_outbox_enqueue_edit_comment_idempotent(
        dir,
        connection_id,
        issue_key,
        comment_id,
        body_text,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn jira_outbox_enqueue_edit_comment_idempotent(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    comment_id: &str,
    body_text: &str,
    client_op_id: Option<&str>,
) -> Result<JiraOutboxItem, CoreError> {
    let op_id = normalize_client_op_id(client_op_id);
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
    if let Some(op_id) = op_id {
        if let Some(existing) = find_outbox_by_client_op_tx(dir, &tx, connection_id, op_id)? {
            return Ok(existing);
        }
    }
    let id = fresh_outbox_id(&tx).map_err(sql(dir))?;
    let now = unix_now();
    let payload = serde_json::json!({
        "comment_id": comment_id,
        "body_text": body_text,
    })
    .to_string();
    tx.execute(
        "UPDATE jira_comments SET body_text = ?3, body_adf = NULL, pending_outbox_id = ?4 WHERE connection_id = ?1 AND comment_id = ?2",
        params![connection_id, comment_id, body_text, id],
    )
    .map_err(sql(dir))?;
    tx.execute(
        "INSERT INTO jira_outbox (id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, client_op_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'edit_comment', ?4, 'pending', 0, 0, NULL, ?5, ?6, ?6)",
        params![id, connection_id, issue_key, payload, op_id, now],
    )
    .map_err(sql(dir))?;
    tx.commit().map_err(sql(dir))?;
    Ok(JiraOutboxItem {
        id,
        connection_id: connection_id.to_owned(),
        issue_key: issue_key.to_owned(),
        op: JiraOutboxOp::EditComment,
        payload_json: payload,
        status: JiraOutboxStatus::Pending,
        attempts: 0,
        next_retry_at: 0,
        last_error: None,
        client_op_id: op_id.map(str::to_owned),
        created_at: now,
        updated_at: now,
    })
}

pub fn jira_outbox_enqueue_delete_comment(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    comment_id: &str,
) -> Result<JiraOutboxItem, CoreError> {
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
    let id = fresh_outbox_id(&tx).map_err(sql(dir))?;
    let now = unix_now();
    let payload = serde_json::json!({
        "comment_id": comment_id,
    })
    .to_string();
    tx.execute(
        "DELETE FROM jira_comments WHERE connection_id = ?1 AND comment_id = ?2",
        params![connection_id, comment_id],
    )
    .map_err(sql(dir))?;
    tx.execute(
        "INSERT INTO jira_outbox (id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, client_op_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'delete_comment', ?4, 'pending', 0, 0, NULL, NULL, ?5, ?5)",
        params![id, connection_id, issue_key, payload, now],
    )
    .map_err(sql(dir))?;
    tx.commit().map_err(sql(dir))?;
    Ok(JiraOutboxItem {
        id,
        connection_id: connection_id.to_owned(),
        issue_key: issue_key.to_owned(),
        op: JiraOutboxOp::DeleteComment,
        payload_json: payload,
        status: JiraOutboxStatus::Pending,
        attempts: 0,
        next_retry_at: 0,
        last_error: None,
        client_op_id: None,
        created_at: now,
        updated_at: now,
    })
}

pub fn jira_outbox_enqueue_assign(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    account_id: Option<&str>,
    display_name: Option<&str>,
) -> Result<JiraOutboxItem, CoreError> {
    jira_outbox_enqueue_assign_idempotent(
        dir,
        connection_id,
        issue_key,
        account_id,
        display_name,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn jira_outbox_enqueue_assign_idempotent(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    account_id: Option<&str>,
    display_name: Option<&str>,
    client_op_id: Option<&str>,
) -> Result<JiraOutboxItem, CoreError> {
    let op_id = normalize_client_op_id(client_op_id);
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
    if let Some(op_id) = op_id {
        if let Some(existing) = find_outbox_by_client_op_tx(dir, &tx, connection_id, op_id)? {
            return Ok(existing);
        }
    }
    let id = fresh_outbox_id(&tx).map_err(sql(dir))?;
    let now = unix_now();
    let payload = serde_json::json!({
        "account_id": account_id,
        "display_name": display_name,
    })
    .to_string();
    tx.execute(
        "UPDATE jira_issues SET assignee_id = ?3, assignee_name = ?4 WHERE connection_id = ?1 AND issue_key = ?2",
        params![connection_id, issue_key, account_id, display_name],
    )
    .map_err(sql(dir))?;
    tx.execute(
        "INSERT INTO jira_outbox (id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, client_op_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'assign', ?4, 'pending', 0, 0, NULL, ?5, ?6, ?6)",
        params![id, connection_id, issue_key, payload, op_id, now],
    )
    .map_err(sql(dir))?;
    tx.commit().map_err(sql(dir))?;
    Ok(JiraOutboxItem {
        id,
        connection_id: connection_id.to_owned(),
        issue_key: issue_key.to_owned(),
        op: JiraOutboxOp::Assign,
        payload_json: payload,
        status: JiraOutboxStatus::Pending,
        attempts: 0,
        next_retry_at: 0,
        last_error: None,
        client_op_id: op_id.map(str::to_owned),
        created_at: now,
        updated_at: now,
    })
}

pub fn jira_outbox_enqueue_edit_issue(
    dir: &Path,
    connection_id: &str,
    issue_key: &str,
    update: &JiraIssueUpdateInput,
) -> Result<JiraOutboxItem, CoreError> {
    let op_id = normalize_client_op_id(update.client_op_id.as_deref());
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
    if let Some(op_id) = op_id {
        if let Some(existing) = find_outbox_by_client_op_tx(dir, &tx, connection_id, op_id)? {
            return Ok(existing);
        }
    }
    let id = fresh_outbox_id(&tx).map_err(sql(dir))?;
    let now = unix_now();
    let payload = encode_json(dir, update)?;
    if let Some(summary) = update.summary.as_deref() {
        tx.execute(
            "UPDATE jira_issues SET summary = ?3 WHERE connection_id = ?1 AND issue_key = ?2",
            params![connection_id, issue_key, summary],
        )
        .map_err(sql(dir))?;
    }
    if let Some(description_text) = update.description_text.as_deref() {
        tx.execute(
            "UPDATE jira_issues SET description_text = ?3, description_adf = NULL WHERE connection_id = ?1 AND issue_key = ?2",
            params![connection_id, issue_key, description_text],
        )
        .map_err(sql(dir))?;
    }
    if let Some(priority_name) = update.priority_name.as_deref() {
        tx.execute(
            "UPDATE jira_issues SET priority = ?3 WHERE connection_id = ?1 AND issue_key = ?2",
            params![connection_id, issue_key, priority_name],
        )
        .map_err(sql(dir))?;
    }
    if let Some(labels) = update.labels.as_ref() {
        let labels_json = encode_json(dir, labels)?;
        tx.execute(
            "UPDATE jira_issues SET labels_json = ?3 WHERE connection_id = ?1 AND issue_key = ?2",
            params![connection_id, issue_key, labels_json],
        )
        .map_err(sql(dir))?;
    }
    tx.execute(
        "INSERT INTO jira_outbox (id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, client_op_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'edit_issue', ?4, 'pending', 0, 0, NULL, ?5, ?6, ?6)",
        params![id, connection_id, issue_key, payload, op_id, now],
    )
    .map_err(sql(dir))?;
    tx.commit().map_err(sql(dir))?;
    Ok(JiraOutboxItem {
        id,
        connection_id: connection_id.to_owned(),
        issue_key: issue_key.to_owned(),
        op: JiraOutboxOp::EditIssue,
        payload_json: payload,
        status: JiraOutboxStatus::Pending,
        attempts: 0,
        next_retry_at: 0,
        last_error: None,
        client_op_id: op_id.map(str::to_owned),
        created_at: now,
        updated_at: now,
    })
}

pub fn jira_outbox_list(
    dir: &Path,
    connection_id: &str,
    issue_key: Option<&str>,
) -> Result<Vec<JiraOutboxItem>, CoreError> {
    let conn = open(dir)?;
    let rows = match issue_key {
        Some(key) => conn
            .prepare(&format!(
                "SELECT {OUTBOX_COLUMNS} FROM jira_outbox WHERE connection_id = ?1 AND issue_key = ?2 ORDER BY created_at ASC"
            ))
            .and_then(|mut s| {
                s.query_map(params![connection_id, key], read_outbox_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(sql(dir))?,
        None => conn
            .prepare(&format!(
                "SELECT {OUTBOX_COLUMNS} FROM jira_outbox WHERE connection_id = ?1 ORDER BY created_at ASC"
            ))
            .and_then(|mut s| {
                s.query_map([connection_id], read_outbox_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(sql(dir))?,
    };
    rows.into_iter()
        .map(|row| decode_outbox(dir, row))
        .collect()
}

pub fn jira_outbox_mark(
    dir: &Path,
    id: &str,
    status: JiraOutboxStatus,
    attempts: u32,
    next_retry_at: i64,
    last_error: Option<&str>,
) -> Result<(), CoreError> {
    open(dir)?
        .execute(
            "UPDATE jira_outbox SET status = ?2, attempts = ?3, next_retry_at = ?4, last_error = ?5, updated_at = ?6 WHERE id = ?1",
            params![id, status.as_str(), i64::from(attempts), next_retry_at, last_error, unix_now()],
        )
        .map(drop)
        .map_err(sql(dir))
}

pub fn jira_outbox_delete(dir: &Path, id: &str) -> Result<(), CoreError> {
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
    tx.execute(
        "DELETE FROM jira_comments WHERE pending_outbox_id = ?1 AND comment_id LIKE 'local:%'",
        [id],
    )
    .map_err(sql(dir))?;
    tx.execute(
        "UPDATE jira_comments SET pending_outbox_id = NULL WHERE pending_outbox_id = ?1",
        [id],
    )
    .map_err(sql(dir))?;
    tx.execute("DELETE FROM jira_outbox WHERE id = ?1", [id])
        .map_err(sql(dir))?;
    tx.commit().map_err(sql(dir))
}

pub fn jira_outbox_receipt_get(
    dir: &Path,
    connection_id: &str,
    client_op_id: &str,
) -> Result<Option<String>, CoreError> {
    let trimmed = client_op_id.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    open(dir)?
        .query_row(
            "SELECT result_json FROM jira_outbox_receipts WHERE connection_id = ?1 AND client_op_id = ?2",
            params![connection_id, trimmed],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql(dir))
}

pub fn jira_outbox_receipt_record(
    dir: &Path,
    connection_id: &str,
    client_op_id: &str,
    op_kind: &str,
    issue_key: &str,
    result_json: &str,
) -> Result<(), CoreError> {
    let trimmed = client_op_id.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    open(dir)?
        .execute(
            "INSERT INTO jira_outbox_receipts (connection_id, client_op_id, op_kind, issue_key, result_json, completed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (connection_id, client_op_id) DO UPDATE SET
               op_kind = excluded.op_kind,
               issue_key = excluded.issue_key,
               result_json = CASE WHEN excluded.result_json != '' THEN excluded.result_json ELSE jira_outbox_receipts.result_json END,
               completed_at = excluded.completed_at",
            params![
                connection_id,
                trimmed,
                op_kind,
                issue_key,
                result_json,
                unix_now()
            ],
        )
        .map(drop)
        .map_err(sql(dir))
}

// --- Sync State ---

pub fn jira_sync_state_get(
    dir: &Path,
    connection_id: &str,
    scope_key: &str,
) -> Result<Option<JiraSyncState>, CoreError> {
    let conn = open(dir)?;
    conn.query_row(
        "SELECT connection_id, scope_key, cursor, etag, last_synced_at, last_error
         FROM jira_sync_state WHERE connection_id = ?1 AND scope_key = ?2",
        params![connection_id, scope_key],
        |row| {
            Ok(JiraSyncState {
                connection_id: row.get(0)?,
                scope_key: row.get(1)?,
                cursor: row.get(2)?,
                etag: row.get(3)?,
                last_synced_at: row.get(4)?,
                last_error: row.get(5)?,
            })
        },
    )
    .optional()
    .map_err(sql(dir))
}

pub fn jira_sync_state_set(
    dir: &Path,
    connection_id: &str,
    scope_key: &str,
    cursor: Option<&str>,
    etag: Option<&str>,
    last_error: Option<&str>,
) -> Result<JiraSyncState, CoreError> {
    let now = unix_now();
    open(dir)?
        .execute(
            "INSERT INTO jira_sync_state (connection_id, scope_key, cursor, etag, last_synced_at, last_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (connection_id, scope_key) DO UPDATE SET
               cursor = COALESCE(excluded.cursor, jira_sync_state.cursor),
               etag = COALESCE(excluded.etag, jira_sync_state.etag),
               last_synced_at = excluded.last_synced_at,
               last_error = excluded.last_error",
            params![connection_id, scope_key, cursor, etag, now, last_error],
        )
        .map_err(sql(dir))?;
    Ok(JiraSyncState {
        connection_id: connection_id.to_owned(),
        scope_key: scope_key.to_owned(),
        cursor: cursor.map(str::to_owned),
        etag: etag.map(str::to_owned),
        last_synced_at: now,
        last_error: last_error.map(str::to_owned),
    })
}
