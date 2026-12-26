CREATE TABLE jira_outbox_receipts (
    connection_id TEXT NOT NULL REFERENCES jira_connections(id) ON DELETE CASCADE,
    client_op_id TEXT NOT NULL,
    op_kind TEXT NOT NULL,
    issue_key TEXT NOT NULL,
    result_json TEXT NOT NULL DEFAULT '',
    completed_at INTEGER NOT NULL,
    PRIMARY KEY (connection_id, client_op_id)
);
