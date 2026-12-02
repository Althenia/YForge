mod common;

use common::{
    commit_context, http_input, keyed_input, provider_input, Harness, HttpFake, Reply, GOOD,
};
use serde_json::{json, Value};
use yforge_ai::{Ai, AiError, Endpoints};
use yforge_core::{
    AiFeature, AiFeatureConfig, AuthMode, CancelToken, CoreError, ErrorKind, ProviderKind,
};

fn kind_of(error: AiError) -> ErrorKind {
    CoreError::from(error).kind()
}

fn config(
    feature: AiFeature,
    provider_id: &str,
    model_id: &str,
    template: &str,
) -> AiFeatureConfig {
    AiFeatureConfig {
        feature,
        provider_id: provider_id.to_owned(),
        model_id: model_id.to_owned(),
        prompt_template: template.to_owned(),
        context_window: None,
        reasoning_effort: None,
    }
}

fn model_list_fake() -> HttpFake {
    HttpFake::start(|request| {
        if request.path.ends_with("/models") {
            Reply::ok(&json!({"data": [{"id": "listed-model"}]}).to_string())
        } else {
            Reply::ok(&common::chat_reply(GOOD))
        }
    })
}

async fn endpoint_provider(h: &Harness, ai: &Ai, fake: &HttpFake, name: &str) -> String {
    ai.add(h.dir(), http_input(name, &fake.url, None))
        .await
        .unwrap()
        .config
        .id
}

#[tokio::test]
async fn every_feature_starts_unset_with_its_default_prompt_containing_the_placeholder() {
    let h = Harness::new();

    let summaries = h.ai().feature_configs(h.dir()).await.unwrap();

    assert_eq!(
        summaries.iter().map(|s| s.feature).collect::<Vec<_>>(),
        AiFeature::ALL
    );
    for summary in &summaries {
        assert_eq!(summary.config, None);
        assert_eq!(
            summary.default_prompt_template.matches("{context}").count(),
            1
        );
    }
    assert!(summaries[0]
        .default_prompt_template
        .contains("Git commit messages"));
    assert!(summaries[1].default_prompt_template.contains("regroup"));
    assert!(summaries[2]
        .default_prompt_template
        .contains("merge conflicts"));
}

#[tokio::test]
async fn saving_needs_the_placeholder_a_listed_model_and_a_signed_in_provider() {
    let h = Harness::new();
    let fake = model_list_fake();
    let ai = h.ai();
    let id = endpoint_provider(&h, &ai, &fake, "Local").await;
    let keyless = ai
        .add(
            h.dir(),
            provider_input(ProviderKind::Claude, AuthMode::ApiKey, "Claude"),
        )
        .await
        .unwrap()
        .config
        .id;

    let cases = [
        (
            config(AiFeature::Recompose, &id, "listed-model", "no placeholder"),
            ErrorKind::InvalidRequest,
        ),
        (
            config(
                AiFeature::Recompose,
                &id,
                "listed-model",
                "{context} {context}",
            ),
            ErrorKind::InvalidRequest,
        ),
        (
            config(AiFeature::Recompose, &id, "  ", "x {context}"),
            ErrorKind::InvalidRequest,
        ),
        (
            config(AiFeature::Recompose, &id, "invented-model", "x {context}"),
            ErrorKind::InvalidRequest,
        ),
        (
            config(AiFeature::Recompose, "nope", "listed-model", "x {context}"),
            ErrorKind::InvalidRequest,
        ),
        (
            config(AiFeature::Recompose, &keyless, "m", "x {context}"),
            ErrorKind::AiAuthRequired,
        ),
    ];
    for (bad, expected) in cases {
        let error = ai.set_feature(h.dir(), bad.clone()).await.unwrap_err();
        assert_eq!(kind_of(error), expected, "{bad:?}");
    }

    assert!(yforge_core::ai_feature_configs(h.dir()).unwrap().is_empty());
}

