CREATE TABLE atlassian_accounts (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL,
    display_name TEXT NOT NULL,
    email TEXT,
    avatar_url TEXT,
    auth_kind TEXT NOT NULL CHECK (auth_kind IN ('hosted', 'custom')),
    client_id TEXT NOT NULL,
    exchange_url TEXT,
    callback_port INTEGER NOT NULL DEFAULT 0,
    scopes TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE jira_connections_new (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL CHECK (kind IN ('cloud', 'data_center')),
    auth_method TEXT NOT NULL DEFAULT 'api_token' CHECK (auth_method IN ('oauth_cloud', 'oauth_dc', 'api_token', 'pat')),
    account_id TEXT REFERENCES atlassian_accounts(id) ON DELETE CASCADE,
    cloud_id TEXT,
    site TEXT NOT NULL,
    email TEXT,
    display_name TEXT NOT NULL,
    projects TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    last_synced_at INTEGER,
    sync_error TEXT,
    created_at INTEGER NOT NULL,
    CHECK (
        (auth_method = 'api_token' AND kind = 'cloud' AND email IS NOT NULL)
        OR (auth_method = 'pat' AND kind = 'data_center' AND email IS NULL)
        OR (auth_method = 'oauth_cloud' AND kind = 'cloud' AND cloud_id IS NOT NULL)
        OR (auth_method = 'oauth_dc' AND kind = 'data_center')
    )
);

INSERT INTO jira_connections_new (
    seq, id, kind, auth_method, account_id, cloud_id, site, email, display_name, projects, enabled, last_synced_at, sync_error, created_at
)
SELECT
    seq,
    id,
    kind,
    CASE WHEN kind = 'cloud' THEN 'api_token' ELSE 'pat' END,
    NULL,
    NULL,
    site,
    email,
    display_name,
    projects,
    1,
    NULL,
    NULL,
    created_at
FROM jira_connections;

DROP TABLE jira_connections;
ALTER TABLE jira_connections_new RENAME TO jira_connections;

CREATE TABLE repo_jira_bindings (
    repo_path TEXT PRIMARY KEY,
    connection_id TEXT NOT NULL REFERENCES jira_connections(id) ON DELETE CASCADE,
    project_keys TEXT NOT NULL DEFAULT '[]',
    default_board_id INTEGER,
    branch_template TEXT NOT NULL DEFAULT '{key}-{slug}',
    auto_transition_on_branch TEXT,
    updated_at INTEGER NOT NULL
);

CREATE TABLE jira_boards (
    connection_id TEXT NOT NULL REFERENCES jira_connections(id) ON DELETE CASCADE,
    board_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    board_type TEXT NOT NULL,
    project_key TEXT,
    columns_json TEXT NOT NULL DEFAULT '[]',
    synced_at INTEGER NOT NULL,
    PRIMARY KEY (connection_id, board_id)
);

CREATE TABLE jira_sprints (
    connection_id TEXT NOT NULL REFERENCES jira_connections(id) ON DELETE CASCADE,
    sprint_id INTEGER NOT NULL,
    board_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    state TEXT NOT NULL,
    start_date TEXT,
    end_date TEXT,
    synced_at INTEGER NOT NULL,
    PRIMARY KEY (connection_id, sprint_id)
);

CREATE TABLE jira_issues (
    connection_id TEXT NOT NULL REFERENCES jira_connections(id) ON DELETE CASCADE,
    issue_key TEXT NOT NULL,
    issue_id TEXT NOT NULL DEFAULT '',
    summary TEXT NOT NULL,
    description_adf TEXT,
    description_text TEXT NOT NULL DEFAULT '',
    status_id TEXT NOT NULL DEFAULT '',
    status_name TEXT NOT NULL,
    status_category TEXT NOT NULL CHECK (status_category IN ('todo', 'in_progress', 'done')),
    issue_type TEXT NOT NULL,
    priority TEXT,
    project_key TEXT NOT NULL,
    assignee_id TEXT,
    assignee_name TEXT,
    sprint_id INTEGER,
    board_id INTEGER,
    labels_json TEXT NOT NULL DEFAULT '[]',
    parent_key TEXT,
    updated_at TEXT NOT NULL,
    web_url TEXT NOT NULL,
    synced_at INTEGER NOT NULL,
    PRIMARY KEY (connection_id, issue_key)
);
CREATE INDEX idx_jira_issues_board ON jira_issues (connection_id, board_id, sprint_id);

CREATE TABLE jira_comments (
    connection_id TEXT NOT NULL REFERENCES jira_connections(id) ON DELETE CASCADE,
    comment_id TEXT NOT NULL,
    issue_key TEXT NOT NULL,
    author_id TEXT,
    author_name TEXT NOT NULL,
    body_adf TEXT,
    body_text TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    is_mine INTEGER NOT NULL DEFAULT 0,
    pending_outbox_id TEXT,
    PRIMARY KEY (connection_id, comment_id)
);
CREATE INDEX idx_jira_comments_issue ON jira_comments (connection_id, issue_key, created_at);

CREATE TABLE jira_outbox (
    id TEXT PRIMARY KEY,
    connection_id TEXT NOT NULL REFERENCES jira_connections(id) ON DELETE CASCADE,
    issue_key TEXT NOT NULL,
    op TEXT NOT NULL CHECK (op IN ('transition', 'add_comment', 'edit_comment', 'delete_comment', 'assign')),
    payload_json TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending', 'in_flight', 'failed', 'dead_letter')),
    attempts INTEGER NOT NULL DEFAULT 0,
    next_retry_at INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_jira_outbox_pending ON jira_outbox (connection_id, status, next_retry_at);

CREATE TABLE jira_sync_state (
    connection_id TEXT NOT NULL REFERENCES jira_connections(id) ON DELETE CASCADE,
    scope_key TEXT NOT NULL,
    cursor TEXT,
    etag TEXT,
    last_synced_at INTEGER NOT NULL,
    last_error TEXT,
    PRIMARY KEY (connection_id, scope_key)
);
