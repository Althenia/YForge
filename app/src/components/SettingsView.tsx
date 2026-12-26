import { createForm } from "@tanstack/solid-form";
import { useMutation, useQueryClient } from "@tanstack/solid-query";
import { useQuery } from "../state/query";
import { createEffect, createMemo, createSignal, For, Match, onCleanup, Show, Switch } from "solid-js";
import type { AppSettings } from "../ipc/bindings/AppSettings";
import type { CliInstall } from "../ipc/bindings/CliInstall";
import type { ConfigValue } from "../ipc/bindings/ConfigValue";
import type { IdentityField } from "../ipc/bindings/IdentityField";
import type { ObjectFormat } from "../ipc/bindings/ObjectFormat";
import type { ObjectFormatConfig } from "../ipc/bindings/ObjectFormatConfig";
import type { PullMode } from "../ipc/bindings/PullMode";
import type { RemoteInfo } from "../ipc/bindings/RemoteInfo";
import { client } from "../ipc/client";
import { basename } from "../format";
import { useApp } from "../state/app";
import { removeRemoteCopy, type ConfirmCopy } from "../state/confirmCopy";
import { appKeys, repoKeys } from "../state/queryKeys";
import { SETTINGS_SECTIONS } from "../state/palette";
import { AUTO_FETCH_OPTIONS, effectivePullMode, OBJECT_FORMAT_OPTIONS, pullModeLabel, remoteProblem, SSH_AGENT_LABEL, sourceLabel, sshKeyLabel, THEME_OPTIONS } from "../state/settingsModel";
import { pullModes } from "../state/syncModel";
import { crumb, matchCounts, searchSettings, settingAnchor, type SettingEntry } from "../state/settingsSearch";
import { AiSettings } from "./AiSettings";
import { ConfirmDialog } from "./ConfirmDialog";
import { ExternalToolsSettings } from "./ExternalToolsSettings";
import { GitFlowSettings } from "./GitFlowSettings";
import { GitHostsSettings } from "./GitHostsSettings";
import { Icon } from "./Icon";
import { JiraSettings } from "./JiraSettings";
import { LfsSettings } from "./LfsSettings";
import { FolderGitSettings } from "./FolderGitSettings";
import { PlatformSettings } from "./PlatformSettings";
import { PrivacyDiagnostics } from "./PrivacyDiagnostics";
import { ProfilesSettings } from "./ProfilesSettings";
import { RepoJiraSettings } from "./RepoJiraSettings";
import { RepositoriesSettings } from "./RepositoriesSettings";
import { SettingRow } from "./SettingRow";
import { Select } from "./Select";
import { SigningSettings } from "./SigningSettings";
import { TextSetting } from "./TextSetting";
import { tip } from "./Tooltip";

const THEME_SWATCHES: ReadonlyArray<{ value: AppSettings["theme"]; label: string; sample: string }> = [
  { value: "dark", label: "YForge Dark", sample: "dark" },
  { value: "light", label: "YForge Light", sample: "light" },
  { value: "system", label: "System", sample: "system" },
];

