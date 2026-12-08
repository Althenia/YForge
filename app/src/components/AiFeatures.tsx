import { useMutation, useQueryClient } from "@tanstack/solid-query";
import { useQuery } from "../state/query";
import { createEffect, createSignal, createUniqueId, For, Show } from "solid-js";
import type { AiFeature } from "../ipc/bindings/AiFeature";
import type { AiFeatureSummary } from "../ipc/bindings/AiFeatureSummary";
import type { ProviderSummary } from "../ipc/bindings/ProviderSummary";
import { client } from "../ipc/client";
import { CONTEXT_TOKEN, FEATURE_BLURBS, FEATURE_ORDER, FEATURE_TITLES, featureDraft, featureFailure, featureProblems, featureSwitchReason, featuresOptions, modelSettingsOptions, type FeatureDraft } from "../state/aiFeatures";
import { modelsOptions, providersOptions } from "../state/aiProviders";
import { aiKeys } from "../state/queryKeys";
import { AiModelPicker } from "./AiModelPicker";
import { Icon } from "./Icon";
import { Select } from "./Select";
import { Switch } from "./Switch";
import { TextArea } from "./TextArea";

function FeatureCard(props: { feature: AiFeature; summary: AiFeatureSummary | undefined; providers: readonly ProviderSummary[] }) {
  const contextId = createUniqueId();
  const queryClient = useQueryClient();
  const [draft, setDraft] = createSignal(featureDraft(props.summary));
  const [override, setOverride] = createSignal(Boolean(props.summary?.config?.provider_id));
  const [contextText, setContextText] = createSignal(String(draft().contextWindow ?? ""));
  const [failure, setFailure] = createSignal<string | undefined>();
  const [savedNote, setSavedNote] = createSignal(false);
  let loaded: string | undefined;
  function load(summary: AiFeatureSummary | undefined) {
    const next = featureDraft(summary);
    setDraft(next);
    setOverride(next.providerId !== "");
    setContextText(String(next.contextWindow ?? ""));
  }
  createEffect(() => {
    const summary = props.summary;
    const signature = JSON.stringify([summary?.config, summary?.default_prompt_template]);
    if (signature !== loaded) {
      loaded = signature;
      load(summary);
    }
  });
  const effective = () => props.summary?.effective ?? (props.summary?.config?.provider_id ? props.summary.config : undefined);
  const effectiveProvider = () => props.providers.find((entry) => entry.config.id === effective()?.provider_id);
  const models = useQuery(() => modelsOptions(effectiveProvider()?.config.id ?? ""));
  const modelDefaults = useQuery(() => modelSettingsOptions(effective()));
  const defaultWindow = () => modelDefaults.data?.context_window ?? model()?.context_window;
  const model = () => models.data?.find((entry) => entry.id === effective()?.model_id);
  const efforts = () => model()?.reasoning_efforts ?? [];
  const effortOptions = () => {
    const supported = efforts().map((effort) => ({ value: effort, label: effort }));
    const saved = draft().reasoningEffort;
    if (saved !== undefined && !efforts().includes(saved)) supported.push({ value: saved, label: `${saved} (unavailable)` });
    return [{ value: "provider-default", label: modelDefaults.data?.reasoning_effort === undefined ? "Use model default" : `Use model default · ${modelDefaults.data.reasoning_effort}` }, ...supported];
  };
  const refresh = () => queryClient.invalidateQueries({ queryKey: aiKeys.features });
  const save = useMutation(() => ({
    scope: { id: `ai-config:${props.feature}` },
    mutationFn: (next: FeatureDraft) => client.aiFeatureConfigSet(props.feature, next.providerId, next.modelId.trim(), next.promptTemplate, next.contextWindow, next.reasoningEffort),
    onSuccess: refresh,
  }));
  const persist = async (next: FeatureDraft) => {
    const problems = featureProblems(next);
    if (override() && (problems.providerId !== undefined || problems.modelId !== undefined)) return;
    setSavedNote(false);
    if (problems.promptTemplate !== undefined) {
      setFailure(`Not saved: ${problems.promptTemplate}`);
      return;
    }
    const current = props.summary?.config;
    if (current?.provider_id === next.providerId && current.model_id === next.modelId.trim() && current.prompt_template === next.promptTemplate
      && current.context_window === next.contextWindow && current.reasoning_effort === next.reasoningEffort) return;
    if (current == null && next.providerId === "" && next.promptTemplate === props.summary?.default_prompt_template
      && next.contextWindow === undefined && next.reasoningEffort === undefined) return;
    setFailure(undefined);
    try {
      await save.mutateAsync(next);
      setSavedNote(true);
    } catch (error) {
      setFailure(`Not saved: ${featureFailure(error) ?? ""}`);
    }
  };
  const inherit = () => {
    setOverride(false);
    const next = { ...draft(), providerId: "", modelId: "" };
    setDraft(next);
    void persist(next);
  };
  const saveContext = (text: string) => {
    if (text !== "" && (!/^\d+$/.test(text) || Number(text) < 512 || Number(text) > 16_000_000)) {
      setFailure("Enter a context window between 512 and 16,000,000 tokens.");
      return;
    }
    const next = { ...draft(), contextWindow: text === "" ? undefined : Number(text) };
    setContextText(text);
    setDraft(next);
    void persist(next);
  };
  const reset = useMutation(() => ({ mutationFn: () => client.aiFeatureConfigReset(props.feature), onSuccess: refresh }));
  const toggle = useMutation(() => ({ mutationFn: (enabled: boolean) => client.aiFeatureConfigEnable(props.feature, enabled), onSuccess: refresh }));
  const enabled = () => props.summary?.enabled === true;
  const switchReason = () => featureSwitchReason(props.summary);
  const run = async (action: () => Promise<AiFeatureSummary>) => {
    setFailure(undefined);
    try {
      await action();
    } catch (error) {
      setFailure(featureFailure(error));
    }
  };

  return (
    <section class="feature-card" aria-label={FEATURE_TITLES[props.feature]}>
      <div class="feature-head">
        <div class="provider-head-text">
          <strong>{FEATURE_TITLES[props.feature]}</strong>
          <span class="setting-note">{FEATURE_BLURBS[props.feature]}</span>
        </div>
        <span class="feature-switch">
          <Switch
            label={`Use AI for ${FEATURE_TITLES[props.feature]}`}
            checked={enabled()}
            disabled={switchReason() !== undefined || toggle.isPending}
            disabledReason={switchReason()}
            onChange={(next) => void run(() => toggle.mutateAsync(next))}
          />
          <span class="setting-title">{enabled() ? "On" : "Off"}</span>
        </span>
      </div>
      <Show when={switchReason()}>{(reason) => <p class="setting-note">{reason()}</p>}</Show>
      <Show when={props.summary?.unavailable_reason}>{(reason) => <p class="setting-note">{reason()}</p>}</Show>
      <Show when={enabled() && props.summary?.available === false && props.summary?.unavailable_reason === undefined}>
        <p class="setting-note">The action stays hidden until this feature's provider is ready.</p>
      </Show>
      <div class="feature-routing">
        <div class="radio-row" role="group" aria-label={`${FEATURE_TITLES[props.feature]} model selection`}>
          <button type="button" class="btn sm" classList={{ primary: !override() }} aria-pressed={!override()} disabled={save.isPending} onClick={inherit}>Use default</button>
          <button type="button" class="btn sm" classList={{ primary: override() }} aria-pressed={override()} disabled={save.isPending} onClick={() => setOverride(true)}>Override</button>
        </div>
        <Show when={effective()}>
          {(selection) => <p class="field-note">
            Effective model: {effectiveProvider()?.config.name ?? "Removed provider"} · {model()?.display_name ?? selection().model_id}
          </p>}
        </Show>
      </div>
      <Show when={override()}>
        <AiModelPicker label={FEATURE_TITLES[props.feature]} providerId={draft().providerId} modelId={draft().modelId} providers={props.providers}
          disabled={save.isPending}
          onProvider={(value) => setDraft({ ...draft(), providerId: value, modelId: "" })}
          onModel={(value) => {
            const next = { ...draft(), modelId: value };
            setDraft(next);
            void persist(next);
          }} />
      </Show>
      <div class="feature-grid">
        <div class="field">
          <label class="field-label" for={contextId}>Context window override</label>
          <span class="field-row">
            <span class="input">
              <input id={contextId} type="text" inputmode="numeric" aria-label={`${FEATURE_TITLES[props.feature]} context window`}
                placeholder={defaultWindow() === undefined ? "Automatic" : String(defaultWindow())}
                value={contextText()} onInput={(event) => setContextText(event.currentTarget.value)}
                onBlur={() => saveContext(contextText())} />
            </span>
            <button type="button" class="btn" disabled={draft().contextWindow === undefined || save.isPending} onClick={() => saveContext("")}>Reset window</button>
          </span>
          <span class="field-note">
            {defaultWindow() === undefined ? "Automatic uses the provider limit when available." : `Inherited window: ${defaultWindow()?.toLocaleString()} tokens.`}
          </span>
        </div>
        <div class="field">
          <span class="field-label">Reasoning effort override</span>
          <Select label={`${FEATURE_TITLES[props.feature]} reasoning effort`}
            value={draft().reasoningEffort ?? "provider-default"} options={effortOptions()}
            disabled={save.isPending || (efforts().length === 0 && draft().reasoningEffort === undefined)}
            disabledReason="No supported reasoning settings reported for this model"
            onChange={(value) => {
              const next = { ...draft(), reasoningEffort: value === "provider-default" ? undefined : value };
              setDraft(next);
              void persist(next);
            }} />
        </div>
      </div>
      <label class="field">
        <span class="field-label">Prompt</span>
        <TextArea
          label={`${FEATURE_TITLES[props.feature]} prompt`}
          value={draft().promptTemplate}
          minRows={5}
          maxRows={14}
          invalid={failure()?.includes(CONTEXT_TOKEN) === true}
          onInput={(value) => setDraft({ ...draft(), promptTemplate: value })}
          onBlur={() => void persist(draft())}
        />
        <span class="field-note">Keep <code>{CONTEXT_TOKEN}</code> where YForge inserts the repository content.</span>
      </label>
      <div class="feature-footer">
        <Show when={savedNote() && failure() === undefined}>
          <span class="field-note" role="status">
            <Icon name="check" size={14} />
            Saved
          </span>
        </Show>
        <button
          type="button"
          class="btn"
          disabled={reset.isPending}
          onClick={() => {
            setFailure(undefined);
            setSavedNote(false);
            void reset.mutateAsync().then(
              (summary) => load(summary),
              (error: unknown) => setFailure(featureFailure(error)),
            );
          }}
        >
          <Icon name="undo" size={14} />
          Reset to default
        </button>
      </div>
      <Show when={failure()}>{(text) => <p class="field-note error" role="alert">{text()}</p>}</Show>
    </section>
  );
}

export function AiFeatures() {
  const providers = useQuery(providersOptions);
  const features = useQuery(featuresOptions);
  const byFeature = (feature: AiFeature) => (features.data ?? []).find((entry) => entry.feature === feature);

  return (
    <section class="ai-settings-section" aria-label="Per-feature AI">
      <h3>Per-feature settings</h3>
      <p class="setting-note">Use the default model or choose a different provider and model for a tool. Each tool keeps its own prompt and controls.</p>
      <For each={FEATURE_ORDER}>
        {(feature) => (
          <FeatureCard feature={feature} summary={byFeature(feature)} providers={providers.data ?? []} />
        )}
      </For>
    </section>
  );
}
