use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

use super::{open, state_path};
use crate::error::CoreError;
use crate::host_credentials::secure_storage_label;
use crate::jira::{
    jira_site_host, AtlassianAccount, AtlassianAuthKind, JiraAuthMethod, JiraBoard,
    JiraBoardColumn, JiraComment, JiraConnection, JiraIssueDetail, JiraKind, JiraOutboxItem,
    JiraOutboxOp, JiraOutboxStatus, JiraProject, JiraSprint, JiraStatusCategory, JiraSyncState,
    RepoJiraBinding,
};
use crate::sqlite::{failure, unix_now};

const COLUMNS: &str = "id, kind, auth_method, account_id, cloud_id, site, email, display_name, projects, enabled, last_synced_at, sync_error, created_at";

type StoredConnection = (String, String, String, JiraConnection);

fn sql(dir: &Path) -> impl FnOnce(rusqlite::Error) -> CoreError + '_ {
    move |error| failure(&state_path(dir), error)
}

fn read_connection_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredConnection> {
    let site: String = row.get(5)?;
    let kind: String = row.get(1)?;
    let auth_method: String = row.get(2)?;
    let projects: String = row.get(8)?;
    let enabled: i64 = row.get(9)?;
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
        created_at: row.get(12)?,
    };
    Ok((kind, auth_method, projects, connection))
}

fn decode_connection(
    dir: &Path,
    (kind, auth_method, projects, mut connection): StoredConnection,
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
    let conn = open(dir)?;
    let id = fresh_id(&conn, kind).map_err(sql(dir))?;
    let created_at = unix_now();
    conn.execute(
        "INSERT INTO jira_connections (id, kind, auth_method, account_id, cloud_id, site, email, display_name, projects, enabled, last_synced_at, sync_error, created_at)
         VALUES (?1, ?2, ?3, NULL, NULL, ?4, ?5, ?6, ?7, 1, NULL, NULL, ?8)",
        params![
            id,
            kind.as_str(),
            auth_method.as_str(),
            site,
            email,
            display_name,
            encode_json(dir, projects)?,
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
            "UPDATE jira_connections SET display_name = ?2, email = ?3, projects = ?4, enabled = ?5, auth_method = ?6 WHERE id = ?1",
            params![
                existing_id,
                display_name,
                email,
                projects_json,
                i64::from(enabled),
                auth_method.as_str()
            ],
        )
        .map_err(sql(dir))?;
        existing_id
    } else {
        let new_id = fresh_id(&conn, kind).map_err(sql(dir))?;
        let created_at = unix_now();
        conn.execute(
            "INSERT INTO jira_connections (id, kind, auth_method, account_id, cloud_id, site, email, display_name, projects, enabled, last_synced_at, sync_error, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, NULL, ?11)",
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
        sprint_id: row.get(14)?,
        board_id: row.get(15)?,
        labels: Vec::new(),
        parent_key: row.get(17)?,
        updated_at: row.get(18)?,
        web_url: row.get(19)?,
        synced_at: row.get(20)?,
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

const ISSUE_COLUMNS: &str = "connection_id, issue_key, issue_id, summary, description_adf, description_text, status_id, status_name, status_category, issue_type, priority, project_key, assignee_id, assignee_name, sprint_id, board_id, labels_json, parent_key, updated_at, web_url, synced_at";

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
                updated_at, web_url, synced_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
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
                synced_at = excluded.synced_at",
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
                issue.synced_at
            ],
        )
        .map_err(sql(dir))?;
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
    Ok(rows.into_iter().map(decode_issue).collect())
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
    Ok(row.map(decode_issue))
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
    Ok(row.map(decode_issue))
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
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    };
    Ok((op_str, status_str, item))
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
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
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
        "INSERT INTO jira_outbox (id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'transition', ?4, 'pending', 0, 0, NULL, ?5, ?5)",
        params![id, connection_id, issue_key, payload, now],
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
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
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
        "INSERT INTO jira_outbox (id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'add_comment', ?4, 'pending', 0, 0, NULL, ?5, ?5)",
        params![id, connection_id, issue_key, payload, now],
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
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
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
        "INSERT INTO jira_outbox (id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'edit_comment', ?4, 'pending', 0, 0, NULL, ?5, ?5)",
        params![id, connection_id, issue_key, payload, now],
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
        "INSERT INTO jira_outbox (id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'delete_comment', ?4, 'pending', 0, 0, NULL, ?5, ?5)",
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
    let mut conn = open(dir)?;
    let tx = conn.transaction().map_err(sql(dir))?;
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
        "INSERT INTO jira_outbox (id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'assign', ?4, 'pending', 0, 0, NULL, ?5, ?5)",
        params![id, connection_id, issue_key, payload, now],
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
            .prepare(
                "SELECT id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, created_at, updated_at
                 FROM jira_outbox WHERE connection_id = ?1 AND issue_key = ?2 ORDER BY created_at ASC",
            )
            .and_then(|mut s| {
                s.query_map(params![connection_id, key], read_outbox_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(sql(dir))?,
        None => conn
            .prepare(
                "SELECT id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, created_at, updated_at
                 FROM jira_outbox WHERE connection_id = ?1 ORDER BY created_at ASC",
            )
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