function onTabListKeyDown(
  event: KeyboardEvent,
  container: HTMLElement | undefined,
  onSelect: (index: number) => void,
  orientation: "horizontal" | "vertical" = "horizontal",
): void {
  if (container === undefined) return;
  const items = [...container.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
  if (items.length === 0) return;
  const current = items.indexOf(event.target as HTMLButtonElement);
  const nextKey = orientation === "vertical" ? "ArrowDown" : "ArrowRight";
  const prevKey = orientation === "vertical" ? "ArrowUp" : "ArrowLeft";
  let next = -1;
  if (event.key === nextKey) next = current < 0 ? 0 : (current + 1) % items.length;
  else if (event.key === prevKey) next = current < 0 ? items.length - 1 : (current - 1 + items.length) % items.length;
  else if (event.key === "Home") next = 0;
  else if (event.key === "End") next = items.length - 1;
  if (next < 0) return;
  event.preventDefault();
  onSelect(next);
  const target = items[next];
  target?.focus();
  target?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
}

const message = (failure: unknown): string => (failure instanceof Error ? failure.message : String(failure));

function Segmented<T extends string>(props: { label: string; value: T; options: ReadonlyArray<{ value: T; label: string }>; onChange: (value: T) => void }) {
  return (
    <div class="segmented" role="radiogroup" aria-label={props.label}>
      <For each={props.options}>
        {(option) => (
          <button type="button" role="radio" aria-checked={props.value === option.value} classList={{ on: props.value === option.value }} onClick={() => props.onChange(option.value)}>
            {option.label}
          </button>
        )}
      </For>
    </div>
  );
}

function CommandLineInstall() {
  const [busy, setBusy] = createSignal(false);
  const [installed, setInstalled] = createSignal<CliInstall | undefined>();
  const [failure, setFailure] = createSignal<string | undefined>();

  async function install(): Promise<void> {
    setBusy(true);
    setFailure(undefined);
    try {
      setInstalled(await client.cliInstall());
    } catch (error) {
      setInstalled(undefined);
      setFailure(message(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <SettingRow id="cli" title="Command line" note="Adds a yforge command to ~/.local/bin, so yforge <path> opens a repository in YForge, or in the running window. It needs no administrator rights, and it never overwrites a file that YForge did not install.">
      <div class="cli-install">
        <button type="button" class="btn sm" disabled={busy()} aria-busy={busy()} onClick={() => void install()}>
          <Icon name="terminal" />
          {installed() === undefined ? "Install yforge command" : "Reinstall yforge command"}
        </button>
        <Show when={installed()}>
          {(result) => (
            <p class="field-note" role="status" aria-label="Command line install">
              {result().replaced ? `Replaced the earlier YForge command at ${result().path}.` : `Installed ${result().path}.`} Add ~/.local/bin to your PATH if your shell does not find yforge.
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
      </div>
    </SettingRow>
  );
}

const useSshKeys = () => useQuery(() => ({ queryKey: appKeys.sshKeys, queryFn: () => client.sshKeysList() }));

function SshKeyPicker(props: { label: string; value: string | null | undefined; blankLabel: string; onChange: (path: string | null) => void }) {
  const keys = useSshKeys();
  const listed = () => keys.data ?? [];
  const chosen = () => props.value ?? "";
  const custom = () => (chosen() !== "" && !listed().some((key) => key.path === chosen()) ? chosen() : undefined);
  const failure = () => (keys.error === null || keys.error === undefined ? undefined : message(keys.error));
  const browse = async () => {
    const start = listed()[0]?.path;
    const picked = await client.pickFile("Choose an SSH private key", start === undefined ? undefined : start.slice(0, start.lastIndexOf("/")));
    if (picked !== undefined) props.onChange(picked);
  };
  return (
    <>
      <Select
        label={props.label}
        value={chosen() ?? ""}
        options={[
          { value: "", label: props.blankLabel },
          ...listed().map((key) => ({ value: key.path, label: `${key.name} · ${key.algorithm}` })),
          ...(custom() === undefined ? [] : [{ value: custom() as string, label: custom() as string }]),
        ]}
        onChange={(value) => props.onChange(value === "" ? null : value)}
      />
      <button type="button" class="btn sm" onClick={() => void browse()}>
        Browse…
      </button>
      <Show when={failure()}>{(text) => <p class="field-note error" role="alert">{text()}</p>}</Show>
    </>
  );
}

function Identity(props: { path: string | null }) {
  const queryClient = useQueryClient();
  const key = () => (props.path === null ? appKeys.identity : repoKeys.identity(props.path));
  const identity = useQuery(() => ({ queryKey: key(), queryFn: () => client.identityRead(props.path) }));
  const [failure, setFailure] = createSignal<string | undefined>();
  const saveIdentity = useMutation(() => ({
    mutationFn: (change: { field: IdentityField; value: string | null }) => client.identityWrite(props.path, change.field, change.value),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: key() }),
  }));
  const write = async (field: IdentityField, value: string | null) => {
    setFailure(undefined);
    try {
      await saveIdentity.mutateAsync({ field, value });
    } catch (error) {
      setFailure(message(error));
    }
  };
  const hasOverride = () =>
    identity.data?.name.source === "repository" || identity.data?.email.source === "repository";

  const field = (label: string, key: IdentityField, pick: () => ConfigValue | undefined) => {
    if (props.path === null) {
      return (
        <SettingRow id={`identity-${key}`} title={label} note="Written on commits in every repository.">
          <TextSetting
            label={label}
            value={pick()?.value ?? ""}
            placeholder="Not set"
            suffix={pick() === undefined ? undefined : sourceLabel(pick() as ConfigValue)}
            onCommit={(next) => void write(key, next.trim() === "" ? null : next)}
          />
        </SettingRow>
      );
    }
    return (
      <div class="setting">
        <div class="setting-text">
          <span class="setting-title-row">
            <span class="setting-title">{label}</span>
            <Show when={pick()}>
              {(value) => (
                <span class="source-badge" classList={{ override: value().source === "repository" }}>
                  {sourceLabel(value())}
                </span>
              )}
            </Show>
          </span>
          <span class="setting-note">Written on commits in this repository.</span>
        </div>
        <div class="setting-control">
          <TextSetting
            label={label}
            value={pick()?.value ?? ""}
            placeholder="Not set"
            onCommit={(next) => void write(key, next.trim() === "" ? null : next)}
          />
          <Show when={pick()?.source === "repository"}>
            <button type="button" class="btn sm" onClick={() => void write(key, null)}>
              Reset override
            </button>
          </Show>
        </div>
      </div>
    );
  };

  if (props.path === null) {
    return (
      <>
        <h3>Identity</h3>
        {field("Name", "name", () => identity.data?.name)}
        {field("Email", "email", () => identity.data?.email)}
        <Show when={failure()}>{(text) => <p class="field-note error" role="alert">{text()}</p>}</Show>
        <p class="field-note">Saved with <code>git config --global</code>.</p>
      </>
    );
  }

  return (
    <section class="settings-card" aria-label="Identity">
      <div class="settings-card-head">
        <div class="settings-card-head-title">
          <h3>Identity</h3>
        </div>
        <div class="settings-card-head-meta">
          <Show when={identity.data}>
            <span class="status-chip" classList={{ info: hasOverride() }}>
              {hasOverride() ? "Overridden locally" : "Inherited"}
            </span>
          </Show>
        </div>
      </div>
      <div class="settings-card-body">
        {field("Name", "name", () => identity.data?.name)}
        {field("Email", "email", () => identity.data?.email)}
        <Show when={failure()}>{(text) => <p class="field-note error" role="alert">{text()}</p>}</Show>
        <p class="field-note">
          <Icon name="check" /> Changes are saved automatically to <code>.git/config</code>
        </p>
      </div>
    </section>
  );
}

function ObjectFormatSetting(props: { path: string | null; inline?: boolean }) {
  const queryClient = useQueryClient();
  const key = () => (props.path === null ? appKeys.objectFormat : repoKeys.objectFormat(props.path));
  const query = useQuery(() => ({ queryKey: key(), queryFn: () => client.objectFormatRead(props.path) }));
  const [failure, setFailure] = createSignal<string | undefined>();
  const save = useMutation(() => ({
    mutationFn: (format: ObjectFormat) => client.objectFormatWrite(props.path, format),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: key() }),
  }));
  const write = async (format: ObjectFormat) => {
    setFailure(undefined);
    try {
      await save.mutateAsync(format);
    } catch (error) {
      setFailure(message(error));
    }
  };
  const current = (): ObjectFormatConfig =>
    query.data ?? { format: "sha1", source: "unset", can_change: props.path === null };
  const format = () => current().format;
  const canChange = () => current().can_change;
  const note = () => {
    if (props.path === null) {
      return "Object hash format for new repositories (init.defaultObjectFormat). Existing repositories keep their own format.";
    }
    return canChange()
      ? "Object hash format for this repository. Can be changed before the first commit or staged change."
      : "Object hash format for this repository. Git fixes this once a repository has commits or staged changes.";
  };

  return (
    <>
      <Show when={props.path !== null && props.inline !== true}>
        <h3>Hash algorithm</h3>
      </Show>
      <SettingRow id={props.path === null ? "object-format" : undefined} title="Hash algorithm" note={note()}>
        <Select
          label="Hash algorithm"
          value={format()}
          options={OBJECT_FORMAT_OPTIONS}
          disabled={save.isPending || (props.path !== null && !canChange())}
          disabledReason={props.path !== null && !canChange() ? "Hash algorithm cannot be changed after commits or staged changes exist" : undefined}
          onChange={(value) => void write(value as ObjectFormat)}
        />
      </SettingRow>
      <Show when={failure()}>{(text) => <p class="field-note error" role="alert">{text()}</p>}</Show>
    </>
  );
}

function RemoteForm(props: { initial: { original: string | undefined; name: string; url: string }; onSubmit: (values: { name: string; url: string }) => Promise<void>; onCancel: () => void }) {
  const form = createForm(() => ({
    defaultValues: { name: props.initial.name, url: props.initial.url },
    validators: { onMount: ({ value }) => remoteProblem(value.name, value.url), onChange: ({ value }) => remoteProblem(value.name, value.url) },
    onSubmit: ({ value }) => props.onSubmit(value),
  }));
  const problem = form.useSelector((state) => state.errors[0] as string | undefined);
  const url = form.useSelector((state) => state.values.url);
  const name = form.useSelector((state) => state.values.name);
  return (
    <form
      class="remote-form"
      onSubmit={(event) => {
        event.preventDefault();
        void form.handleSubmit();
      }}
    >
      <span class="input">
        <form.Field name="name">
          {(field) => <input type="text" aria-label="Remote name" placeholder="origin" value={field().state.value} onInput={(event) => field().handleChange(event.currentTarget.value)} />}
        </form.Field>
      </span>
      <span class="input">
        <form.Field name="url">
          {(field) => (
            <input
              type="text"
              aria-label="Remote address"
              placeholder="https://github.com/example/repo.git"
              value={field().state.value}
              onInput={(event) => field().handleChange(event.currentTarget.value)}
            />
          )}
        </form.Field>
      </span>
      <button type="submit" class="btn primary" disabled={problem() !== undefined}>
        {props.initial.original === undefined ? "Add" : "Save"}
      </button>
      <button type="button" class="btn" onClick={props.onCancel}>
        Cancel
      </button>
      <Show when={url() !== "" && remoteProblem(name() || "x", url())}>{(text) => <span class="field-note error">{text()}</span>}</Show>
    </form>
  );
}

function Remotes(props: { path: string }) {
  const queryClient = useQueryClient();
  const remotes = useQuery(() => ({ queryKey: repoKeys.remotes(props.path), queryFn: () => client.remotesList(props.path) }));
  const change = useMutation(() => ({
    mutationFn: (run: () => Promise<unknown>) => run(),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: repoKeys.remotes(props.path) }),
  }));
  const [editing, setEditing] = createSignal<{ original: string | undefined; name: string; url: string } | undefined>();
  const [failure, setFailure] = createSignal<string | undefined>();
  const [pendingRemoval, setPendingRemoval] = createSignal<RemoteInfo | undefined>();

  const save = async (values: { name: string; url: string }) => {
    const draft = editing();
    if (draft === undefined) return;
    setFailure(undefined);
    try {
      await change.mutateAsync(() =>
        draft.original === undefined ? client.remoteAdd(props.path, values.name, values.url) : client.remoteEdit(props.path, draft.original, values.name, values.url),
      );
      setEditing(undefined);
    } catch (error) {
      setFailure(message(error));
    }
  };
  const copy = (): ConfirmCopy | undefined => {
    const remote = pendingRemoval();
    return remote === undefined ? undefined : removeRemoteCopy(remote.name, remote.fetch_url);
  };
  const confirmRemoval = async () => {
    const remote = pendingRemoval();
    setPendingRemoval(undefined);
    if (remote === undefined) return;
    try {
      await change.mutateAsync(() => client.remoteRemove(props.path, remote.name));
    } catch (error) {
      setFailure(message(error));
    }
  };

  const count = () => (remotes.data ?? []).length;

  return (
    <section class="settings-card" aria-label="Remotes">
      <div class="settings-card-head">
        <div class="settings-card-head-title">
          <h3>Remotes</h3>
        </div>
        <div class="settings-card-head-meta">
          <span class="status-chip">
            {count() === 0 ? "No remotes" : `${count()} ${count() === 1 ? "remote" : "remotes"}`}
          </span>
        </div>
      </div>
      <div class="settings-card-body">
        <p class="setting-note">Where this repository fetches from and pushes to.</p>
        <ul class="remotes">
          <For each={remotes.data ?? []} fallback={<li class="setting-note">No remotes configured.</li>}>
            {(remote) => (
              <li>
                <span class="ref">{remote.name}</span>
                <span class="remote-url path-line" title={remote.fetch_url}>
                  <bdi dir="ltr">{remote.fetch_url}</bdi>
                </span>
                <span class="remote-role">{remote.push_url === null ? "fetch and push" : `push to ${remote.push_url}`}</span>
                <span class="recent-acts">
                  <button type="button" class="btn sm" onClick={() => setEditing({ original: remote.name, name: remote.name, url: remote.fetch_url })}>
                    Edit
                  </button>
                  <button type="button" class="btn sm text-danger" onClick={() => setPendingRemoval(remote)}>
                    Remove
                  </button>
                </span>
              </li>
            )}
          </For>
        </ul>
        <Show
          when={editing()}
          keyed
          fallback={
            <button type="button" class="btn remotes-add" onClick={() => setEditing({ original: undefined, name: "", url: "" })}>
              Add remote…
            </button>
          }
        >
          {(draft) => <RemoteForm initial={draft} onSubmit={save} onCancel={() => setEditing(undefined)} />}
        </Show>
        <Show when={failure()}>{(text) => <p class="field-note error" role="alert">{text()}</p>}</Show>
        <Show when={copy()}>{(value) => <ConfirmDialog copy={value()} onConfirm={() => void confirmRemoval()} onCancel={() => setPendingRemoval(undefined)} />}</Show>
      </div>
    </section>
  );
}

