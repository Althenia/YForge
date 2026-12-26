CREATE TABLE atlassian_accounts_new (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL,
    display_name TEXT NOT NULL,
    email TEXT,
    avatar_url TEXT,
    auth_kind TEXT NOT NULL CHECK (auth_kind IN ('hosted', 'custom', 'mcp_oauth', 'rest_oauth')),
    client_id TEXT NOT NULL,
    exchange_url TEXT,
    callback_port INTEGER NOT NULL DEFAULT 0,
    scopes TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

INSERT INTO atlassian_accounts_new (
    id, account_id, display_name, email, avatar_url, auth_kind, client_id, exchange_url, callback_port, scopes, created_at, updated_at
)
SELECT
    id, account_id, display_name, email, avatar_url, auth_kind, client_id, exchange_url, callback_port, scopes, created_at, updated_at
FROM atlassian_accounts;

DROP TABLE atlassian_accounts;
ALTER TABLE atlassian_accounts_new RENAME TO atlassian_accounts;

CREATE TABLE jira_connections_new (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL CHECK (kind IN ('cloud', 'data_center')),
    auth_method TEXT NOT NULL DEFAULT 'api_token' CHECK (auth_method IN ('mcp_oauth', 'oauth_cloud', 'oauth', 'oauth_dc', 'api_token', 'pat')),
    account_id TEXT REFERENCES atlassian_accounts(id) ON DELETE CASCADE,
    cloud_id TEXT,
    site TEXT NOT NULL,
    email TEXT,
    display_name TEXT NOT NULL,
    projects TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    last_synced_at INTEGER,
    sync_error TEXT,
    capabilities_json TEXT NOT NULL DEFAULT '{}',
    created_at INTEGER NOT NULL,
    CHECK (
        (auth_method = 'api_token' AND kind = 'cloud' AND email IS NOT NULL)
        OR (auth_method = 'pat' AND kind = 'data_center' AND email IS NULL)
        OR (auth_method = 'oauth_cloud' AND kind = 'cloud' AND cloud_id IS NOT NULL)
        OR (auth_method = 'mcp_oauth' AND kind = 'cloud')
        OR (auth_method = 'oauth' AND kind = 'cloud')
        OR (auth_method = 'oauth_dc' AND kind = 'data_center')
    )
);

INSERT INTO jira_connections_new (
    seq, id, kind, auth_method, account_id, cloud_id, site, email, display_name, projects, enabled, last_synced_at, sync_error, capabilities_json, created_at
)
SELECT
    seq, id, kind, auth_method, account_id, cloud_id, site, email, display_name, projects, enabled, last_synced_at, sync_error, '{}', created_at
FROM jira_connections;

DROP TABLE jira_connections;
ALTER TABLE jira_connections_new RENAME TO jira_connections;

ALTER TABLE jira_issues ADD COLUMN reporter_name TEXT;
ALTER TABLE jira_issues ADD COLUMN reporter_avatar TEXT;
ALTER TABLE jira_issues ADD COLUMN created_at TEXT;
ALTER TABLE jira_issues ADD COLUMN updated_at_remote TEXT;
ALTER TABLE jira_issues ADD COLUMN parent_summary TEXT;

CREATE TABLE jira_attachments (
    connection_id TEXT NOT NULL REFERENCES jira_connections(id) ON DELETE CASCADE,
    issue_key TEXT NOT NULL,
    attachment_id TEXT NOT NULL,
    filename TEXT NOT NULL,
    mime_type TEXT,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    author_name TEXT,
    created_at TEXT,
    content_url TEXT NOT NULL,
    thumbnail_url TEXT,
    downloadable INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (connection_id, issue_key, attachment_id)
);

CREATE TABLE jira_remote_links (
    connection_id TEXT NOT NULL REFERENCES jira_connections(id) ON DELETE CASCADE,
    issue_key TEXT NOT NULL,
    link_id TEXT NOT NULL,
    title TEXT NOT NULL,
    url TEXT NOT NULL,
    relationship TEXT,
    icon_url TEXT,
    summary TEXT,
    PRIMARY KEY (connection_id, issue_key, link_id)
);

CREATE TABLE jira_drafts (
    connection_id TEXT NOT NULL REFERENCES jira_connections(id) ON DELETE CASCADE,
    issue_key TEXT NOT NULL,
    kind TEXT NOT NULL,
    body_text TEXT NOT NULL DEFAULT '',
    payload_json TEXT,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (connection_id, issue_key, kind)
);

CREATE TABLE jira_outbox_new (
    id TEXT PRIMARY KEY,
    connection_id TEXT NOT NULL REFERENCES jira_connections(id) ON DELETE CASCADE,
    issue_key TEXT NOT NULL,
    op TEXT NOT NULL CHECK (op IN ('transition', 'add_comment', 'edit_comment', 'delete_comment', 'assign', 'edit_issue')),
    payload_json TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending', 'in_flight', 'failed', 'dead_letter')),
    attempts INTEGER NOT NULL DEFAULT 0,
    next_retry_at INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    client_op_id TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

INSERT INTO jira_outbox_new (
    id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, client_op_id, created_at, updated_at
)
SELECT
    id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, NULL, created_at, updated_at
FROM jira_outbox;

DROP TABLE jira_outbox;
ALTER TABLE jira_outbox_new RENAME TO jira_outbox;
CREATE INDEX idx_jira_outbox_pending ON jira_outbox (connection_id, status, next_retry_at);
CREATE UNIQUE INDEX idx_jira_outbox_client_op ON jira_outbox (connection_id, client_op_id) WHERE client_op_id IS NOT NULL;
