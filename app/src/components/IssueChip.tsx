import { For, Show } from "solid-js";
import type { JiraIssueLookup } from "../ipc/bindings/JiraIssueLookup";
import { chipTitle } from "../state/jiraModel";
import { Icon } from "./Icon";
import { tip } from "./Tooltip";

export function IssueChip(props: {
  issueKey: string;
  lookup: JiraIssueLookup | undefined;
  onSelect?: (key: string) => void;
}) {
  const normalizedKey = () => props.issueKey.trim().toUpperCase();
  const title = () => chipTitle(normalizedKey(), props.lookup);
  return (
    <Show
      when={props.onSelect}
      fallback={
        <span class="chip key" {...tip(title(), undefined, title())}>
          <Icon name="issue" size={14} />
          <span class="mono">{normalizedKey()}</span>
        </span>
      }
    >
      {(onSelect) => (
        <button
          type="button"
          class="chip key"
          {...tip(title(), undefined, title())}
          onClick={(event) => {
            event.stopPropagation();
            onSelect()(normalizedKey());
          }}
        >
          <Icon name="issue" size={14} />
          <span class="mono">{normalizedKey()}</span>
        </button>
      )}
    </Show>
  );
}

export function IssueChips(props: {
  keys: readonly string[];
  lookup: (key: string) => JiraIssueLookup | undefined;
  onSelect?: (key: string) => void;
}) {
  return (
    <For each={props.keys}>
      {(key) => <IssueChip issueKey={key} lookup={props.lookup(key)} onSelect={props.onSelect} />}
    </For>
  );
}
