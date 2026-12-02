CREATE TABLE ai_model_settings (
    provider_id TEXT NOT NULL REFERENCES ai_providers (id) ON DELETE CASCADE,
    model_id TEXT NOT NULL,
    context_window INTEGER CHECK (context_window BETWEEN 512 AND 16000000),
    reasoning_effort TEXT,
    PRIMARY KEY (provider_id, model_id)
);
