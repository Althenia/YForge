import { useQuery } from "../state/query";
import { Show } from "solid-js";
import type { ProviderSummary } from "../ipc/bindings/ProviderSummary";
import { featureFailure } from "../state/aiFeatures";
import { modelsOptions } from "../state/aiProviders";
import { Icon } from "./Icon";
import { Select } from "./Select";
import { tip } from "./Tooltip";

export function AiModelPicker(props: {
  label: string;
  providerId: string;
  modelId: string;
  providers: readonly ProviderSummary[];
  onProvider: (id: string) => void;
  onModel: (id: string) => void;
  disabled?: boolean;
}) {
  const models = useQuery(() => modelsOptions(props.providerId));
  const providerOptions = () => {
    const options = props.providers.map((entry) => ({ value: entry.config.id, label: entry.config.name }));
    if (props.providerId !== "" && !options.some((entry) => entry.value === props.providerId)) {
      options.unshift({ value: props.providerId, label: "Removed provider" });
    }
    return options;
  };
  const modelOptions = () => {
    const options = (models.data ?? []).map((entry) => ({
      value: entry.id,
      label: entry.display_name,
      hint: entry.context_window == null ? undefined : `${entry.context_window.toLocaleString()} tokens`,
    }));
    if (props.modelId !== "" && !options.some((entry) => entry.value === props.modelId)) {
      options.unshift({ value: props.modelId, label: props.modelId, hint: models.isSuccess && !models.isFetching ? "Unavailable" : undefined });
    }
    return options;
  };

  return (
    <>
      <div class="feature-grid">
        <label class="field">
          <span class="field-label">Provider</span>
          <Select label={`${props.label} provider`} value={props.providerId} options={providerOptions()}
            placeholder="Choose…" disabled={props.disabled} onChange={props.onProvider} />
        </label>
        <label class="field">
          <span class="field-label">Model</span>
          <span class="field-row">
            <Select label={`${props.label} model`} value={props.modelId} options={modelOptions()}
              placeholder={models.isFetching ? "Loading models…" : "Choose a model…"}
              disabled={props.providerId === "" || props.disabled} disabledReason={props.providerId === "" ? "Choose a provider first" : undefined}
              onChange={props.onModel} />
            <button type="button" class="icon-btn" {...tip("Reload models")} aria-busy={models.isFetching}
              disabled={props.providerId === "" || models.isFetching || props.disabled} onClick={() => void models.refetch()}>
              <Icon name="sync" size={16} />
            </button>
          </span>
        </label>
      </div>
      <Show when={models.error}>{(error) => <p class="field-note error">{featureFailure(error())}</p>}</Show>
      <Show when={models.isSuccess && (models.data ?? []).length === 0}>
        <p class="field-note">The provider listed no models. Check the provider account, then reload.</p>
      </Show>
    </>
  );
}
