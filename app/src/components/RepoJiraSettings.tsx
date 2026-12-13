import { useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import type { JiraBoard } from "../ipc/bindings/JiraBoard";
import type { JiraConnection } from "../ipc/bindings/JiraConnection";
import { client } from "../ipc/client";
import { useQuery } from "../state/query";
import { settingAnchor } from "../state/settingsSearch";
import { Icon } from "./Icon";
import { Select } from "./Select";
import { SettingRow } from "./SettingRow";

const message = (failure: unknown): string => (failure instanceof Error ? failure.message : String(failure));

const DEFAULT_BRANCH_TEMPLATE = "{key}-{slug}";
const DEFAULT_AUTO_TRANSITION = "In Progress";

const parseProjectKeys = (raw: string): string[] => {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[,\s]+/)) {
    const key = part.trim().toUpperCase();
    if (key !== "" && !seen.has(key)) {
      seen.add(key);
      out.push(key);
    }
  }
  return out;
};

export function RepoJiraSettings(props: { path: string; onOpenConnections?: () => void }) {
  const queryClient = useQueryClient();
  const connections = useQuery(() => ({
    queryKey: ["jira", "connections"] as const,
    queryFn: () => client.jiraConnectionsList(),
  }));
  const binding = useQuery(() => ({
    queryKey: ["jira", "repo-binding", props.path] as const,
    queryFn: () => client.jiraRepoBindingGet(props.path),
  }));

  const [connectionId, setConnectionId] = createSignal("");
  const [projectKeysInput, setProjectKeysInput] = createSignal("");
  const [defaultBoardId, setDefaultBoardId] = createSignal("");
  const [branchTemplate, setBranchTemplate] = createSignal(DEFAULT_BRANCH_TEMPLATE);
  const [autoTransitionEnabled, setAutoTransitionEnabled] = createSignal(false);
  const [autoTransitionStatus, setAutoTransitionStatus] = createSignal(DEFAULT_AUTO_TRANSITION);
  const [saving, setSaving] = createSignal(false);
  const [removing, setRemoving] = createSignal(false);
  const [status, setStatus] = createSignal<string | undefined>();
  const [failure, setFailure] = createSignal<string | undefined>();

  createEffect(() => {
    void props.path;
    const current = binding.data;
    if (current === undefined) return;
    if (current === null) {
      setConnectionId("");
      setProjectKeysInput("");
      setDefaultBoardId("");
      setBranchTemplate(DEFAULT_BRANCH_TEMPLATE);
      setAutoTransitionEnabled(false);
      setAutoTransitionStatus(DEFAULT_AUTO_TRANSITION);
      return;
    }
    setConnectionId(current.connection_id);
    setProjectKeysInput(current.project_keys.join(", "));
    setDefaultBoardId(current.default_board_id === null ? "" : String(current.default_board_id));
    setBranchTemplate(current.branch_template || DEFAULT_BRANCH_TEMPLATE);
    const hasAuto = current.auto_transition_on_branch !== null && current.auto_transition_on_branch.trim() !== "";
    setAutoTransitionEnabled(hasAuto);
    setAutoTransitionStatus(hasAuto ? (current.auto_transition_on_branch as string) : DEFAULT_AUTO_TRANSITION);
  });

  const allConnections = () => connections.data ?? [];
  const selectedConnection = createMemo<JiraConnection | undefined>(() =>
    allConnections().find((entry) => entry.id === connectionId()),
  );
  const boundConnection = createMemo<JiraConnection | undefined>(() => {
    const id = binding.data?.connection_id;
    return id === undefined ? undefined : allConnections().find((entry) => entry.id === id);
  });
  const selectedKeys = createMemo(() => parseProjectKeys(projectKeysInput()));
  const primaryProjectKey = createMemo(() => selectedKeys()[0] ?? null);

  const boards = useQuery(() => ({
    queryKey: ["jira", "boards", connectionId(), primaryProjectKey()] as const,
    queryFn: () => client.jiraBoardsList(connectionId(), primaryProjectKey(), false),
    enabled: connectionId() !== "",
  }));

  const boardOptions = createMemo(() => {
    const list: JiraBoard[] = boards.data ?? [];
    const options = [
      { value: "", label: boards.isFetching ? "Loading boards…" : "No default board" },
      ...list.map((board) => ({
        value: String(board.board_id),
        label: board.name,
        hint: board.project_key ?? board.board_type,
      })),
    ];
    const chosen = defaultBoardId();
    if (chosen !== "" && !options.some((entry) => entry.value === chosen)) {
      options.push({ value: chosen, label: `Board #${chosen}` });
    }
    return options;
  });

  const siteOptions = createMemo(() => [
    { value: "", label: "Select a Jira site…" },
    ...allConnections().map((entry) => ({
      value: entry.id,
      label: entry.host,
      hint: entry.enabled ? entry.display_name : "Disabled",
    })),
  ]);

  const toggleProjectKey = (projectKey: string) => {
    const current = selectedKeys();
    const next = current.includes(projectKey) ? current.filter((item) => item !== projectKey) : [...current, projectKey];
    setProjectKeysInput(next.join(", "));
  };

  async function save(): Promise<void> {
    if (connectionId() === "" || saving() || removing()) return;
    setSaving(true);
    setFailure(undefined);
    setStatus(undefined);
    try {
      const parsedBoard = defaultBoardId().trim() === "" ? null : Number(defaultBoardId());
      const boardValue = parsedBoard !== null && Number.isFinite(parsedBoard) ? parsedBoard : null;
      const template = branchTemplate().trim() || DEFAULT_BRANCH_TEMPLATE;
      const autoTransition = autoTransitionEnabled() ? autoTransitionStatus().trim() || DEFAULT_AUTO_TRANSITION : null;
      await client.jiraRepoBindingSet(props.path, connectionId(), selectedKeys(), boardValue, template, autoTransition);
      await queryClient.invalidateQueries({ queryKey: ["jira"] });
      setStatus("Saved repository Jira binding.");
    } catch (error) {
      setFailure(message(error));
    } finally {
      setSaving(false);
    }
  }

  async function remove(): Promise<void> {
    if (saving() || removing()) return;
    setRemoving(true);
    setFailure(undefined);
    setStatus(undefined);
    try {
      await client.jiraRepoBindingRemove(props.path);
      await queryClient.invalidateQueries({ queryKey: ["jira"] });
      setConnectionId("");
      setProjectKeysInput("");
      setDefaultBoardId("");
      setBranchTemplate(DEFAULT_BRANCH_TEMPLATE);
      setAutoTransitionEnabled(false);
      setAutoTransitionStatus(DEFAULT_AUTO_TRANSITION);
      setStatus("Removed repository Jira binding.");
    } catch (error) {
      setFailure(message(error));
    } finally {
      setRemoving(false);
    }
  }

  const busy = () => saving() || removing();

  return (
    <section class="settings-card" id={settingAnchor("repo-jira")} tabindex={-1} aria-label="Jira & Issue Tracking">
      <div class="settings-card-head">
        <div class="settings-card-head-title">
          <h3>Jira &amp; Issue Tracking</h3>
        </div>
        <div class="settings-card-head-meta">
          <Show
            when={allConnections().length > 0}
            fallback={
              <Show when={connections.isSuccess}>
                <span class="status-chip warn">
                  <Icon name="warning" size={14} />
                  No site connected
                </span>
              </Show>
            }
          >
            <Show
              when={binding.data}
              fallback={<span class="status-chip">Not bound</span>}
            >
              <span class="status-chip ok">
                <Icon name="check" size={14} />
                {boundConnection() ? `Bound to ${boundConnection()?.host}` : "Bound"}
              </span>
            </Show>
          </Show>
        </div>
      </div>

      <div class="settings-card-body">
        <Show
          when={allConnections().length > 0}
          fallback={
            <Show
              when={connections.isSuccess}
              fallback={
                <p class="setting-note" role="status" aria-busy="true">
                  Loading Jira connections…
                </p>
              }
            >
              <p class="setting-note">
                No Jira site is connected. Connect an Atlassian Cloud or Jira Data Center site in All repositories → Jira to bind this repository to projects and boards.
              </p>
              <Show when={props.onOpenConnections}>
                <button type="button" class="btn primary settings-card-action" onClick={() => props.onOpenConnections?.()}>
                  Open Jira settings
                </button>
              </Show>
            </Show>
          }
        >
          <SettingRow title="Jira site" note="Connected Jira site used for issue lookups, boards, and branch creation in this repository.">
            <Select
              label="Jira site"
              value={connectionId()}
              options={siteOptions()}
              disabled={busy()}
              onChange={(value) => {
                setConnectionId(value);
                setDefaultBoardId("");
                setStatus(undefined);
              }}
            />
          </SettingRow>

          <SettingRow title="Project keys" note="Comma-separated Jira project keys scoped to this repository.">
            <span class="input">
              <input
                type="text"
                aria-label="Project keys"
                placeholder="ABC, WEB"
                spellcheck={false}
                value={projectKeysInput()}
                disabled={busy()}
                onInput={(event) => {
                  setProjectKeysInput(event.currentTarget.value);
                  setStatus(undefined);
                }}
              />
            </span>
            <Show when={(selectedConnection()?.projects.length ?? 0) > 0}>
              <div class="repo-jira-projects" role="group" aria-label="Available Jira projects">
                <For each={selectedConnection()?.projects ?? []}>
                  {(project) => {
                    const active = () => selectedKeys().includes(project.key.toUpperCase());
                    return (
                      <button
                        type="button"
                        class="repo-jira-project-chip"
                        classList={{ on: active() }}
                        aria-pressed={active()}
                        title={`${project.key} · ${project.name}`}
                        disabled={busy()}
                        onClick={() => toggleProjectKey(project.key.toUpperCase())}
                      >
                        <Show when={active()}>
                          <Icon name="check" size={14} />
                        </Show>
                        <span class="mono">{project.key}</span>
                      </button>
                    );
                  }}
                </For>
              </div>
            </Show>
          </SettingRow>

          <SettingRow title="Default board" note="Board opened by default when viewing Jira Board for this repository.">
            <Select
              label="Default board"
              value={defaultBoardId()}
              options={boardOptions()}
              disabled={busy() || connectionId() === ""}
              disabledReason={connectionId() === "" ? "Choose a Jira site first" : undefined}
              onChange={(value) => {
                setDefaultBoardId(value);
                setStatus(undefined);
              }}
            />
          </SettingRow>

          <SettingRow title="Branch template" note="Pattern for branches created from Jira issues. Supports {key} and {slug}.">
            <span class="input">
              <input
                type="text"
                class="mono"
                aria-label="Branch template"
                placeholder={DEFAULT_BRANCH_TEMPLATE}
                spellcheck={false}
                value={branchTemplate()}
                disabled={busy()}
                onInput={(event) => {
                  setBranchTemplate(event.currentTarget.value);
                  setStatus(undefined);
                }}
              />
            </span>
          </SettingRow>

          <SettingRow title="Auto-transition on branch creation" note="Move the issue to the target status automatically when creating a branch from it.">
            <button
              type="button"
              role="switch"
              class="switch"
              aria-label="Auto-transition on branch creation"
              aria-checked={autoTransitionEnabled()}
              disabled={busy()}
              onClick={() => {
                setAutoTransitionEnabled((enabled) => !enabled);
                setStatus(undefined);
              }}
            />
            <Show when={autoTransitionEnabled()}>
              <span class="input">
                <input
                  type="text"
                  aria-label="Auto-transition status"
                  placeholder={DEFAULT_AUTO_TRANSITION}
                  spellcheck={false}
                  value={autoTransitionStatus()}
                  disabled={busy()}
                  onInput={(event) => {
                    setAutoTransitionStatus(event.currentTarget.value);
                    setStatus(undefined);
                  }}
                />
              </span>
            </Show>
          </SettingRow>

          <div class="repo-jira-footer">
            <button
              type="button"
              class="btn primary"
              disabled={connectionId() === "" || busy()}
              aria-busy={saving()}
              onClick={() => void save()}
            >
              {saving() ? "Saving…" : "Save binding"}
            </button>
            <Show when={binding.data !== null && binding.data !== undefined}>
              <button
                type="button"
                class="btn sm text-danger"
                disabled={busy()}
                aria-busy={removing()}
                onClick={() => void remove()}
              >
                {removing() ? "Removing…" : "Remove binding"}
              </button>
            </Show>
            <Show when={props.onOpenConnections}>
              <button type="button" class="btn sm" onClick={() => props.onOpenConnections?.()}>
                Manage Jira connections
              </button>
            </Show>
          </div>
        </Show>

        <Show when={status()}>
          {(text) => (
            <p class="field-note" role="status">
              <Icon name="check" size={14} /> {text()}
            </p>
          )}
        </Show>
        <Show when={failure()}>
          {(text) => (
            <p class="field-note error" role="alert">
              {text()}
            </p>
          )}
        </Show>
        <Show when={binding.error}>
          {(error) => (
            <p class="field-note error" role="alert">
              {message(error())}
            </p>
          )}
        </Show>
        <Show when={connections.error}>
          {(error) => (
            <p class="field-note error" role="alert">
              {message(error())}
            </p>
          )}
        </Show>
      </div>
    </section>
  );
}
