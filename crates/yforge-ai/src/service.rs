use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use yforge_core::{
    ai_default_model, ai_default_model_set, ai_feature_config, ai_feature_config_enable,
    ai_feature_config_reset, ai_feature_config_set, ai_feature_configs, ai_model_catalog,
    ai_model_catalog_set, ai_model_settings, ai_model_settings_set, ai_provider, ai_provider_add,
    ai_provider_delete, ai_provider_edit, ai_provider_key_flag, ai_providers, AiFeature,
    AiFeatureConfig, AiFeatureSummary, AiModelSelection, AiModelSettings, AiSignInMethod,
    AiSignInStage, ApiKeyChange, AuthMode, CancelToken, ChangesContext, CommitContext, CommitDraft,
    ComposeProposal, ConflictFile, ConflictProposal, CoreError, Explanation, ModelInfo,
    ProviderConfig, ProviderInput, ProviderKind, ProviderStatus, ProviderSummary, ProviderUpdate,
    RecomposePreview, RecomposeProposal, StashDraft,
};

use crate::endpoints::Endpoints;
use crate::error::{AiError, Result};
use crate::http::{status_of, validate_base_url};
use crate::limits::Limits;
use crate::prompt::{default_template, render, validate_template};
use crate::providers::{self, Access, Connection};
use crate::secret::{oauth_account, SecretStore, CLAUDE_CODE_SERVICE};
use crate::{changes, chatgpt, claude_code, commit, compose, conflict, explain, recompose, stash};

const NAME_LIMIT: usize = 80;

pub struct Selection {
    pub config: ProviderConfig,
    pub model: String,
    template: String,
    context_window: Option<u32>,
    reasoning_effort: Option<String>,
    connection: Connection,
}

impl fmt::Debug for Selection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Selection")
            .field("config", &self.config)
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

pub struct Ai {
    secrets: Arc<dyn SecretStore>,
    claude_code: Arc<dyn SecretStore>,
    limits: Limits,
    endpoints: Endpoints,
    checked: Mutex<HashMap<String, ProviderStatus>>,
}

struct Normalized {
    name: String,
    base_url: Option<String>,
}

fn blank_to_none(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

fn validate_name(text: &str) -> Result<()> {
    let name = text.trim();
    if name.is_empty() || name.chars().count() > NAME_LIMIT || name.chars().any(char::is_control) {
        return Err(AiError::invalid(format!(
            "the provider name must be 1 to {NAME_LIMIT} characters"
        )));
    }
    Ok(())
}

fn normalize(
    kind: ProviderKind,
    auth_mode: AuthMode,
    name: &str,
    base_url: Option<&str>,
) -> Result<Normalized> {
    let name = name.trim();
    validate_name(name)?;
    if auth_mode == AuthMode::Subscription && !kind.supports_subscription() {
        return Err(AiError::invalid(format!(
            "{} takes an API key only",
            kind.label()
        )));
    }
    let base_url = match (kind, blank_to_none(base_url)) {
        (ProviderKind::OpenaiCompatible, Some(url)) => Some(validate_base_url(url)?),
        (ProviderKind::OpenaiCompatible, None) => {
            return Err(AiError::invalid(
                "an OpenAI-compatible provider needs a base URL",
            ))
        }
        (_, Some(_)) => {
            return Err(AiError::invalid(
                "only OpenAI-compatible providers take a base URL",
            ))
        }
        (_, None) => None,
    };
    Ok(Normalized {
        name: name.to_owned(),
        base_url,
    })
}

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|_| AiError::Failed {
            provider: "AI".to_owned(),
            output: "a background task failed".to_owned(),
        })?
}