const headingOf = (group: string): HTMLElement | null =>
  [...document.querySelectorAll<HTMLElement>(".settings-body h2, .settings-body h3, .settings-body section[aria-label]")].find((node) => node.getAttribute("aria-label") === group || node.textContent?.trim() === group) ?? null;

const pullOptions = pullModes.map((entry) => ({ value: entry.mode, label: pullModeLabel(entry.mode) }));

export function SettingsView(props: { section: string }) {
  const app = useApp();
  const media = window.matchMedia?.("(prefers-reduced-motion: reduce)");
  const [prefersReducedMotion, setReducedMotion] = createSignal(media?.matches ?? false);
  const updateMotion = () => setReducedMotion(media?.matches ?? false);
  media?.addEventListener?.("change", updateMotion);
  onCleanup(() => media?.removeEventListener?.("change", updateMotion));
  const [failure, setFailure] = createSignal<string | undefined>();
  const [jiraRepoScope, setJiraRepoScope] = createSignal(false);
  createEffect(() => {
    if (props.section !== "jira") setJiraRepoScope(false);
  });

  const repository = () => app.activePath();
  const section = () => (props.section === "repository" ? "git" : props.section);
  const scope = (): "all" | "repository" => {
    if (repository() === undefined) return "all";
    if (props.section === "repository") return "repository";
    if (props.section === "jira" && jiraRepoScope()) return "repository";
    return "all";
  };
  const settings = () => app.settings();

  const openAllScope = () => {
    setJiraRepoScope(false);
    app.openSettings(section());
  };

  const openRepositoryScope = () => {
    if (section() === "jira") {
      setJiraRepoScope(true);
      return;
    }
    setJiraRepoScope(false);
    app.openSettings("repository");
  };

  const openJiraAll = () => {
    setJiraRepoScope(false);
    app.openSettings("jira");
  };

  const change = async (patch: Partial<AppSettings>) => {
    setFailure(await app.saveSettings({ ...settings(), ...patch }));
  };
  const overrideMode = () => {
    const path = repository();
    return path === undefined ? undefined : app.repoSettings(path);
  };
  const setOverride = async (mode: PullMode | null) => {
    const path = repository();
    if (path !== undefined) setFailure(await app.saveRepoSettings(path, { ...overrideMode(), pull_mode: mode }));
  };
  const setRepoKey = async (key: string | null) => {
    const path = repository();
    const current = overrideMode();
    if (path === undefined) return;
    const next = { pull_mode: current?.pull_mode ?? null, ssh_key_path: key, ...(current?.submodule_update_on_fetch === true ? { submodule_update_on_fetch: true as const } : {}) };
    setFailure(await app.saveRepoSettings(path, next));
  };
  const setSubmoduleUpdateOnFetch = async (enabled: boolean) => {
    const path = repository();
    const current = overrideMode();
    if (path === undefined) return;
    const next = {
      pull_mode: current?.pull_mode ?? null,
      ...(current?.ssh_key_path !== undefined ? { ssh_key_path: current.ssh_key_path } : {}),
      ...(enabled ? { submodule_update_on_fetch: true as const } : {}),
    };
    setFailure(await app.saveRepoSettings(path, next));
  };
  const hasSyncOverrides = () => {
    const current = overrideMode();
    return (
      (current?.pull_mode !== null && current?.pull_mode !== undefined) ||
      (current?.ssh_key_path !== null && current?.ssh_key_path !== undefined) ||
      current?.submodule_update_on_fetch === true
    );
  };

  const sshKeys = useSshKeys();
  const navigation = SETTINGS_SECTIONS.filter((entry) => entry.id !== "repository");
  const [query, setQuery] = createSignal("");
  const results = createMemo(() => searchSettings(query()));
  const searching = () => query().trim() !== "";
  const counts = createMemo(() => matchCounts(results()));
  const sectionMatchCount = (id: string): number => {
    let total = counts()[id] ?? 0;
    if (repository() !== undefined) {
      if (id === "git") total += results().filter((entry) => entry.section === "repository" && entry.id !== "repo-jira").length;
      if (id === "jira") total += results().filter((entry) => entry.id === "repo-jira").length;
    }
    return total;
  };
  const [pending, setPending] = createSignal<SettingEntry | undefined>();
  let searchInput: HTMLInputElement | undefined;
  let tabsEl: HTMLDivElement | undefined;
  let scopeEl: HTMLDivElement | undefined;
  let resultsEl: HTMLUListElement | undefined;
  const clearSearch = (refocus = true) => {
    setQuery("");
    if (refocus) searchInput?.focus();
  };
  const choose = (entry: SettingEntry) => {
    setQuery("");
    setJiraRepoScope(false);
    setPending(entry);
    app.openSettings(entry.section);
  };
  const onResultKeyDown = (event: KeyboardEvent, index: number) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      clearSearch(true);
      return;
    }
    const items = [...(resultsEl?.querySelectorAll<HTMLButtonElement>(".setting-result") ?? [])];
    if (items.length === 0) return;
    let next = -1;
    if (event.key === "ArrowDown") next = (index + 1) % items.length;
    else if (event.key === "ArrowUp") next = (index - 1 + items.length) % items.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = items.length - 1;
    if (next < 0) return;
    event.preventDefault();
    items[next]?.focus();
  };
  createEffect(() => {
    const entry = pending();
    if (entry === undefined || props.section !== entry.section || searching()) return;
    const focus = setTimeout(() => {
      setPending(undefined);
      const target = document.getElementById(settingAnchor(entry.id)) ?? headingOf(entry.group);
      if (target === null) return;
      if (target.tabIndex < 0 && !target.hasAttribute("tabindex")) target.tabIndex = -1;
      target.focus();
      target.scrollIntoView?.({ block: "nearest" });
    });
    onCleanup(() => clearTimeout(focus));
  });

  return (
    <main class="settings" aria-label="Settings">
      <aside class="settings-top" aria-label="Settings navigation">
        <label class="input settings-search">
          <Icon name="search" />
          <input
            ref={(el) => {
              searchInput = el;
            }}
            type="text"
            aria-label="Search settings"
            placeholder="Search settings"
            spellcheck={false}
            value={query()}
            onInput={(event) => setQuery(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Escape" && query() !== "") {
                event.preventDefault();
                event.stopPropagation();
                clearSearch(true);
              } else if (event.key === "ArrowDown" && searching() && results().length > 0) {
                event.preventDefault();
                resultsEl?.querySelector<HTMLButtonElement>(".setting-result")?.focus();
              }
            }}
          />
          <Show when={query() !== ""}>
            <button type="button" class="icon-btn dense settings-search-clear" {...tip("Clear search")} onClick={() => clearSearch(true)}>
              <Icon name="close" size={14} />
            </button>
          </Show>
        </label>
        <div
          ref={(el) => {
            tabsEl = el;
          }}
          class="settings-tabs"
          role="tablist"
          aria-label="Settings sections"
          aria-orientation="vertical"
          onKeyDown={(event) =>
            onTabListKeyDown(
              event,
              tabsEl,
              (index) => {
                const target = navigation[index];
                if (target === undefined) return;
                setQuery("");
                setJiraRepoScope(false);
                app.openSettings(target.id);
              },
              "vertical",
            )
          }
        >
          <For each={navigation}>
            {(entry, index) => {
              const matchCount = () => sectionMatchCount(entry.id);
              const active = () => !searching() && section() === entry.id;
              return (
                <button
                  type="button"
                  role="tab"
                  aria-selected={active()}
                  tabindex={active() || (searching() && index() === 0) ? 0 : -1}
                  classList={{ on: active(), dim: searching() && matchCount() === 0 }}
                  onClick={() => {
                    setQuery("");
                    setJiraRepoScope(false);
                    app.openSettings(entry.id);
                  }}
                >
                  <Icon name={entry.icon} />
                  <span class="settings-tab-label">{entry.label}</span>
                  <Show when={searching() && matchCount() > 0}>
                    <b class="count">{matchCount()}</b>
                  </Show>
                </button>
              );
            }}
          </For>
        </div>
      </aside>
      <div class="settings-body">
        <Show when={searching()}>
          <p class="setting-note" role="status">
            {results().length === 0 ? `No setting matches “${query().trim()}”. Try “fetch”, “branch”, “AI”, or “folder”.` : `${results().length} ${results().length === 1 ? "setting matches" : "settings match"} “${query().trim()}”`}
          </p>
          <Show when={results().length === 0}>
            <div class="settings-empty-actions">
              <button type="button" class="btn sm" onClick={() => clearSearch(true)}>
                Clear search
              </button>
            </div>
          </Show>
          <ul
            ref={(el) => {
              resultsEl = el;
            }}
            class="setting-results"
            aria-label="Matching settings"
          >
            <For each={results()}>
              {(entry, index) => (
                <li>
                  <button
                    type="button"
                    class="setting-result"
                    onClick={() => choose(entry)}
                    onKeyDown={(event) => onResultKeyDown(event, index())}
                  >
                    <span class="setting-crumb">{crumb(entry)}</span>
                    <span class="setting-title">{entry.title}</span>
                    <span class="setting-note">{entry.note}</span>
                  </button>
                </li>
              )}
            </For>
          </ul>
        </Show>
        <Show when={!searching()}>
          <div
            ref={(el) => {
              scopeEl = el;
            }}
            class="settings-scope"
            role="tablist"
            aria-label="Settings scope"
            onKeyDown={(event) =>
              onTabListKeyDown(event, scopeEl, (index) => {
                if (index === 0) openAllScope();
                else if (index === 1 && repository() !== undefined) openRepositoryScope();
              })
            }
          >
            <button type="button" role="tab" aria-selected={scope() === "all"} tabindex={scope() === "all" ? 0 : -1} classList={{ on: scope() === "all" }} onClick={openAllScope}>
              All repositories
            </button>
            <Show when={repository()}>
              {(path) => (
                <button type="button" role="tab" aria-selected={scope() === "repository"} tabindex={scope() === "repository" ? 0 : -1} classList={{ on: scope() === "repository" }} onClick={openRepositoryScope}>
                  This repository: {basename(path())}
                </button>
              )}
            </Show>
          </div>
        </Show>
        <Switch>
          <Match when={searching()}>{null}</Match>
          <Match when={scope() === "repository" && section() === "jira" && repository()}>
            {(path) => (
              <div class="settings-cards">
                <div class="settings-scope-banner">
                  <h2>Jira · {basename(path())}</h2>
                  <button type="button" class="btn sm" onClick={openJiraAll}>
                    All repositories → Jira
                  </button>
                </div>
                <p class="setting-note">Repository-specific Jira site, project keys, default board, and branch template.</p>
                <RepoJiraSettings path={path()} onOpenConnections={openJiraAll} />
              </div>
            )}
          </Match>
          <Match when={scope() === "repository" && repository()}>
            {(path) => (
              <div class="settings-cards">
                <h2>Repository settings</h2>
                <Identity path={path()} />
                <Remotes path={path()} />
                <section class="settings-card" aria-label="Sync & SSH">
                  <div class="settings-card-head">
                    <div class="settings-card-head-title">
                      <h3>Sync &amp; SSH</h3>
                    </div>
                    <div class="settings-card-head-meta">
                      <span class="status-chip" classList={{ info: hasSyncOverrides() }}>
                        {hasSyncOverrides() ? "Custom overrides" : "Inheriting defaults"}
                      </span>
                    </div>
                  </div>
                  <div class="settings-card-body">
                    <SettingRow title="Pull mode" note="Strategy used when pulling into branches of this repository.">
                      <Select
                        label="Pull mode override"
                        value={overrideMode()?.pull_mode ?? ""}
                        options={[
                          { value: "", label: `Inherit · ${pullModeLabel(effectivePullMode(settings(), undefined).mode)}` },
                          ...pullOptions,
                        ]}
                        onChange={(value) => void setOverride(value === "" ? null : (value as PullMode))}
                      />
                    </SettingRow>
                    <SettingRow title="SSH key" note="Key used to reach this repository's remotes over SSH. It overrides the app-wide key.">
                      <SshKeyPicker
                        label="SSH key override"
                        value={overrideMode()?.ssh_key_path}
                        blankLabel={`Inherit · ${settings().ssh_key_path === null || settings().ssh_key_path === undefined ? SSH_AGENT_LABEL : sshKeyLabel(settings().ssh_key_path, sshKeys.data ?? [])}`}
                        onChange={(key) => void setRepoKey(key)}
                      />
                    </SettingRow>
                    <SettingRow title="Submodules" note="Update initialized submodules automatically when fetching.">
                      <button
                        type="button"
                        role="switch"
                        class="switch"
                        aria-label="Update submodules on fetch"
                        aria-checked={overrideMode()?.submodule_update_on_fetch === true}
                        onClick={() => void setSubmoduleUpdateOnFetch(overrideMode()?.submodule_update_on_fetch !== true)}
                      />
                    </SettingRow>
                    <ObjectFormatSetting path={path()} inline />
                  </div>
                </section>
                <LfsSettings path={path()} />
                <GitFlowSettings path={path()} />
                <RepoJiraSettings path={path()} onOpenConnections={openJiraAll} />
              </div>
            )}
          </Match>
          <Match when={section() === "general"}>
            <h2>General</h2>
            <p class="setting-note">Applies to every repository.</p>
            <CommandLineInstall />
            <SettingRow id="shortcuts" title="Keyboard shortcuts" note="Find commands and keyboard shortcuts across the workspace.">
              <button type="button" class="btn sm" onClick={() => app.paletteContext().app.openShortcuts()}>
                <Icon name="settings" size={14} />
                View shortcuts
              </button>
            </SettingRow>
            <SettingRow id="updates" title="Version & updates" note="Check for new YForge releases and read release notes.">
              <button type="button" class="btn sm" onClick={() => app.checkForUpdate()}>
                <Icon name="history" size={14} />
                Check for updates
              </button>
            </SettingRow>
            <ProfilesSettings />
          </Match>
          <Match when={section() === "git"}>
            <h2>Git</h2>
            <Identity path={null} />
            <h3>Defaults</h3>
            <SettingRow id="default-branch" title="Default branch" note="Name of the first branch in repositories you create.">
              <TextSetting label="Default branch" value={settings().default_branch} onCommit={(value) => void change({ default_branch: value })} />
            </SettingRow>
            <ObjectFormatSetting path={null} />
            <SettingRow id="pull-mode" title="Pull mode" note="Strategy used by Pull unless a repository overrides it.">
              <Select
                label="Pull mode"
                value={settings().pull_mode}
                options={pullOptions}
                onChange={(value) => void change({ pull_mode: value as PullMode })}
              />
            </SettingRow>
            <SettingRow id="auto-fetch" title="Auto-fetch" note="Fetch every remote in the background. It never asks for credentials.">
              <Segmented
                label="Auto-fetch interval"
                value={String(settings().auto_fetch_minutes)}
                options={AUTO_FETCH_OPTIONS.map((option) => ({ value: String(option.minutes), label: option.label }))}
                onChange={(value) => void change({ auto_fetch_minutes: Number(value) })}
              />
            </SettingRow>
            <h3>SSH</h3>
            <SettingRow id="ssh-key" title="SSH key" note="Key used for every repository that has no key of its own. Leave it on ssh-agent to use the agent and your default keys.">
              <SshKeyPicker label="SSH key" value={settings().ssh_key_path} blankLabel={SSH_AGENT_LABEL} onChange={(key) => void change({ ssh_key_path: key })} />
            </SettingRow>
            <SigningSettings />
            <FolderGitSettings />
          </Match>
          <Match when={section() === "tools"}>
            <ExternalToolsSettings />
          </Match>
          <Match when={section() === "repositories"}>
            <RepositoriesSettings />
          </Match>
          <Match when={section() === "ai"}>
            <AiSettings />
          </Match>
          <Match when={section() === "platforms"}>
            <PlatformSettings />
          </Match>
          <Match when={section() === "jira"}>
            <JiraSettings onManageIntegrations={() => app.openSettings("platforms")} />
          </Match>
          <Match when={section() === "git-hosts"}>
            <GitHostsSettings />
          </Match>
          <Match when={section() === "privacy"}>
            <PrivacyDiagnostics />
          </Match>
          <Match when={section() === "appearance"}>
            <h2>Appearance</h2>
            <p class="setting-note">Applies to every repository.</p>
            <SettingRow id="theme" title="Theme" note="Choose a named theme, or follow the system.">
              <Select label="Theme" value={settings().theme} options={THEME_OPTIONS} onChange={(value) => {
                const chosen = THEME_OPTIONS.find((option) => option.value === value);
                if (chosen !== undefined) void change({ theme: chosen.value });
              }} />
            </SettingRow>
            <SettingRow id="density" title="Density" note="Compact graph lanes are 10px apart; default lanes are 22px.">
              <Segmented label="Density" value={settings().density} options={[{ value: "compact", label: "Compact" }, { value: "default", label: "Default" }]} onChange={(value) => void change({ density: value })} />
            </SettingRow>
            <SettingRow
              id="reduced-motion"
              title="Reduced motion"
              note="Follows macOS Reduce Motion (System Settings › Accessibility › Display). Transitions stay within 120–240ms and turn off when Reduce Motion is active."
            >
              <span class="status-chip" classList={{ info: prefersReducedMotion() }}>
                {prefersReducedMotion() ? "Active (system)" : "Off (system)"}
              </span>
            </SettingRow>
            <div class="theme-swatches" role="group" aria-label="Theme presets">
              <For each={THEME_SWATCHES}>
                {(swatch) => {
                  const selected = () => settings().theme === swatch.value;
                  return (
                    <button
                      type="button"
                      class="theme-swatch"
                      classList={{ current: selected() }}
                      aria-pressed={selected()}
                      onClick={() => void change({ theme: swatch.value })}
                    >
                      <span class={`theme-sample theme-sample-${swatch.sample}`} aria-hidden="true">
                        <span class="theme-sample-nav" />
                        <span class="theme-sample-main" />
                        <span class="theme-sample-side" />
                      </span>
                      <span class="theme-swatch-foot">
                        <strong>{swatch.label}</strong>
                        <Show when={selected()}>
                          <Icon name="check" size={14} />
                        </Show>
                      </span>
                    </button>
                  );
                }}
              </For>
            </div>
          </Match>
        </Switch>
        <Show when={failure()}>{(text) => <p class="field-note error" role="alert">{text()}</p>}</Show>
      </div>
    </main>
  );
}