#[tokio::test]
async fn a_saved_feature_runs_on_its_own_provider_model_and_prompt_and_others_stay_unset() {
    let h = Harness::new();
    let feature_fake = model_list_fake();
    let ai = h.ai();
    let feature_id = endpoint_provider(&h, &ai, &feature_fake, "Feature").await;

    let saved = ai
        .set_feature(
            h.dir(),
            config(
                AiFeature::GenerateCommit,
                &feature_id,
                " listed-model ",
                "Be terse.\n{context}\nJSON only.",
            ),
        )
        .await
        .unwrap();
    let commit = ai
        .resolve(h.dir(), AiFeature::GenerateCommit)
        .await
        .unwrap();
    let other = ai.resolve(h.dir(), AiFeature::Recompose).await.unwrap_err();
    ai.commit_message(&commit, &commit_context(), &CancelToken::new())
        .await
        .unwrap();

    assert_eq!(
        saved.config.unwrap(),
        config(
            AiFeature::GenerateCommit,
            &feature_id,
            "listed-model",
            "Be terse.\n{context}\nJSON only."
        )
    );
    assert!(saved.enabled && saved.available);
    assert_eq!(
        (commit.config.id.as_str(), commit.model.as_str()),
        (feature_id.as_str(), "listed-model")
    );
    assert_eq!(kind_of(other), ErrorKind::AiNotConfigured);
    let runs: Vec<_> = feature_fake
        .requests()
        .into_iter()
        .filter(|r| r.path.ends_with("/chat/completions"))
        .collect();
    assert_eq!(runs.len(), 1);
    let sent: Value = serde_json::from_str(&runs[0].body).unwrap();
    assert_eq!(sent["model"], "listed-model");
    assert_eq!(sent["messages"][0]["content"], "Be terse.");
    let user = sent["messages"][1]["content"].as_str().unwrap();
    assert!(user.contains("+DIFF-MARKER") && user.ends_with("\nJSON only."));
}

#[tokio::test]
async fn a_feature_is_available_only_while_switched_on_with_a_ready_provider() {
    let h = Harness::new();
    let fake = model_list_fake();
    let ai = h.ai();
    let ready = endpoint_provider(&h, &ai, &fake, "Local").await;
    let keyless = ai
        .add(
            h.dir(),
            provider_input(ProviderKind::Openrouter, AuthMode::ApiKey, "OR"),
        )
        .await
        .unwrap()
        .config
        .id;
    ai.set_feature(
        h.dir(),
        config(AiFeature::Recompose, &ready, "listed-model", "{context}"),
    )
    .await
    .unwrap();
    yforge_core::ai_feature_config_set(
        h.dir(),
        &config(AiFeature::ConflictFix, &keyless, "m", "{context}"),
    )
    .unwrap();
    let unset = ai
        .enable_feature(h.dir(), AiFeature::GenerateCommit, true)
        .await
        .unwrap_err();

    let off = ai
        .enable_feature(h.dir(), AiFeature::Recompose, false)
        .await
        .unwrap();
    let refused = ai.resolve(h.dir(), AiFeature::Recompose).await.unwrap_err();
    let on = ai
        .enable_feature(h.dir(), AiFeature::Recompose, true)
        .await
        .unwrap();
    let listed = ai.feature_configs(h.dir()).await.unwrap();

    assert_eq!(kind_of(unset), ErrorKind::InvalidRequest);
    assert_eq!((off.enabled, off.available), (false, false));
    assert_eq!(kind_of(refused), ErrorKind::AiNotConfigured);
    assert_eq!((on.enabled, on.available), (true, true));
    let flags: Vec<_> = listed
        .iter()
        .map(|s| (s.feature, s.enabled, s.available))
        .collect();
    assert_eq!(
        flags,
        [
            (AiFeature::GenerateCommit, false, false),
            (AiFeature::Recompose, true, true),
            (AiFeature::ConflictFix, true, false),
            (AiFeature::ExplainChanges, false, false),
            (AiFeature::ExplainCommit, false, false),
            (AiFeature::ComposeCommits, false, false),
            (AiFeature::StashMessage, false, false),
            (AiFeature::ComposePullRequest, false, false),
        ]
    );
}

#[tokio::test]
async fn resetting_a_feature_restores_the_default_prompt_and_turns_it_off() {
    let h = Harness::new();
    let fake = model_list_fake();
    let ai = h.ai();
    let id = endpoint_provider(&h, &ai, &fake, "Local").await;
    ai.set_feature(
        h.dir(),
        config(
            AiFeature::Recompose,
            &id,
            "listed-model",
            "Custom {context}",
        ),
    )
    .await
    .unwrap();

    let reset = ai
        .reset_feature(h.dir(), AiFeature::Recompose)
        .await
        .unwrap();
    let refused = ai.resolve(h.dir(), AiFeature::Recompose).await.unwrap_err();

    assert_eq!(reset.config, None);
    assert_eq!((reset.enabled, reset.available), (false, false));
    assert!(reset.default_prompt_template.contains("regroup"));
    assert_eq!(kind_of(refused), ErrorKind::AiNotConfigured);
}

