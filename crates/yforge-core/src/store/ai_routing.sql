CREATE TABLE ai_feature_routing (
    feature TEXT PRIMARY KEY CHECK (feature IN ('generate_commit', 'recompose', 'conflict_fix', 'explain_changes', 'explain_commit', 'compose_commits', 'stash_message', 'compose_pull_request')),
    provider_id TEXT NOT NULL,
    model_id TEXT NOT NULL,
    prompt_template TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    context_window INTEGER CHECK (context_window > 0),
    reasoning_effort TEXT,
    CHECK ((provider_id = '') = (model_id = ''))
);

INSERT INTO ai_feature_routing (feature, provider_id, model_id, prompt_template, enabled)
SELECT feature, provider_id, model_id, prompt_template, enabled
FROM ai_feature_config ORDER BY rowid;

DROP TABLE ai_feature_config;
ALTER TABLE ai_feature_routing RENAME TO ai_feature_config;

CREATE TABLE ai_default_model (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    provider_id TEXT NOT NULL,
    model_id TEXT NOT NULL
);

CREATE TABLE ai_model_catalog (
    provider_id TEXT PRIMARY KEY REFERENCES ai_providers (id) ON DELETE CASCADE,
    models_json TEXT NOT NULL
);
