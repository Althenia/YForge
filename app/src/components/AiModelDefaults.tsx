import { useMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, Show } from "solid-js";
import type { AiModelSelection } from "../ipc/bindings/AiModelSelection";
import type { AiModelSettings } from "../ipc/bindings/AiModelSettings";
import type { ProviderSummary } from "../ipc/bindings/ProviderSummary";
import { client } from "../ipc/client";
import { featureFailure, modelSettingsOptions } from "../state/aiFeatures";
import { modelsOptions } from "../state/aiProviders";
import { useQuery } from "../state/query";
import { aiKeys } from "../state/queryKeys";
import { AiModelPicker } from "./AiModelPicker";
import { Select } from "./Select";
import { TextSetting } from "./TextSetting";

function ModelSettings(props: { selection: AiModelSelection }) {
  const contextId = createUniqueId();
  const queryClient = useQueryClient();
  const settings = useQuery(() => modelSettingsOptions(props.selection));
  const models = useQuery(() => modelsOptions(props.selection.provider_id));
  const model = () => models.data?.find((entry) => entry.id === props.selection.model_id);
  const [inputError, setInputError] = createSignal("");
  const save = useMutation(() => ({
    mutationFn: (value: AiModelSettings) => client.aiModelSettingsSet(props.selection, value),
    onSuccess: (value) => {
      queryClient.setQueryData(aiKeys.modelSettings(props.selection.provider_id, props.selection.model_id), value);
      return queryClient.invalidateQueries({ queryKey: aiKeys.features });
    },
  }));
  const failure = () => inputError() || ((save.error ?? settings.error) == null ? "" : featureFailure(save.error ?? settings.error));
  function setWindow(text: string) {
    const value = Number(text);
    if (text !== "" && (!/^\d+$/.test(text) || value < 512 || value > 16_000_000)) {
      setInputError("Enter a context window between 512 and 16,000,000 tokens.");
      return;
    }
    setInputError("");
    const next = { ...settings.data };
    if (text === "") delete next.context_window;
    else next.context_window = value;
    save.mutate(next);
  }
  const availableEfforts = () => model()?.reasoning_efforts ?? [];
  const effortOptions = () => {
    const options = availableEfforts().map((effort) => ({ value: effort, label: effort }));
    const saved = settings.data?.reasoning_effort;
    if (saved !== undefined && !availableEfforts().includes(saved)) options.push({ value: saved, label: `${saved} (unavailable)` });
    return [{ value: "provider-default", label: "Provider default" }, ...options];
  };
  return (
    <>
      <Show when={settings.isSuccess}>
        <div class="feature-grid">
          <div class="field">
            <label class="field-label" for={contextId}>Context window</label>
            <span class="field-row">
              <TextSetting id={contextId} label="Model default context window" value={String(settings.data?.context_window ?? "")}
                placeholder={String(model()?.context_window ?? "Automatic")} disabled={save.isPending} onCommit={setWindow} />
              <button type="button" class="btn" disabled={settings.data?.context_window === undefined || save.isPending}
                onClick={() => setWindow("")}>Reset model window</button>
            </span>
            <span class="field-note">{model()?.context_window === undefined ? "Provider limit unknown" : `Detected ${model()?.context_window?.toLocaleString()} tokens`}</span>
          </div>
          <div class="field">
            <span class="field-label">Reasoning effort</span>
            <Select label="Model default reasoning effort" value={settings.data?.reasoning_effort ?? "provider-default"} options={effortOptions()}
              disabled={save.isPending || effortOptions().length === 1} disabledReason="No supported reasoning settings reported for this model"
              onChange={(value) => {
                const next = { ...settings.data };
                if (value === "provider-default") delete next.reasoning_effort;
                else next.reasoning_effort = value;
                save.mutate(next);
              }} />
          </div>
        </div>
      </Show>
      <Show when={failure()}>{(message) => <p class="field-note error" role="alert">{message()}</p>}</Show>
    </>
  );
}

export function AiModelDefaults(props: { providers: readonly ProviderSummary[]; defaultModel?: AiModelSelection }) {
  const [edited, setEdited] = createSignal<AiModelSelection>();
  const [chosenProvider, setChosenProvider] = createSignal<string>();
  const selection = () => edited() ?? (chosenProvider() === undefined ? props.defaultModel : undefined);
  const provider = () => chosenProvider() ?? selection()?.provider_id ?? "";
  return (
    <div class="feature-card">
      <h4>Model settings</h4>
      <p class="setting-note">Context window and reasoning effort apply to every tool using this provider and model, unless the tool overrides them.</p>
      <AiModelPicker label="Model settings" providerId={provider()} modelId={selection()?.model_id ?? ""} providers={props.providers}
        onProvider={(id) => { setChosenProvider(id); setEdited(undefined); }}
        onModel={(id) => setEdited({ provider_id: provider(), model_id: id })} />
      <Show when={selection()} keyed>{(current) => <ModelSettings selection={current} />}</Show>
    </div>
  );
}