#[tokio::test]
async fn removing_a_provider_leaves_the_override_visible_and_unavailable() {
    let h = Harness::new();
    let fake = model_list_fake();
    let ai = h.ai_at(Endpoints::default());
    let id = endpoint_provider(&h, &ai, &fake, "Local").await;
    ai.set_feature(
        h.dir(),
        config(AiFeature::Recompose, &id, "listed-model", "{context}"),
    )
    .await
    .unwrap();
    let other = ai
        .add(h.dir(), keyed_input(ProviderKind::Openrouter, "OR", "k"))
        .await
        .unwrap()
        .config
        .id;
    yforge_core::ai_feature_config_set(
        h.dir(),
        &config(AiFeature::ConflictFix, &other, "m", "{context}"),
    )
    .unwrap();

    ai.remove(h.dir(), &id).await.unwrap();

    let listed = ai.feature_configs(h.dir()).await.unwrap();
    let configured: Vec<_> = listed
        .iter()
        .filter_map(|summary| {
            summary
                .config
                .as_ref()
                .map(|c| (c.feature, c.provider_id.clone()))
        })
        .collect();
    assert_eq!(
        configured,
        [(AiFeature::Recompose, id), (AiFeature::ConflictFix, other)]
    );
    assert!(
        !listed
            .iter()
            .find(|entry| entry.feature == AiFeature::Recompose)
            .unwrap()
            .available
    );
}

#[tokio::test]
async fn defaults_only_reroute_inheriting_tools_and_preserve_override_and_prompt() {
    use yforge_core::AiModelSelection;
    let h = Harness::new();
    let first = model_list_fake();
    let second = model_list_fake();
    let ai = h.ai();
    let old = endpoint_provider(&h, &ai, &first, "Original").await;
    let new = endpoint_provider(&h, &ai, &second, "Replacement").await;
    let selection = |id: &str| AiModelSelection {
        provider_id: id.into(),
        model_id: "listed-model".into(),
    };

    ai.set_feature(
        h.dir(),
        config(
            AiFeature::Recompose,
            &old,
            "listed-model",
            "Custom {context}",
        ),
    )
    .await
    .unwrap();
    ai.set_default_model(h.dir(), Some(selection(&old)))
        .await
        .unwrap();
    for feature in AiFeature::ALL {
        assert_eq!(ai.resolve(h.dir(), feature).await.unwrap().config.id, old);
    }
    ai.set_default_model(h.dir(), Some(selection(&new)))
        .await
        .unwrap();

    let ai = h.ai();
    for feature in AiFeature::ALL {
        let routed = if feature == AiFeature::Recompose {
            &old
        } else {
            &new
        };
        assert_eq!(
            &ai.resolve(h.dir(), feature).await.unwrap().config.id,
            routed
        );
    }
    ai.enable_feature(h.dir(), AiFeature::Recompose, false)
        .await
        .unwrap();
    let inherited = ai
        .set_feature(
            h.dir(),
            config(AiFeature::Recompose, "", "", "Custom {context}"),
        )
        .await
        .unwrap();
    assert_eq!(inherited.effective, Some(selection(&new)));
    assert!(!inherited.enabled);
    assert_eq!(
        inherited.config.unwrap().prompt_template,
        "Custom {context}"
    );
    assert!(ai.resolve(h.dir(), AiFeature::Recompose).await.is_err());
    ai.enable_feature(h.dir(), AiFeature::Recompose, true)
        .await
        .unwrap();
    assert_eq!(
        ai.resolve(h.dir(), AiFeature::Recompose)
            .await
            .unwrap()
            .config
            .id,
        new
    );

    ai.set_feature(
        h.dir(),
        config(
            AiFeature::Recompose,
            &old,
            "listed-model",
            "Custom {context}",
        ),
    )
    .await
    .unwrap();
    ai.remove(h.dir(), &old).await.unwrap();
    assert!(ai
        .resolve(h.dir(), AiFeature::Recompose)
        .await
        .unwrap_err()
        .to_string()
        .contains("removed"));
    ai.remove(h.dir(), &new).await.unwrap();
    assert!(ai
        .resolve(h.dir(), AiFeature::GenerateCommit)
        .await
        .unwrap_err()
        .to_string()
        .contains("removed"));
}

