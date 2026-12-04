import { useMutation, useQueryClient } from "@tanstack/solid-query";
import { useQuery } from "../state/query";
import { createEffect, createSignal, Show } from "solid-js";
import type { AiModelSelection } from "../ipc/bindings/AiModelSelection";
import type { ProviderSummary } from "../ipc/bindings/ProviderSummary";
import { client } from "../ipc/client";
import { featureFailure } from "../state/aiFeatures";
import { aiKeys } from "../state/queryKeys";
import { AiModelDefaults } from "./AiModelDefaults";
import { AiModelPicker } from "./AiModelPicker";

export function AiDefaultModel(props: { providers: readonly ProviderSummary[] }) {
  const queryClient = useQueryClient();
  const defaults = useQuery(() => ({ queryKey: aiKeys.defaultModel, queryFn: () => client.aiDefaultModel() }));
  const [provider, setProvider] = createSignal("");
  const [model, setModel] = createSignal("");
  createEffect(() => {
    const selection = defaults.data;
    setProvider(selection?.provider_id ?? "");
    setModel(selection?.model_id ?? "");
  });
  const save = useMutation(() => ({
    mutationFn: (selection: AiModelSelection | null) => client.aiDefaultModelSet(selection),
    onSuccess: (selection) => {
      queryClient.setQueryData(aiKeys.defaultModel, selection);
      return queryClient.invalidateQueries({ queryKey: aiKeys.features });
    },
  }));
  const problem = () => {
    const selection = defaults.data;
    if (selection == null) return undefined;
    const provider = props.providers.find((entry) => entry.config.id === selection.provider_id);
    return provider === undefined ? "Choose a replacement for the removed default provider."
      : provider.status.kind === "ready" ? undefined : `Reconnect ${provider.config.name} in Providers.`;
  };
  return (
    <section class="ai-settings-section" aria-label="Defaults">
      <h3>Defaults</h3>
      <div class="feature-card">
        <div class="feature-head">
          <h4>Default AI model</h4>
          <Show when={defaults.data != null}>
            <button type="button" class="btn sm" disabled={save.isPending} onClick={() => save.mutate(null)}>Clear default</button>
          </Show>
        </div>
        <AiModelPicker label="Default AI" providerId={provider()} modelId={model()} providers={props.providers} disabled={save.isPending}
          onProvider={(id) => { setProvider(id); setModel(""); }}
          onModel={(id) => { setModel(id); save.mutate({ provider_id: provider(), model_id: id }); }} />
        <Show when={problem()}>{(text) => <p class="field-note">{text()}</p>}</Show>
        <Show when={save.error ?? defaults.error}>{(error) => <p class="field-note error" role="alert">{featureFailure(error())}</p>}</Show>
      </div>
      <AiModelDefaults providers={props.providers} {...(defaults.data == null ? {} : { defaultModel: defaults.data })} />
    </section>
  );
}