fn core<T>(result: std::result::Result<T, CoreError>) -> Result<T> {
    result.map_err(AiError::Core)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

fn sign_in_first(provider: &str, product: &str) -> AiError {
    AiError::AuthRequired {
        provider: provider.to_owned(),
        detail: format!("Sign in to {product} first"),
    }
}

impl Ai {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            secrets,
            claude_code: Arc::new(crate::secret::ClaudeCodeKeychain),
            limits: Limits::default(),
            endpoints: Endpoints::default(),
            checked: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_claude_code_store(mut self, store: Arc<dyn SecretStore>) -> Self {
        self.claude_code = store;
        self
    }

    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    pub fn with_endpoints(mut self, endpoints: Endpoints) -> Self {
        self.endpoints = endpoints;
        self
    }

    async fn secret_write(&self, account: &str, value: Option<&str>) -> Result<()> {
        let secrets = Arc::clone(&self.secrets);
        let account = account.to_owned();
        let value = value.map(str::to_owned);
        blocking(move || {
            match value {
                Some(value) => secrets.set(&account, &value),
                None => secrets.delete(&account),
            }
            .map_err(|error| AiError::Secrets { detail: error.0 })
        })
        .await
    }

    async fn secret_read(&self, account: &str) -> Result<Option<String>> {
        read_from(Arc::clone(&self.secrets), account).await
    }

    async fn find(&self, dir: &Path, id: &str) -> Result<ProviderConfig> {
        let (dir, id) = (dir.to_owned(), id.to_owned());
        blocking(move || core(ai_provider(&dir, &id))).await
    }

    fn base_url(&self, config: &ProviderConfig) -> String {
        match (config.kind, config.auth_mode) {
            (ProviderKind::Chatgpt, AuthMode::ApiKey) => self.endpoints.openai_api.clone(),
            (ProviderKind::Chatgpt, AuthMode::Subscription) => {
                self.endpoints.chatgpt_backend.clone()
            }
            (ProviderKind::Claude, _) => self.endpoints.anthropic_api.clone(),
            (ProviderKind::Openrouter, _) => self.endpoints.openrouter_api.clone(),
            (ProviderKind::OpenaiCompatible, _) => config.base_url.clone().unwrap_or_default(),
        }
    }

    async fn chatgpt_tokens(&self, config: &ProviderConfig) -> Result<Option<chatgpt::Tokens>> {
        let stored = self.secret_read(&oauth_account(&config.id)).await?;
        Ok(stored.and_then(|text| serde_json::from_str(&text).ok()))
    }

    async fn store_json<T: serde::Serialize>(
        &self,
        config: &ProviderConfig,
        value: &T,
    ) -> Result<()> {
        let text = serde_json::to_string(value).map_err(|error| AiError::Secrets {
            detail: error.to_string(),
        })?;
        self.secret_write(&oauth_account(&config.id), Some(&text))
            .await
    }

    async fn claude_credentials(
        &self,
        config: &ProviderConfig,
    ) -> Result<Option<claude_code::Credentials>> {
        let cached = self
            .secret_read(&oauth_account(&config.id))
            .await?
            .and_then(|text| serde_json::from_str(&text).ok());
        if cached
            .as_ref()
            .is_some_and(|credential: &claude_code::Credentials| !credential.expired(now_ms()))
        {
            return Ok(cached);
        }
        let external = read_from(Arc::clone(&self.claude_code), CLAUDE_CODE_SERVICE)
            .await?
            .and_then(|text| claude_code::parse(&text));
        Ok(claude_code::freshest(cached, external))
    }

    async fn access(&self, config: &ProviderConfig) -> Result<Access> {
        match (config.auth_mode, config.kind) {
            (AuthMode::ApiKey, kind) => {
                let key = if config.has_api_key {
                    self.secret_read(&config.id).await?
                } else {
                    None
                };
                match (key, kind) {
                    (Some(key), _) => Ok(Access::Key(key)),
                    (None, ProviderKind::OpenaiCompatible) => Ok(Access::Anonymous),
                    (None, _) => Err(AiError::AuthRequired {
                        provider: config.name.clone(),
                        detail: "no API key is saved for this provider".to_owned(),
                    }),
                }
            }
            (AuthMode::Subscription, ProviderKind::Chatgpt) => {
                let mut tokens = self
                    .chatgpt_tokens(config)
                    .await?
                    .ok_or_else(|| sign_in_first(&config.name, "ChatGPT"))?;
                if tokens.expired(now_ms()) {
                    tokens = chatgpt::refresh(&self.endpoints.openai_auth, &tokens, &self.limits)
                        .await?;
                    self.store_json(config, &tokens).await?;
                }
                Ok(Access::Subscription {
                    token: tokens.access,
                    account_id: tokens.account_id,
                })
            }
            (AuthMode::Subscription, ProviderKind::Claude) => {
                let mut credentials = self
                    .claude_credentials(config)
                    .await?
                    .ok_or_else(claude_code::auth_required)?;
                if credentials.expired(now_ms()) {
                    credentials = claude_code::refresh(
                        &self.endpoints.claude_token,
                        &credentials,
                        now_ms(),
                        &self.limits,
                    )
                    .await?;
                    self.store_json(config, &credentials).await?;
                }
                Ok(Access::Subscription {
                    token: credentials.access_token,
                    account_id: None,
                })
            }
            (AuthMode::Subscription, _) => Err(AiError::invalid(format!(
                "{} takes an API key only",
                config.kind.label()
            ))),
        }
    }

    async fn connection(&self, config: &ProviderConfig) -> Result<Connection> {
        Ok(Connection {
            label: config.name.clone(),
            kind: config.kind,
            mode: config.auth_mode,
            base_url: self.base_url(config),
            access: self.access(config).await?,
        })
    }

    fn connection_with(&self, config: &ProviderConfig, access: Access) -> Connection {
        Connection {
            label: config.name.clone(),
            kind: config.kind,
            mode: config.auth_mode,
            base_url: self.base_url(config),
            access,
        }
    }

    async fn delete_oauth(&self, config: &ProviderConfig) -> Result<()> {
        self.secret_write(&oauth_account(&config.id), None).await
    }

    async fn auth_required_after_clearing(
        &self,
        config: &ProviderConfig,
        error: AiError,
    ) -> AiError {
        let detail = match &error {
            AiError::AuthRequired { detail, .. } => detail.clone(),
            other => other.to_string(),
        };
        let _ = self.delete_oauth(config).await;
        AiError::AuthRequired {
            provider: config.name.clone(),
            detail,
        }
    }

    async fn force_refresh_access(&self, config: &ProviderConfig) -> Result<Access> {
        match (config.auth_mode, config.kind) {
            (AuthMode::Subscription, ProviderKind::Chatgpt) => {
                let tokens = self
                    .chatgpt_tokens(config)
                    .await?
                    .ok_or_else(|| sign_in_first(&config.name, "ChatGPT"))?;
                match chatgpt::refresh(&self.endpoints.openai_auth, &tokens, &self.limits).await {
                    Ok(tokens) => {
                        self.store_json(config, &tokens).await?;
                        Ok(Access::Subscription {
                            token: tokens.access,
                            account_id: tokens.account_id,
                        })
                    }
                    Err(error @ AiError::AuthRequired { .. }) => {
                        Err(self.auth_required_after_clearing(config, error).await)
                    }
                    Err(error) => Err(error),
                }
            }
            (AuthMode::Subscription, ProviderKind::Claude) => {
                let cached: Option<claude_code::Credentials> = self
                    .secret_read(&oauth_account(&config.id))
                    .await?
                    .and_then(|text| serde_json::from_str(&text).ok());
                let external = read_from(Arc::clone(&self.claude_code), CLAUDE_CODE_SERVICE)
                    .await?
                    .and_then(|text| claude_code::parse(&text));
                if let Some(external) = &external {
                    if cached
                        .as_ref()
                        .is_none_or(|cached| cached.access_token != external.access_token)
                    {
                        let credentials = external.clone();
                        self.store_json(config, &credentials).await?;
                        return Ok(Access::Subscription {
                            token: credentials.access_token,
                            account_id: None,
                        });
                    }
                }
                let credentials = claude_code::freshest(cached, external)
                    .ok_or_else(claude_code::auth_required)?;
                match claude_code::refresh(
                    &self.endpoints.claude_token,
                    &credentials,
                    now_ms(),
                    &self.limits,
                )
                .await
                {
                    Ok(credentials) => {
                        self.store_json(config, &credentials).await?;
                        Ok(Access::Subscription {
                            token: credentials.access_token,
                            account_id: None,
                        })
                    }
                    Err(error @ AiError::AuthRequired { .. }) => {
                        Err(self.auth_required_after_clearing(config, error).await)
                    }
                    Err(error) => Err(error),
                }
            }
            _ => self.access(config).await,
        }
    }

    async fn models_once(&self, config: &ProviderConfig) -> Result<Vec<ModelInfo>> {
        providers::models(&self.connection(config).await?, &self.limits).await
    }

    async fn models_with_retry(&self, config: &ProviderConfig) -> Result<Vec<ModelInfo>> {
        match self.models_once(config).await {
            Ok(models) => Ok(models),
            Err(AiError::AuthRequired { .. }) if config.auth_mode == AuthMode::Subscription => {
                let access = self.force_refresh_access(config).await?;
                let connection = self.connection_with(config, access);
                match providers::models(&connection, &self.limits).await {
                    Ok(models) => Ok(models),
                    Err(error @ AiError::AuthRequired { .. }) => {
                        Err(self.auth_required_after_clearing(config, error).await)
                    }
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    fn set_checked(&self, id: &str, status: ProviderStatus) {
        self.checked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_owned(), status);
    }

    async fn configured_status(&self, config: &ProviderConfig) -> ProviderStatus {
        let state = match (config.auth_mode, config.kind) {
            (AuthMode::ApiKey, ProviderKind::OpenaiCompatible) if !config.has_api_key => {
                Ok(ProviderStatus::Ready)
            }
            (AuthMode::ApiKey, _) => self.secret_read(&config.id).await.map(|key| {
                if config.has_api_key && key.is_some() {
                    ProviderStatus::Ready
                } else {
                    ProviderStatus::KeyMissing
                }
            }),
            (AuthMode::Subscription, ProviderKind::Chatgpt) => self
                .chatgpt_tokens(config)
                .await
                .map(|tokens| credential_status(tokens.map(|tokens| tokens.expired(now_ms())))),
            (AuthMode::Subscription, _) => {
                self.claude_credentials(config).await.map(|credentials| {
                    credential_status(credentials.map(|credentials| credentials.expired(now_ms())))
                })
            }
        };
        match state {
            Ok(ProviderStatus::Ready) => self
                .checked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&config.id)
                .cloned()
                .unwrap_or(ProviderStatus::Ready),
            Ok(status) => status,
            Err(error) => ProviderStatus::CheckFailed {
                message: error.message(),
            },
        }
    }

    pub async fn list(&self, dir: &Path) -> Result<Vec<ProviderSummary>> {
        let owned = dir.to_owned();
        let configs = blocking(move || core(ai_providers(&owned))).await?;
        let mut summaries = Vec::with_capacity(configs.len());
        for config in configs {
            let status = self.configured_status(&config).await;
            summaries.push(ProviderSummary { config, status });
        }
        Ok(summaries)
    }

    async fn summary_of(&self, dir: &Path, id: &str) -> Result<ProviderSummary> {
        let config = self.find(dir, id).await?;
        let status = self.configured_status(&config).await;
        Ok(ProviderSummary { config, status })
    }

    async fn feature_summary(&self, dir: &Path, feature: AiFeature) -> Result<AiFeatureSummary> {
        let summaries = self.feature_configs(dir).await?;
        Ok(summaries
            .into_iter()
            .find(|summary| summary.feature == feature)
            .expect("every feature has a summary"))
    }
}

/// The problem a form must show for one field, or `None` when the value is acceptable.
///
/// The rules live beside the ones the service enforces when it saves, so a form and
/// its save can never disagree.
pub fn field_problem(kind: ProviderKind, field: &str, value: &str) -> Option<String> {
    let outcome = match field {
        "name" => validate_name(value),
        "base_url" => match kind {
            ProviderKind::OpenaiCompatible => validate_base_url(value).map(|_| ()),
            _ => Ok(()),
        },
        "api_key" => {
            if value.trim().is_empty() {
                Err(AiError::invalid("the API key is empty"))
            } else {
                Ok(())
            }
        }
        _ => return Some(format!("unknown field `{field}`")),
    };
    outcome.err().map(|error| error.message())
}

impl Ai {
    pub async fn add(&self, dir: &Path, input: ProviderInput) -> Result<ProviderSummary> {
        let normalized = normalize(
            input.kind,
            input.auth_mode,
            &input.name,
            input.base_url.as_deref(),
        )?;
        let key = blank_to_none(input.api_key.as_deref()).map(str::to_owned);
        if key.is_some() && input.auth_mode == AuthMode::Subscription {
            return Err(AiError::invalid("subscription providers take no API key"));
        }
        let owned = dir.to_owned();
        let (kind, auth_mode) = (input.kind, input.auth_mode);
        let config = blocking(move || {
            core(ai_provider_add(
                &owned,
                kind,
                auth_mode,
                &normalized.name,
                normalized.base_url.as_deref(),
            ))
        })
        .await?;
        if let Some(key) = key {
            let stored = self.secret_write(&config.id, Some(&key)).await;
            let owned = dir.to_owned();
            let id = config.id.clone();
            let flagged = match stored {
                Ok(()) => blocking(move || core(ai_provider_key_flag(&owned, &id, true))).await,
                Err(error) => Err(error),
            };
            if let Err(error) = flagged {
                let owned = dir.to_owned();
                let id = config.id.clone();
                let _ = blocking(move || core(ai_provider_delete(&owned, &id))).await;
                let _ = self.secret_write(&config.id, None).await;
                return Err(error);
            }
        }
        self.summary_of(dir, &config.id).await
    }

    pub async fn update(&self, dir: &Path, update: ProviderUpdate) -> Result<ProviderSummary> {
        let existing = self.find(dir, &update.id).await?;
        let normalized = normalize(
            existing.kind,
            update.auth_mode,
            &update.name,
            update.base_url.as_deref(),
        )?;
        if !matches!(update.api_key, ApiKeyChange::Keep)
            && update.auth_mode == AuthMode::Subscription
        {
            return Err(AiError::invalid("subscription providers take no API key"));
        }
        let flag = match &update.api_key {
            ApiKeyChange::Keep => None,
            ApiKeyChange::Set { key } => {
                let key = key.trim();
                if key.is_empty() {
                    return Err(AiError::invalid("the API key is empty"));
                }
                if existing.has_api_key {
                    let candidate = ProviderConfig {
                        auth_mode: update.auth_mode,
                        base_url: normalized.base_url.clone(),
                        ..existing.clone()
                    };
                    let access = Access::Key(key.to_owned());
                    providers::check_connection(
                        &self.connection_with(&candidate, access),
                        &self.limits,
                        None,
                    )
                    .await?;
                }
                self.secret_write(&existing.id, Some(key)).await?;
                Some(true)
            }
            ApiKeyChange::Clear => {
                self.secret_write(&existing.id, None).await?;
                Some(false)
            }
        };
        let owned = dir.to_owned();
        let id = existing.id.clone();
        let auth_mode = update.auth_mode;
        blocking(move || {
            core(ai_provider_edit(
                &owned,
                &id,
                auth_mode,
                &normalized.name,
                normalized.base_url.as_deref(),
            ))?;
            match flag {
                Some(flag) => core(ai_provider_key_flag(&owned, &id, flag)),
                None => Ok(()),
            }
        })
        .await?;
        self.set_checked(&existing.id, ProviderStatus::Ready);
        self.summary_of(dir, &existing.id).await
    }

    pub async fn remove(&self, dir: &Path, id: &str) -> Result<()> {
        let config = self.find(dir, id).await?;
        self.secret_write(&config.id, None).await?;
        self.secret_write(&oauth_account(&config.id), None).await?;
        let (owned, id) = (dir.to_owned(), config.id);
        blocking(move || core(ai_provider_delete(&owned, &id))).await
    }

    pub async fn test(&self, dir: &Path, id: &str) -> Result<ProviderStatus> {
        let config = self.find(dir, id).await?;
        let status = match self.configured_status(&config).await {
            state @ (ProviderStatus::SignedOut
            | ProviderStatus::Expired
            | ProviderStatus::KeyMissing) => state,
            _ => status_of(match self.connection(&config).await {
                Ok(connection) => {
                    providers::check_connection(&connection, &self.limits, None).await
                }
                Err(error) => Err(error),
            }),
        };
        self.set_checked(id, status.clone());
        Ok(status)
    }

    pub async fn reconnect_key(
        &self,
        dir: &Path,
        id: &str,
        key: Option<&str>,
        cancel: &CancelToken,
    ) -> Result<ProviderStatus> {
        if cancel.is_cancelled() {
            return Err(AiError::Cancelled);
        }
        let config = self.find(dir, id).await?;
        if config.auth_mode != AuthMode::ApiKey {
            return Err(AiError::invalid(
                "use subscription sign-in for this provider",
            ));
        }
        let replacement = blank_to_none(key);
        let access = match replacement {
            Some(value) => Access::Key(value.to_owned()),
            None => self.access(&config).await?,
        };
        // Check the candidate with a metadata request before touching the old secret.
        providers::check_connection(
            &self.connection_with(&config, access),
            &self.limits,
            Some(cancel),
        )
        .await?;
        if cancel.is_cancelled() {
            return Err(AiError::Cancelled);
        }
        if let Some(key) = replacement {
            let old = self.secret_read(id).await?;
            self.secret_write(id, Some(key)).await?;
            let (owned, owned_id) = (dir.to_owned(), id.to_owned());
            if let Err(error) =
                blocking(move || core(ai_provider_key_flag(&owned, &owned_id, true))).await
            {
                self.secret_write(id, old.as_deref()).await?;
                return Err(error);
            }
        }
        self.set_checked(id, ProviderStatus::Ready);
        Ok(ProviderStatus::Ready)
    }

    pub async fn models(&self, dir: &Path, id: &str) -> Result<Vec<ModelInfo>> {
        let config = self.find(dir, id).await?;
        let models = self.models_with_retry(&config).await.inspect_err(|error| {
            if matches!(error, AiError::AuthRequired { .. }) {
                self.set_checked(id, ProviderStatus::KeyRejected);
            }
        })?;
        let (owned, id) = (dir.to_owned(), id.to_owned());
        let stored = models.clone();
        self.set_checked(&id, ProviderStatus::Ready);
        blocking(move || core(ai_model_catalog_set(&owned, &id, &stored))).await?;
        Ok(models)
    }

    pub async fn default_model(&self, dir: &Path) -> Result<Option<AiModelSelection>> {
        let owned = dir.to_owned();
        blocking(move || core(ai_default_model(&owned))).await
    }

    pub async fn set_default_model(
        &self,
        dir: &Path,
        selection: Option<AiModelSelection>,
    ) -> Result<Option<AiModelSelection>> {
        if let Some(selection) = &selection {
            let catalog = self.models(dir, &selection.provider_id).await?;
            require_model(&catalog, &selection.model_id)?;
        }
        let owned = dir.to_owned();
        blocking(move || {
            core(ai_default_model_set(&owned, selection.as_ref()))?;
            Ok(selection)
        })
        .await
    }

    pub async fn feature_configs(&self, dir: &Path) -> Result<Vec<AiFeatureSummary>> {
        let owned = dir.to_owned();
        let stored = blocking(move || core(ai_feature_configs(&owned))).await?;
        let default = self.default_model(dir).await?;
        let providers = self.list(dir).await?;
        let owned = dir.to_owned();
        blocking(move || {
            AiFeature::ALL
                .into_iter()
                .map(|feature| {
                    summary_of_feature(&owned, feature, &stored, &providers, default.as_ref())
                })
                .collect()
        })
        .await
    }

    pub async fn model_settings(
        &self,
        dir: &Path,
        selection: AiModelSelection,
    ) -> Result<AiModelSettings> {
        let owned = dir.to_owned();
        blocking(move || core(ai_model_settings(&owned, &selection))).await
    }

    pub async fn set_model_settings(
        &self,
        dir: &Path,
        selection: AiModelSelection,
        settings: AiModelSettings,
    ) -> Result<AiModelSettings> {
        check_context_window(settings.context_window)?;
        let old = self.model_settings(dir, selection.clone()).await?;
        if let Some(effort) = settings
            .reasoning_effort
            .as_deref()
            .filter(|_| settings.reasoning_effort != old.reasoning_effort)
        {
            let catalog = self.models(dir, &selection.provider_id).await?;
            check_effort(Some(require_model(&catalog, &selection.model_id)?), effort)?;
        }
        let owned = dir.to_owned();
        blocking(move || {
            core(ai_model_settings_set(&owned, &selection, &settings))?;
            Ok(settings)
        })
        .await
    }

    pub async fn set_feature(
        &self,
        dir: &Path,
        mut config: AiFeatureConfig,
    ) -> Result<AiFeatureSummary> {
        validate_template(&config.prompt_template).map_err(AiError::invalid)?;
        config.model_id = config.model_id.trim().to_owned();
        if config.provider_id.is_empty() != config.model_id.is_empty() {
            return Err(AiError::invalid(
                "choose both a provider and model, or use the default",
            ));
        }
        check_context_window(config.context_window)?;
        let owned = dir.to_owned();
        let feature = config.feature;
        let old = blocking(move || core(ai_feature_config(&owned, feature))).await?;
        let old_config = old.as_ref().map(|(config, _)| config);
        let route = override_of(&config);
        let changed_route = old_config.and_then(override_of) != route;
        let changed_effort = old_config.and_then(|old| old.reasoning_effort.as_ref())
            != config.reasoning_effort.as_ref();
        if let Some(selection) = route.as_ref().filter(|_| changed_route) {
            let catalog = self.models(dir, &selection.provider_id).await?;
            require_model(&catalog, &selection.model_id)?;
        }
        if let Some(effort) = config
            .reasoning_effort
            .as_deref()
            .filter(|_| changed_effort)
        {
            let effective = route.or(self.default_model(dir).await?).ok_or_else(|| {
                AiError::invalid(
                    "choose an effective provider and model before setting reasoning effort",
                )
            })?;
            let owned = dir.to_owned();
            let id = effective.provider_id.clone();
            let catalog = blocking(move || core(ai_model_catalog(&owned, &id))).await?;
            let model = catalog
                .as_deref()
                .and_then(|models| models.iter().find(|model| model.id == effective.model_id));
            check_effort(model, effort)?;
        }
        let owned = dir.to_owned();
        blocking(move || core(ai_feature_config_set(&owned, &config))).await?;
        self.feature_summary(dir, feature).await
    }

    pub async fn enable_feature(
        &self,
        dir: &Path,
        feature: AiFeature,
        enabled: bool,
    ) -> Result<AiFeatureSummary> {
        let owned = dir.to_owned();
        blocking(move || core(ai_feature_config_enable(&owned, feature, enabled))).await?;
        self.feature_summary(dir, feature).await
    }

    pub async fn reset_feature(&self, dir: &Path, feature: AiFeature) -> Result<AiFeatureSummary> {
        let owned = dir.to_owned();
        blocking(move || core(ai_feature_config_reset(&owned, feature))).await?;
        self.feature_summary(dir, feature).await
    }

    pub async fn resolve(&self, dir: &Path, feature: AiFeature) -> Result<Selection> {
        let owned = dir.to_owned();
        let saved = blocking(move || core(ai_feature_config(&owned, feature))).await?;
        let default = self.default_model(dir).await?;
        let config = saved.as_ref().map(|(config, _)| config);
        if saved.as_ref().is_some_and(|(_, enabled)| !enabled) {
            return Err(AiError::NotConfigured {
                detail: format!("{} is turned off in Settings → AI", feature.title()),
            });
        }
        let effective = effective_selection(config, default.as_ref()).ok_or_else(|| {
            AiError::NotConfigured {
                detail: format!(
                    "Choose a default provider and model in Settings → AI, or override {}",
                    feature.title()
                ),
            }
        })?;
        let provider =
            self.find(dir, &effective.provider_id)
                .await
                .map_err(|error| match error {
                    AiError::Core(CoreError::InvalidRequest { .. }) => AiError::NotConfigured {
                        detail:
                            "The selected provider was removed. Choose a provider in Settings → AI"
                                .to_owned(),
                    },
                    error => error,
                })?;
        let owned = dir.to_owned();
        let id = provider.id.clone();
        let catalog = blocking(move || core(ai_model_catalog(&owned, &id))).await?;
        let model = catalog
            .as_deref()
            .map(|models| require_model(models, &effective.model_id))
            .transpose()?;
        let model_defaults = self.model_settings(dir, effective.clone()).await?;
        let reasoning_effort = effective_effort(config, &model_defaults).map(str::to_owned);
        if let Some(effort) = reasoning_effort.as_deref() {
            check_effort(model, effort)?;
        }
        let detected = model.and_then(|model| model.context_window);
        let context_window = config
            .and_then(|saved| saved.context_window)
            .or(model_defaults.context_window)
            .or(detected);
        let template = template_of(feature, config).to_owned();
        match self.configured_status(&provider).await {
            ProviderStatus::KeyRejected => {
                return Err(AiError::AuthRequired {
                    provider: provider.name,
                    detail: "Reconnect this provider in Settings → AI".to_owned(),
                })
            }
            ProviderStatus::Unreachable { message } | ProviderStatus::CheckFailed { message } => {
                return Err(AiError::Unavailable {
                    provider: provider.name,
                    detail: message,
                });
            }
            _ => {}
        }
        let connection = self.connection(&provider).await?;
        Ok(Selection {
            config: provider,
            model: effective.model_id,
            template,
            context_window,
            reasoning_effort,
            connection,
        })
    }

    async fn complete(
        &self,
        selection: &Selection,
        context: &str,
        cancel: &CancelToken,
    ) -> Result<String> {
        if cancel.is_cancelled() {
            return Err(AiError::Cancelled);
        }
        let prompt = render(&selection.template, context);
        if let Some(window) = selection.context_window {
            // At most one input token per UTF-8 byte for byte-backed tokenizers.
            // Leave room for provider framing and a response instead of trimming structured diffs.
            let limit = window.saturating_sub((window / 4).clamp(128, 8192)) as usize;
            if prompt
                .system
                .len()
                .saturating_add(prompt.user.len())
                .saturating_add(128)
                > limit
            {
                return Err(AiError::invalid(format!("This input exceeds the budget for the {window}-token context window. Reduce the input or adjust the window in Settings → AI.")));
            }
        }
        match providers::complete(
            &selection.connection,
            &selection.model,
            &prompt,
            selection.reasoning_effort.as_deref(),
            &self.limits,
            cancel,
        )
        .await
        {
            Ok(reply) => Ok(reply),
            Err(AiError::AuthRequired { .. })
                if selection.config.auth_mode == AuthMode::Subscription =>
            {
                let access = self.force_refresh_access(&selection.config).await?;
                let connection = self.connection_with(&selection.config, access);
                match providers::complete(
                    &connection,
                    &selection.model,
                    &prompt,
                    selection.reasoning_effort.as_deref(),
                    &self.limits,
                    cancel,
                )
                .await
                {
                    Ok(reply) => Ok(reply),
                    Err(error @ AiError::AuthRequired { .. }) => Err(self
                        .auth_required_after_clearing(&selection.config, error)
                        .await),
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    pub fn pull_request_disclosure(
        &self,
        selection: &Selection,
        context: &yforge_core::PullRequestContext,
    ) -> yforge_core::PullRequestDisclosure {
        crate::pull_request::disclosure(&selection.config.name, context)
    }

    pub async fn pull_request(
        &self,
        selection: &Selection,
        context: &yforge_core::PullRequestContext,
        template: &str,
        cancel: &CancelToken,
    ) -> Result<yforge_core::PullRequestDraft> {
        let text = crate::pull_request::context_text(context, template)?;
        let reply = self.complete(selection, &text, cancel).await?;
        crate::pull_request::parse(&selection.config.name, &reply, template, context)
    }

    pub async fn commit_message(
        &self,
        selection: &Selection,
        context: &CommitContext,
        cancel: &CancelToken,
    ) -> Result<CommitDraft> {
        let reply = self
            .complete(selection, &commit::context_text(context), cancel)
            .await?;
        commit::parse(&selection.config.name, &reply, context)
    }

    pub async fn recompose(
        &self,
        selection: &Selection,
        preview: &RecomposePreview,
        cancel: &CancelToken,
    ) -> Result<RecomposeProposal> {
        let built = recompose::context_text(preview);
        let reply = self.complete(selection, &built.text, cancel).await?;
        Ok(RecomposeProposal {
            groups: recompose::parse(&selection.config.name, &reply, preview)?,
            excluded: built.excluded,
        })
    }

    pub async fn conflict(
        &self,
        selection: &Selection,
        file: &ConflictFile,
        cancel: &CancelToken,
    ) -> Result<ConflictProposal> {
        let context = conflict::context_text(file)?;
        let reply = self.complete(selection, &context, cancel).await?;
        conflict::parse(&selection.config.name, &reply, conflict::region_count(file))
    }

    pub async fn explain(
        &self,
        selection: &Selection,
        context: &ChangesContext,
        cancel: &CancelToken,
    ) -> Result<Explanation> {
        let reply = self
            .complete(selection, &changes::context_text(context), cancel)
            .await?;
        explain::parse(&selection.config.name, &reply, context)
    }

    pub async fn compose(
        &self,
        selection: &Selection,
        context: &ChangesContext,
        cancel: &CancelToken,
    ) -> Result<ComposeProposal> {
        let reply = self
            .complete(selection, &changes::context_text(context), cancel)
            .await?;
        compose::parse(&selection.config.name, &reply, context)
    }

    pub async fn stash_message(
        &self,
        selection: &Selection,
        context: &ChangesContext,
        cancel: &CancelToken,
    ) -> Result<StashDraft> {
        let reply = self
            .complete(selection, &changes::context_text(context), cancel)
            .await?;
        stash::parse(&selection.config.name, &reply, context)
    }

    pub async fn sign_in(
        &self,
        dir: &Path,
        id: &str,
        method: AiSignInMethod,
        cancel: &CancelToken,
        on_stage: &(dyn Fn(AiSignInStage) + Send + Sync),
    ) -> Result<ProviderStatus> {
        self.authorize(dir, id, method, false, cancel, on_stage)
            .await
    }

    pub async fn reconnect_subscription(
        &self,
        dir: &Path,
        id: &str,
        method: AiSignInMethod,
        cancel: &CancelToken,
        on_stage: &(dyn Fn(AiSignInStage) + Send + Sync),
    ) -> Result<ProviderStatus> {
        self.authorize(dir, id, method, true, cancel, on_stage)
            .await
    }

    async fn authorize(
        &self,
        dir: &Path,
        id: &str,
        method: AiSignInMethod,
        reconnect: bool,
        cancel: &CancelToken,
        on_stage: &(dyn Fn(AiSignInStage) + Send + Sync),
    ) -> Result<ProviderStatus> {
        let config = self.find(dir, id).await?;
        if config.auth_mode != AuthMode::Subscription {
            return Err(AiError::invalid("only subscription providers sign in"));
        }
        match config.kind {
            ProviderKind::Chatgpt => {
                let tokens = match method {
                    AiSignInMethod::Browser => {
                        chatgpt::sign_in_browser(
                            &self.endpoints.openai_auth,
                            self.endpoints.callback_port,
                            &self.limits,
                            cancel,
                            &|url| {
                                on_stage(AiSignInStage::Browser {
                                    url: url.to_owned(),
                                })
                            },
                        )
                        .await?
                    }
                    AiSignInMethod::DeviceCode => {
                        chatgpt::sign_in_device(
                            &self.endpoints.openai_auth,
                            &self.limits,
                            cancel,
                            &|url, code| {
                                on_stage(AiSignInStage::DeviceCode {
                                    url: url.to_owned(),
                                    code: code.to_owned(),
                                });
                            },
                        )
                        .await?
                    }
                };
                if reconnect {
                    let access = Access::Subscription {
                        token: tokens.access.clone(),
                        account_id: tokens.account_id.clone(),
                    };
                    providers::check_connection(
                        &self.connection_with(&config, access),
                        &self.limits,
                        Some(cancel),
                    )
                    .await?;
                }
                if cancel.is_cancelled() {
                    return Err(AiError::Cancelled);
                }
                self.store_json(&config, &tokens).await?;
            }
            ProviderKind::Claude => {
                let mut candidate = read_from(Arc::clone(&self.claude_code), CLAUDE_CODE_SERVICE)
                    .await?
                    .and_then(|text| claude_code::parse(&text))
                    .ok_or_else(claude_code::auth_required)?;
                let expired = candidate.expired(now_ms());
                if expired {
                    candidate = claude_code::refresh(
                        &self.endpoints.claude_token,
                        &candidate,
                        now_ms(),
                        &self.limits,
                    )
                    .await?;
                }
                if reconnect {
                    let access = Access::Subscription {
                        token: candidate.access_token.clone(),
                        account_id: None,
                    };
                    providers::check_connection(
                        &self.connection_with(&config, access),
                        &self.limits,
                        Some(cancel),
                    )
                    .await?;
                }
                if cancel.is_cancelled() {
                    return Err(AiError::Cancelled);
                }
                if reconnect || expired {
                    self.store_json(&config, &candidate).await?;
                }
            }
            _ => return Err(AiError::invalid("this provider uses an API key")),
        }
        self.set_checked(id, ProviderStatus::Ready);
        let status = ProviderStatus::Ready;
        on_stage(AiSignInStage::Completed {
            status: status.clone(),
        });
        Ok(status)
    }

    pub async fn sign_out(&self, dir: &Path, id: &str) -> Result<ProviderStatus> {
        let config = self.find(dir, id).await?;
        if config.auth_mode != AuthMode::Subscription {
            return Err(AiError::invalid("only subscription providers sign out"));
        }
        self.delete_oauth(&config).await?;
        Ok(self.configured_status(&config).await)
    }
}

async fn read_from(store: Arc<dyn SecretStore>, account: &str) -> Result<Option<String>> {
    let account = account.to_owned();
    blocking(move || {
        store
            .get(&account)
            .map_err(|error| AiError::Secrets { detail: error.0 })
    })
    .await
}

fn credential_status(expired: Option<bool>) -> ProviderStatus {
    match expired {
        None => ProviderStatus::SignedOut,
        Some(true) => ProviderStatus::Expired,
        Some(false) => ProviderStatus::Ready,
    }
}

fn override_of(config: &AiFeatureConfig) -> Option<AiModelSelection> {
    (!config.provider_id.is_empty()).then(|| AiModelSelection {
        provider_id: config.provider_id.clone(),
        model_id: config.model_id.clone(),
    })
}

fn effective_selection(
    config: Option<&AiFeatureConfig>,
    default: Option<&AiModelSelection>,
) -> Option<AiModelSelection> {
    config.and_then(override_of).or_else(|| default.cloned())
}

fn require_model<'a>(models: &'a [ModelInfo], id: &str) -> Result<&'a ModelInfo> {
    models.iter().find(|model| model.id == id).ok_or_else(|| {
        AiError::invalid(format!(
            "The selected provider does not offer {id}. Choose a model in Settings → AI."
        ))
    })
}

fn check_context_window(window: Option<u32>) -> Result<()> {
    if window.is_some_and(|window| !(512..=16_000_000).contains(&window)) {
        return Err(AiError::invalid(
            "enter a context window between 512 and 16,000,000 tokens",
        ));
    }
    Ok(())
}

fn effective_effort<'a>(
    config: Option<&'a AiFeatureConfig>,
    model: &'a AiModelSettings,
) -> Option<&'a str> {
    config
        .and_then(|saved| saved.reasoning_effort.as_deref())
        .or(model.reasoning_effort.as_deref())
}

fn check_effort(model: Option<&ModelInfo>, effort: &str) -> Result<()> {
    if model
        .and_then(|model| model.reasoning_efforts.as_ref())
        .is_some_and(|options| options.iter().any(|option| option == effort))
    {
        Ok(())
    } else {
        Err(AiError::invalid("The selected model does not support that reasoning effort. Choose a supported effort or reset the saved effort in Settings → AI."))
    }
}

fn template_of(feature: AiFeature, config: Option<&AiFeatureConfig>) -> &str {
    config
        .map(|config| config.prompt_template.as_str())
        .filter(|prompt| !prompt.is_empty())
        .unwrap_or_else(|| default_template(feature))
}

fn summary_of_feature(
    dir: &Path,
    feature: AiFeature,
    stored: &[(AiFeatureConfig, bool)],
    providers: &[ProviderSummary],
    default: Option<&AiModelSelection>,
) -> Result<AiFeatureSummary> {
    let saved = stored.iter().find(|(config, _)| config.feature == feature);
    let enabled = saved.map_or(default.is_some(), |(_, enabled)| *enabled);
    let mut config = saved.map(|(config, _)| config.clone());
    if let Some(config) = &mut config {
        if config.prompt_template.is_empty() {
            config.prompt_template = default_template(feature).to_owned();
        }
    }
    let effective = effective_selection(config.as_ref(), default);
    let unavailable_reason = match effective.as_ref() {
        None => Some("Choose a default provider and model, or override this tool.".to_owned()),
        Some(selection) => match providers
            .iter()
            .find(|provider| provider.config.id == selection.provider_id)
        {
            None => Some("The selected provider was removed. Choose another provider.".to_owned()),
            Some(provider) if provider.status != ProviderStatus::Ready => {
                Some(format!("Reconnect {} in Providers.", provider.config.name))
            }
            Some(_) => {
                let catalog = core(ai_model_catalog(dir, &selection.provider_id))?;
                match catalog
                    .as_deref()
                    .map(|models| require_model(models, &selection.model_id))
                    .transpose()
                {
                    Err(error) => Some(error.message()),
                    Ok(model) => {
                        let defaults = core(ai_model_settings(dir, selection))?;
                        effective_effort(config.as_ref(), &defaults)
                            .and_then(|effort| check_effort(model, effort).err())
                            .map(|error| error.message())
                    }
                }
            }
        },
    };
    Ok(AiFeatureSummary {
        feature,
        config,
        enabled,
        available: enabled && unavailable_reason.is_none(),
        effective,
        unavailable_reason,
        default_prompt_template: default_template(feature).to_owned(),
    })
}