#[tokio::test]
async fn a_persisted_context_override_blocks_oversize_input_and_effort_reaches_the_request() {
    use yforge_core::AiModelSelection;
    let h = Harness::new();
    let fake = HttpFake::start(|request| {
        if request.path.ends_with("/models") {
            Reply::ok(&json!({"data": [{"id": "reasoning", "context_window": 8192, "supported_reasoning_efforts": ["low", "high"]}]}).to_string())
        } else {
            Reply::ok(&common::chat_reply(GOOD))
        }
    });
    let ai = h.ai();
    let provider = endpoint_provider(&h, &ai, &fake, "Local").await;
    ai.set_default_model(
        h.dir(),
        Some(AiModelSelection {
            provider_id: provider,
            model_id: "reasoning".into(),
        }),
    )
    .await
    .unwrap();
    let mut settings = config(AiFeature::GenerateCommit, "", "", "Write {context}");
    settings.context_window = Some(512);
    settings.reasoning_effort = Some("high".into());
    ai.set_feature(h.dir(), settings.clone()).await.unwrap();

    let ai = h.ai();
    let selection = ai
        .resolve(h.dir(), AiFeature::GenerateCommit)
        .await
        .unwrap();
    let mut context = commit_context();
    context.diff = "x".repeat(1000);
    let result = ai
        .commit_message(&selection, &context, &CancelToken::new())
        .await
        .unwrap_err();
    assert!(result.to_string().contains("512-token context window"));
    assert!(fake
        .requests()
        .iter()
        .all(|request| request.method == "GET"));

    settings.context_window = None;
    ai.set_feature(h.dir(), settings.clone()).await.unwrap();
    let selection = ai
        .resolve(h.dir(), AiFeature::GenerateCommit)
        .await
        .unwrap();
    ai.commit_message(&selection, &context, &CancelToken::new())
        .await
        .unwrap();
    let request = fake
        .requests()
        .into_iter()
        .find(|request| request.method == "POST")
        .unwrap();
    let sent: Value = serde_json::from_str(&request.body).unwrap();
    assert_eq!(sent["model"], "reasoning");
    assert_eq!(sent["reasoning_effort"], "high");

    settings.reasoning_effort = Some("medium".into());
    assert!(ai
        .set_feature(h.dir(), settings)
        .await
        .unwrap_err()
        .to_string()
        .contains("does not support"));
}

#[tokio::test]
async fn reasoning_effort_uses_each_native_request_shape() {
    use yforge_core::AiModelSelection;
    for kind in [
        ProviderKind::Chatgpt,
        ProviderKind::Claude,
        ProviderKind::Openrouter,
    ] {
        let h = Harness::new();
        let fake = HttpFake::start(move |request| {
            if request.path.split('?').next().unwrap().ends_with("/models") {
                return Reply::ok(&json!({"data":[{"id":"reasoning","supported_reasoning_efforts":["high"],"context_window":32000}]}).to_string());
            }
            Reply::ok(&match kind {
                ProviderKind::Chatgpt => common::responses_reply(GOOD),
                ProviderKind::Claude => common::messages_reply(GOOD),
                _ => common::chat_reply(GOOD),
            })
        });
        let ai = h.ai_at(Endpoints {
            openai_api: fake.url.clone(),
            anthropic_api: fake.url.clone(),
            openrouter_api: fake.url.clone(),
            ..Endpoints::default()
        });
        let id = ai
            .add(h.dir(), keyed_input(kind, "Test provider", "fixture"))
            .await
            .unwrap()
            .config
            .id;
        ai.set_default_model(
            h.dir(),
            Some(AiModelSelection {
                provider_id: id,
                model_id: "reasoning".into(),
            }),
        )
        .await
        .unwrap();
        let mut settings = config(AiFeature::GenerateCommit, "", "", "Write {context}");
        settings.reasoning_effort = Some("high".into());
        ai.set_feature(h.dir(), settings).await.unwrap();
        let selected = ai
            .resolve(h.dir(), AiFeature::GenerateCommit)
            .await
            .unwrap();
        ai.commit_message(&selected, &commit_context(), &CancelToken::new())
            .await
            .unwrap();
        let sent = fake
            .requests()
            .into_iter()
            .find(|request| request.method == "POST")
            .unwrap();
        let body: Value = serde_json::from_str(&sent.body).unwrap();
        match kind {
            ProviderKind::Claude => {
                assert_eq!(body["thinking"]["type"], "adaptive");
                assert_eq!(body["output_config"]["effort"], "high");
            }
            _ => assert_eq!(body["reasoning"]["effort"], "high"),
        }
    }
}

#[tokio::test]
async fn a_model_removed_from_the_catalog_leaves_the_default_unavailable() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use yforge_core::AiModelSelection;
    let h = Harness::new();
    let removed = Arc::new(AtomicBool::new(false));
    let server_state = Arc::clone(&removed);
    let fake = HttpFake::start(move |request| {
        assert_eq!(request.method, "GET");
        let id = if server_state.load(Ordering::SeqCst) {
            "different-model"
        } else {
            "original-model"
        };
        Reply::ok(&json!({"data":[{"id":id}]}).to_string())
    });
    let ai = h.ai();
    let provider = endpoint_provider(&h, &ai, &fake, "Local").await;
    let selected = AiModelSelection {
        provider_id: provider.clone(),
        model_id: "original-model".into(),
    };
    ai.set_default_model(h.dir(), Some(selected.clone()))
        .await
        .unwrap();
    removed.store(true, Ordering::SeqCst);
    ai.models(h.dir(), &provider).await.unwrap();
    let tools = ai.feature_configs(h.dir()).await.unwrap();
    assert!(tools
        .iter()
        .all(|tool| !tool.available && tool.effective.as_ref() == Some(&selected)));
    assert!(ai
        .resolve(h.dir(), AiFeature::GenerateCommit)
        .await
        .unwrap_err()
        .to_string()
        .contains("original-model"));
}

#[tokio::test]
async fn model_defaults_survive_reload_and_apply_only_to_tools_using_that_model() {
    use yforge_core::{AiModelSelection, AiModelSettings};

    let h = Harness::new();
    let fake = HttpFake::start(|request| {
        if request.path.ends_with("/models") {
            Reply::ok(&json!({"data": [
                {"id": "shared", "context_window": 8192, "supported_reasoning_efforts": ["low", "high"]},
                {"id": "other", "context_window": 8192}
            ]}).to_string())
        } else {
            Reply::ok(&common::chat_reply(GOOD))
        }
    });
    let ai = h.ai();
    let provider = endpoint_provider(&h, &ai, &fake, "Local").await;
    let shared = AiModelSelection {
        provider_id: provider.clone(),
        model_id: "shared".into(),
    };
    let other = AiModelSelection {
        provider_id: provider.clone(),
        model_id: "other".into(),
    };
    ai.set_default_model(h.dir(), Some(shared.clone()))
        .await
        .unwrap();
    let defaults = AiModelSettings {
        context_window: Some(512),
        reasoning_effort: Some("low".into()),
    };
    ai.set_model_settings(h.dir(), shared.clone(), defaults.clone())
        .await
        .unwrap();

    let ai = h.ai();
    ai.reconnect_key(
        h.dir(),
        &provider,
        Some("local-test-key"),
        &CancelToken::new(),
    )
    .await
    .unwrap();
    ai.models(h.dir(), &provider).await.unwrap();
    assert_eq!(
        ai.model_settings(h.dir(), shared.clone()).await.unwrap(),
        defaults
    );
    assert_eq!(
        ai.model_settings(h.dir(), other.clone()).await.unwrap(),
        AiModelSettings::default()
    );

    let mut context = commit_context();
    context.diff = "x".repeat(1000);
    for feature in [AiFeature::GenerateCommit, AiFeature::Recompose] {
        let effective = ai.resolve(h.dir(), feature).await.unwrap();
        assert_eq!(effective.model, "shared");
        let error = ai
            .commit_message(&effective, &context, &CancelToken::new())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("512-token context window"));
    }

    let mut tool = config(AiFeature::GenerateCommit, "", "", "Write {context}");
    tool.context_window = Some(4096);
    tool.reasoning_effort = Some("high".into());
    ai.set_feature(h.dir(), tool.clone()).await.unwrap();
    let effective = ai.resolve(h.dir(), tool.feature).await.unwrap();
    ai.commit_message(&effective, &context, &CancelToken::new())
        .await
        .unwrap();

    ai.set_model_settings(
        h.dir(),
        shared,
        AiModelSettings {
            context_window: None,
            ..defaults
        },
    )
    .await
    .unwrap();
    tool.context_window = None;
    tool.reasoning_effort = None;
    ai.set_feature(h.dir(), tool.clone()).await.unwrap();
    let effective = ai.resolve(h.dir(), tool.feature).await.unwrap();
    ai.commit_message(&effective, &context, &CancelToken::new())
        .await
        .unwrap();

    ai.set_default_model(h.dir(), Some(other)).await.unwrap();
    let effective = ai.resolve(h.dir(), tool.feature).await.unwrap();
    ai.commit_message(&effective, &context, &CancelToken::new())
        .await
        .unwrap();

    let sent: Vec<Value> = fake
        .requests()
        .iter()
        .filter(|request| request.method == "POST")
        .map(|request| serde_json::from_str(&request.body).unwrap())
        .collect();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[0]["reasoning_effort"], "high");
    assert_eq!(sent[1]["model"], "shared");
    assert_eq!(sent[1]["reasoning_effort"], "low");
    assert_eq!(sent[2]["model"], "other");
    assert!(sent[2].get("reasoning_effort").is_none());
}
