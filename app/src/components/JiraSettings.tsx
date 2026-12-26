import { useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import type { AtlassianAccount } from "../ipc/bindings/AtlassianAccount";
import type { AtlassianOAuthStage } from "../ipc/bindings/AtlassianOAuthStage";
import type { JiraConnection } from "../ipc/bindings/JiraConnection";
import type { JiraKind } from "../ipc/bindings/JiraKind";
import { client, IpcError, type AtlassianAccountSummary } from "../ipc/client";
import { relativeAge } from "../format";
import { removeJiraConnectionCopy, type ConfirmCopy } from "../state/confirmCopy";
import {
  authMethodLabel,
  connectionSubtitle,
  DEFAULT_ATLASSIAN_OAUTH_PORT,
  friendlyJiraError,
  JIRA_KINDS,
  jiraFields,
  jiraKindCard,
  jiraProblems,
  oauthCallbackUrl,
  parseOAuthCallbackPort,
  projectsText,
  safeOAuthCallbackPort,
  siteHost,
  tokenNote,
  type JiraField,
} from "../state/jiraModel";
import { atlassianAccountsOptions, jiraAccountsOptions, jiraConnectionsOptions, jiraOAuthOptions } from "../state/jiraQueries";
import { platformFailure, type PlatformFailure } from "../state/platformModel";
import { useQuery } from "../state/query";
import { createSettled } from "../state/settled";
import { settingAnchor } from "../state/settingsSearch";
import "../styles/jira-settings.css";
import { ConfirmDialog } from "./ConfirmDialog";
import { Icon } from "./Icon";
import { CopyField } from "./SignInPanel";
import { tip } from "./Tooltip";

type Editor = { kind: "add" } | { kind: "edit"; connection: JiraConnection };

type TestResult = { kind: "ok"; name: string } | { kind: "failed"; failure: PlatformFailure };

type SyncResult = { kind: "ok"; message: string } | { kind: "failed"; message: string };

type OAuthRun = { runId: string; stage: AtlassianOAuthStage | undefined };

const FIELD_LABELS: Record<JiraField, (kind: JiraKind) => string> = {
  site: () => "Site address",
  email: () => "Email",
  token: (kind) => jiraKindCard(kind).tokenLabel,
};

const oauthStageLabel = (stage: AtlassianOAuthStage | undefined): string => {
  if (stage === undefined) return "Opening browser…";
  switch (stage.stage) {
    case "browser":
      return "Waiting for Atlassian consent…";
    case "exchanging":
      return "Exchanging token…";
    case "discovering_sites":
      return "Discovering sites…";
    case "completed":
      return "Completing sign-in…";
  }
};

const disconnectAccountCopy = (account: AtlassianAccount, sites: readonly JiraConnection[]): ConfirmCopy => ({
  title: `Disconnect ${account.display_name}?`,
  names: [account.email ? `${account.display_name} (${account.email})` : account.display_name, ...sites.map((site) => site.host)],
  consequences: [
    `Its OAuth tokens are removed from ${account.storage_label}, and ${sites.length === 1 ? "its connected site is" : `all ${sites.length} connected sites are`} disconnected from YForge.`,
    "Issues in Jira are not changed.",
  ],
  confirmLabel: "Disconnect",
});

const initialsOf = (name: string): string =>
  name
    .trim()
    .split(/\s+/)
    .slice(0, 2)
    .map((part) => part[0]?.toUpperCase() ?? "")
    .join("") || "J";

let oauthSequence = 0;

function ConnectCard(props: {
  editor: Editor;
  closable: boolean;
  initialSite?: string;
  initialKind?: JiraKind;
  onClose: () => void;
  onSaved: () => void;
}) {
  const editing = () => (props.editor.kind === "edit" ? props.editor.connection : undefined);
  const [kind, setKind] = createSignal<JiraKind>(editing()?.kind ?? props.initialKind ?? "cloud");
  const [site, setSite] = createSignal(editing()?.site ?? props.initialSite ?? "");
  const [email, setEmail] = createSignal(editing()?.email ?? "");
  const [token, setToken] = createSignal("");
  const [touched, setTouched] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [failure, setFailure] = createSignal<string | undefined>();
  const card = () => jiraKindCard(kind());
  const problems = createSettled(
    () => ({ kind: kind(), site: site(), email: email(), token: token() }),
    (draft) => jiraProblems(draft),
  );
  const shown = (field: JiraField) => (touched() ? problems()?.[field] : undefined);
  const blocked = () => problems.pending() || Object.keys(problems() ?? {}).length > 0;
  const reason = () =>
    kind() === "cloud"
      ? "Enter the site address, the email, and the API token to connect"
      : "Enter the site address and the token to connect";

  async function submit(): Promise<void> {
    setTouched(true);
    if (blocked() || busy()) return;
    setFailure(undefined);
    setBusy(true);
    try {
      const prior = editing();
      await client.jiraConnectionAdd(kind(), site().trim(), kind() === "cloud" ? email().trim() : null, token());
      if (prior !== undefined) {
        await client.jiraConnectionRemove(prior.id);
      }
      setToken("");
      props.onSaved();
    } catch (error) {
      setFailure(friendlyJiraError(error));
    } finally {
      setBusy(false);
    }
  }

  const input = (
    field: JiraField,
    value: () => string,
    set: (next: string) => void,
    extra: { type?: string; placeholder?: string; mono?: boolean } = {},
  ) => (
    <label class="field">
      <span class="field-label">{FIELD_LABELS[field](kind())}</span>
      <span class="input" classList={{ invalid: shown(field) !== undefined }}>
        <Show when={extra.type === "password"}>
          <Icon name="lock" size={14} />
        </Show>
        <input
          type={extra.type ?? "text"}
          classList={{ mono: extra.mono === true }}
          spellcheck={false}
          autocapitalize="off"
          autocomplete="off"
          aria-label={FIELD_LABELS[field](kind())}
          aria-invalid={shown(field) !== undefined}
          placeholder={extra.placeholder}
          value={value()}
          onInput={(event) => set(event.currentTarget.value)}
        />
      </span>
      <Show when={shown(field)}>{(text) => <span class="field-note error">{text()}</span>}</Show>
    </label>
  );

  return (
    <form
      class="card jira-card"
      aria-label={editing() === undefined ? "Connect a site" : "Edit connection"}
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <h4>{editing() === undefined ? "Connect a site with a token" : "Replace token"}</h4>
      <div class="segmented" role="radiogroup" aria-label="Jira kind">
        <For each={JIRA_KINDS}>
          {(entry) => (
            <button
              type="button"
              role="radio"
              aria-checked={kind() === entry.kind}
              classList={{ on: kind() === entry.kind }}
              onClick={() => setKind(entry.kind)}
            >
              {entry.title}
            </button>
          )}
        </For>
      </div>
      <div class="jira-fields">
        {input("site", site, setSite, { placeholder: card().sitePlaceholder, mono: true })}
        <Show when={jiraFields(kind()).includes("email")}>{input("email", email, setEmail, { placeholder: "you@example.com" })}</Show>
      </div>
      {input("token", token, setToken, {
        type: "password",
        placeholder: editing() === undefined ? card().tokenPlaceholder : "Paste a new token",
      })}
      <p class="field-note">
        {editing() === undefined ? card().tokenHint : "The saved token is never shown. Paste a new one; YForge tests it before saving."}
      </p>
      <Show when={failure()}>
        {(text) => (
          <p class="field-note error" role="alert">
            {text()}
          </p>
        )}
      </Show>
      <div class="jira-actions" role={busy() ? "status" : undefined} aria-busy={busy()}>
        <button type="submit" class="btn primary" aria-disabled={blocked() || busy()} aria-busy={busy()}>
          {busy() ? "Connecting…" : editing() === undefined ? "Connect" : "Save and test connection"}
        </button>
        <Show when={props.closable || editing() !== undefined}>
          <button type="button" class="btn" onClick={props.onClose}>
            Cancel
          </button>
        </Show>
        <span class="field-note">
          {busy()
            ? `Checking ${siteHost(site())} and reading your projects…`
            : blocked()
              ? reason()
              : "API tokens and PATs are stored unencrypted in the YForge database."}
        </span>
      </div>
    </form>
  );
}

export function JiraSettings(props: { onManageIntegrations?: () => void } = {}) {
  const queryClient = useQueryClient();
  const options = useQuery(jiraOAuthOptions);
  const accountsQuery = useQuery(jiraAccountsOptions);
  const legacyAccounts = useQuery(atlassianAccountsOptions);
  const connections = useQuery(jiraConnectionsOptions);

  const [oauthRun, setOauthRun] = createSignal<OAuthRun | undefined>();
  const [oauthStatus, setOauthStatus] = createSignal<string | undefined>();
  const [oauthFailure, setOauthFailure] = createSignal<string | undefined>();
  const [hostedUnavailableFailure, setHostedUnavailableFailure] = createSignal(false);
  const [lastOAuthMode, setLastOAuthMode] = createSignal<"cloud" | "hosted" | "custom">("cloud");
  const [advancedOpen, setAdvancedOpen] = createSignal(false);
  const [clientId, setClientId] = createSignal("");
  const [clientSecret, setClientSecret] = createSignal("");
  const [callbackPort, setCallbackPort] = createSignal(String(DEFAULT_ATLASSIAN_OAUTH_PORT));
  const [portTouched, setPortTouched] = createSignal(false);

  const [dcSite, setDcSite] = createSignal("");
  const [dcToken, setDcToken] = createSignal("");
  const [dcTouched, setDcTouched] = createSignal(false);
  const [dcBusy, setDcBusy] = createSignal(false);
  const [dcFailure, setDcFailure] = createSignal<string | undefined>();
  const [dcStatus, setDcStatus] = createSignal<string | undefined>();

  const [editor, setEditor] = createSignal<Editor | undefined>();
  const [removal, setRemoval] = createSignal<JiraConnection | undefined>();
  const [accountRemoval, setAccountRemoval] = createSignal<AtlassianAccountSummary | undefined>();
  const [results, setResults] = createSignal<Record<string, TestResult>>({});
  const [syncResults, setSyncResults] = createSignal<Record<string, SyncResult>>({});
  const [testing, setTesting] = createSignal<ReadonlySet<string>>(new Set());
  const [syncing, setSyncing] = createSignal<ReadonlySet<string>>(new Set());
  const [toggling, setToggling] = createSignal<ReadonlySet<string>>(new Set());
  const [failure, setFailure] = createSignal<string | undefined>();

  createEffect(() => {
    const defaultPort = options.data?.default_callback_port;
    if (defaultPort !== undefined && !portTouched()) {
      setCallbackPort(String(safeOAuthCallbackPort(defaultPort)));
    }
  });

  const list = () => connections.data ?? [];
  const storageLabel = () => options.data?.storage_label ?? "macOS Keychain";
  const hostedUnavailable = () => options.data !== undefined && options.data !== null && !options.data.hosted_available;
  const refresh = () => queryClient.invalidateQueries({ queryKey: ["jira"] });

  const accountSummaries = createMemo<AtlassianAccountSummary[]>(() => {
    const direct = accountsQuery.data;
    if (Array.isArray(direct) && direct.length > 0) return direct;
    const fallback = legacyAccounts.data ?? [];
    if (fallback.length === 0) return [];
    const conns = list();
    return fallback.map((account) => ({
      account,
      connections: conns.filter((conn) => conn.account_id === account.id),
      status: "connected",
    }));
  });

  const accountIds = createMemo(() => new Set(accountSummaries().map((summary) => summary.account.id)));
  const standaloneConnections = createMemo(() =>
    list().filter(
      (connection) =>
        connection.account_id === null || connection.account_id === undefined || !accountIds().has(connection.account_id),
    ),
  );

  const parsedPort = createMemo(() => parseOAuthCallbackPort(callbackPort()));
  const previewPort = () => parsedPort() ?? safeOAuthCallbackPort(options.data?.default_callback_port);
  const canStartByo = () =>
    oauthRun() === undefined && clientId().trim() !== "" && clientSecret().trim() !== "" && parsedPort() !== undefined;

  const dcProblems = createSettled(
    () => ({ kind: "data_center" as const, site: dcSite(), email: "", token: dcToken() }),
    (draft) => jiraProblems(draft),
  );
  const dcSiteError = () => (dcTouched() ? dcProblems()?.site : undefined);
  const dcTokenError = () => (dcTouched() ? dcProblems()?.token : undefined);
  const dcBlocked = () => dcProblems.pending() || Object.keys(dcProblems() ?? {}).length > 0;

  const stageBrowserUrl = () => {
    const stage = oauthRun()?.stage;
    return stage?.stage === "browser" ? stage.url : undefined;
  };

  const recordTest = (id: string, result: TestResult | undefined) =>
    setResults((current) => {
      const { [id]: _dropped, ...rest } = current;
      return result === undefined ? rest : { ...rest, [id]: result };
    });

  const recordSync = (id: string, result: SyncResult | undefined) =>
    setSyncResults((current) => {
      const { [id]: _dropped, ...rest } = current;
      return result === undefined ? rest : { ...rest, [id]: result };
    });

  async function startCloudConnect(): Promise<void> {
    if (oauthRun() !== undefined) return;
    setLastOAuthMode("cloud");
    setHostedUnavailableFailure(false);
    const runId = `atlassian-oauth-${Date.now()}-${(oauthSequence += 1)}`;
    setOauthFailure(undefined);
    setOauthStatus(undefined);
    setOauthRun({ runId, stage: undefined });
    let stop: (() => void) | undefined;
    try {
      stop = await client.onAtlassianOAuthStage((event) => {
        if (event.operation !== runId) return;
        setOauthRun((current) => (current?.runId === runId ? { runId, stage: event.stage } : current));
      });
      const result = await client.jiraCloudConnect(runId, null);
      await refresh();
      const count = result.connections.length;
      setOauthStatus(
        `Signed in as ${result.account.display_name} (${count} ${count === 1 ? "site" : "sites"} connected).`,
      );
    } catch (error) {
      if (!(error instanceof IpcError && error.kind === "cancelled")) {
        setOauthFailure(friendlyJiraError(error));
      }
    } finally {
      stop?.();
      setOauthRun(undefined);
    }
  }

  async function startAdvancedOAuth(mode: "hosted" | "custom"): Promise<void> {
    if (oauthRun() !== undefined) return;
    setLastOAuthMode(mode);
    setHostedUnavailableFailure(false);
    if (mode === "hosted" && hostedUnavailable()) {
      setOauthStatus(undefined);
      setHostedUnavailableFailure(true);
      setOauthFailure(
        options.data?.hosted_unavailable_reason ??
          "Hosted Atlassian REST OAuth is not configured in this build. Use one-click Connect to Jira above, or configure a custom OAuth app.",
      );
      return;
    }
    if (mode === "custom" && !canStartByo()) return;
    const runId = `atlassian-oauth-${Date.now()}-${(oauthSequence += 1)}`;
    setOauthFailure(undefined);
    setOauthStatus(undefined);
    setOauthRun({ runId, stage: undefined });
    let stop: (() => void) | undefined;
    try {
      stop = await client.onAtlassianOAuthStage((event) => {
        if (event.operation !== runId) return;
        setOauthRun((current) => (current?.runId === runId ? { runId, stage: event.stage } : current));
      });
      const port = parsedPort();
      const result = await client.atlassianOAuthStart(
        mode === "hosted"
          ? { runId, siteUrl: null, clientId: null, clientSecret: null, callbackPort: null }
          : {
              runId,
              siteUrl: null,
              clientId: clientId().trim(),
              clientSecret: clientSecret().trim(),
              callbackPort: port ?? null,
            },
      );
      if (mode === "custom") {
        setClientSecret("");
      }
      await refresh();
      const count = result.connections.length;
      setOauthStatus(
        `Signed in as ${result.account.display_name} (${count} ${count === 1 ? "site" : "sites"} connected).`,
      );
    } catch (error) {
      if (!(error instanceof IpcError && error.kind === "cancelled")) {
        setOauthFailure(friendlyJiraError(error));
      }
    } finally {
      stop?.();
      setOauthRun(undefined);
    }
  }

  function cancelOAuth(): void {
    const active = oauthRun();
    if (active !== undefined) {
      void client.atlassianOAuthCancel(active.runId).catch(() => undefined);
      setOauthRun(undefined);
    }
  }

  async function submitDataCenter(): Promise<void> {
    setDcTouched(true);
    if (dcBlocked() || dcBusy()) return;
    setDcFailure(undefined);
    setDcStatus(undefined);
    setDcBusy(true);
    try {
      const added = await client.jiraConnectionAdd("data_center", dcSite().trim(), null, dcToken());
      setDcSite("");
      setDcToken("");
      setDcTouched(false);
      setDcStatus(`Connected to ${added.host}.`);
      await refresh();
    } catch (error) {
      setDcFailure(friendlyJiraError(error));
    } finally {
      setDcBusy(false);
    }
  }

  async function testConnection(connection: JiraConnection): Promise<void> {
    setTesting((current) => new Set(current).add(connection.id));
    recordTest(connection.id, undefined);
    try {
      recordTest(connection.id, { kind: "ok", name: await client.jiraConnectionTest(connection.id) });
    } catch (error) {
      recordTest(connection.id, { kind: "failed", failure: platformFailure(error) });
    } finally {
      setTesting((current) => new Set([...current].filter((id) => id !== connection.id)));
    }
    await refresh();
  }

  async function syncConnection(connection: JiraConnection): Promise<void> {
    setSyncing((current) => new Set(current).add(connection.id));
    recordSync(connection.id, undefined);
    try {
      const listResult = await client.jiraMyIssues(connection.id);
      const count = listResult.issues.length;
      recordSync(connection.id, { kind: "ok", message: `Synced ${count} ${count === 1 ? "issue" : "issues"}` });
    } catch (error) {
      recordSync(connection.id, { kind: "failed", message: friendlyJiraError(error) });
    } finally {
      setSyncing((current) => new Set([...current].filter((id) => id !== connection.id)));
    }
    await refresh();
  }

  async function toggleEnabled(connection: JiraConnection): Promise<void> {
    if (toggling().has(connection.id)) return;
    setToggling((current) => new Set(current).add(connection.id));
    setFailure(undefined);
    try {
      await client.jiraConnectionSetEnabled(connection.id, !connection.enabled);
      await refresh();
    } catch (error) {
      setFailure(friendlyJiraError(error));
    } finally {
      setToggling((current) => new Set([...current].filter((id) => id !== connection.id)));
    }
  }

  async function confirmRemoval(): Promise<void> {
    const connection = removal();
    setRemoval(undefined);
    if (connection === undefined) return;
    setFailure(undefined);
    try {
      await client.jiraConnectionRemove(connection.id);
      recordTest(connection.id, undefined);
      recordSync(connection.id, undefined);
    } catch (error) {
      setFailure(friendlyJiraError(error));
    }
    await refresh();
  }

  async function confirmAccountDisconnect(): Promise<void> {
    const summary = accountRemoval();
    setAccountRemoval(undefined);
    if (summary === undefined) return;
    setFailure(undefined);
    try {
      await client.jiraAccountDisconnect(summary.account.id);
    } catch (error) {
      setFailure(friendlyJiraError(error));
    }
    await refresh();
  }

  const isLegacy = (connection: JiraConnection) => connection.auth_method === "api_token" || connection.auth_method === "pat";

  const renderSiteCard = (connection: JiraConnection, account?: AtlassianAccount) => {
    const result = () => results()[connection.id];
    const failed = () => {
      const outcome = result();
      return outcome?.kind === "failed" ? outcome.failure : undefined;
    };
    const syncOutcome = () => syncResults()[connection.id];
    const busyTest = () => testing().has(connection.id);
    const busySync = () => syncing().has(connection.id);
    const busyToggle = () => toggling().has(connection.id);
    const syncAge = () =>
      connection.last_synced_at !== null && connection.last_synced_at !== undefined
        ? `${relativeAge(connection.last_synced_at, Math.floor(Date.now() / 1000))} ago`
        : "Never synced";

    return (
      <section class="card jira-card jira-site-card" aria-label={connection.host}>
        <div class="card-head">
          <span class="provider-logo neutral" aria-hidden="true">
            <Icon name="issue" />
          </span>
          <span class="provider-name">
            <strong class="mono">{connection.host}</strong>
            <span class="setting-note">{connectionSubtitle(connection)}</span>
          </span>
          <span class="status-chip info">{authMethodLabel(connection.auth_method)}</span>
          <Show when={!connection.enabled}>
            <span class="status-chip">Disabled</span>
          </Show>
          <Show when={failed()}>
            <span class="chip chip-danger">
              <Icon name="warning" size={14} />
              Authentication failed
            </span>
          </Show>
          <div class="jira-site-controls">
            <span class="jira-switch-label">
              <span>{connection.enabled ? "Enabled" : "Disabled"}</span>
              <button
                type="button"
                role="switch"
                class="switch"
                aria-label={`Enable ${connection.host}`}
                aria-checked={connection.enabled}
                disabled={busyToggle()}
                onClick={() => void toggleEnabled(connection)}
              />
            </span>
          </div>
        </div>
        <dl class="kv">
          <dt>Projects</dt>
          <dd>{projectsText(connection)}</dd>
          <dt>Last sync</dt>
          <dd>{syncAge()}</dd>
          <dt>{isLegacy(connection) ? "Token" : "Storage"}</dt>
          <dd>
            {isLegacy(connection)
              ? tokenNote(connection)
              : `OAuth tokens stored in ${account?.storage_label ?? storageLabel()}, never in plaintext SQLite.`}
          </dd>
        </dl>
        <div class="jira-site-actions">
          <button
            type="button"
            class="btn sm"
            disabled={busyTest()}
            aria-busy={busyTest()}
            {...tip("Test connection", undefined, `Test ${connection.host}`)}
            onClick={() => void testConnection(connection)}
          >
            <Icon name="check" size={14} />
            {busyTest() ? "Testing…" : "Test"}
          </button>
          <button
            type="button"
            class="btn sm"
            disabled={busySync() || !connection.enabled}
            aria-busy={busySync()}
            aria-label={`Sync ${connection.host}`}
            onClick={() => void syncConnection(connection)}
          >
            <Icon name="sync" size={14} />
            {busySync() ? "Syncing…" : "Sync now"}
          </button>
          <Show when={isLegacy(connection)}>
            <button
              type="button"
              class="btn sm"
              aria-label={`Edit ${connection.host}`}
              onClick={() => setEditor({ kind: "edit", connection })}
            >
              <Icon name="edit" size={14} />
              Replace token
            </button>
          </Show>
          <button
            type="button"
            class="btn sm text-danger"
            aria-label={`Remove ${connection.host}`}
            onClick={() => setRemoval(connection)}
          >
            <Icon name="trash" size={14} />
            Remove
          </button>
        </div>
        <Show when={connection.sync_error}>
          {(syncErr) => (
            <div class="alert" role="alert">
              <strong>Sync failed</strong>
              <p>{syncErr()}</p>
            </div>
          )}
        </Show>
        <Show when={result()?.kind === "ok" ? (result() as Extract<TestResult, { kind: "ok" }>) : undefined}>
          {(outcome) => (
            <p class="platform-result" role="status">
              <Icon name="check" size={14} /> Connected as {outcome().name}
            </p>
          )}
        </Show>
        <Show when={failed()}>
          {(problem) => (
            <div class="alert" role="alert">
              <p>{problem().message}</p>
            </div>
          )}
        </Show>
        <Show when={syncOutcome()}>
          {(outcome) => (
            <p class={outcome().kind === "ok" ? "platform-result" : "field-note error"} role={outcome().kind === "ok" ? "status" : "alert"}>
              <Icon name={outcome().kind === "ok" ? "check" : "warning"} size={14} /> {outcome().message}
            </p>
          )}
        </Show>
      </section>
    );
  };

  return (
    <div id={settingAnchor("jira")} tabindex={-1}>
      <h2>Jira</h2>
      <p class="setting-note">
        Connect Jira Cloud in one click or add a Jira Data Center server to view issues, link branches, and update tickets from YForge.
      </p>

      <section class="card jira-card jira-cloud-card" aria-label="Jira Cloud">
        <div class="card-head">
          <span class="provider-logo neutral" aria-hidden="true">
            <Icon name="issue" />
          </span>
          <span class="provider-name">
            <strong>Jira Cloud</strong>
            <span class="setting-note">
              Sign in with Atlassian in your browser with automatic site discovery. Tokens stay in {storageLabel()}.
            </span>
          </span>
          <Show
            when={accountSummaries().length > 0}
            fallback={
              <span class="status-chip" classList={{ info: oauthRun() !== undefined }}>
                {oauthRun() !== undefined ? "Connecting…" : "Not Connected"}
              </span>
            }
          >
            <span class="status-chip ok">Connected</span>
          </Show>
        </div>

        <Show
          when={oauthRun()}
          fallback={
            <Show when={accountSummaries().length === 0}>
              <div class="jira-cloud-cta">
                <button type="button" class="btn primary" onClick={() => void startCloudConnect()}>
                  <Icon name="key" size={14} />
                  Connect to Jira
                </button>
              </div>
            </Show>
          }
        >
          {(run) => (
            <div class="jira-oauth-progress" aria-busy="true">
              <p class="setting-note" role="status">
                <span class="busy-spinner" aria-hidden="true" />
                {oauthStageLabel(run().stage)}
              </p>
              <Show when={stageBrowserUrl()}>{(url) => <CopyField label="Authorization URL" value={url()} />}</Show>
              <div class="jira-oauth-actions">
                <Show when={stageBrowserUrl()}>
                  {(url) => (
                    <button
                      type="button"
                      class="btn sm"
                      onClick={() => void client.openUrl(url()).catch(() => undefined)}
                    >
                      Open in browser
                    </button>
                  )}
                </Show>
                <button type="button" class="btn sm" onClick={cancelOAuth}>
                  <Icon name="close" size={14} />
                  Cancel sign-in
                </button>
              </div>
            </div>
          )}
        </Show>

        <Show when={oauthStatus()}>
          {(text) => (
            <p class="field-note" role="status">
              <Icon name="check" size={14} /> {text()}
            </p>
          )}
        </Show>
        <Show when={oauthFailure()}>
          {(text) => (
            <div class="alert" role="alert">
              <p>{text()}</p>
              <div class="jira-oauth-alert-actions">
                <Show
                  when={hostedUnavailableFailure()}
                  fallback={
                    <button
                      type="button"
                      class="btn sm"
                      onClick={() =>
                        void (lastOAuthMode() === "cloud"
                          ? startCloudConnect()
                          : startAdvancedOAuth(lastOAuthMode() as "hosted" | "custom"))
                      }
                    >
                      Retry
                    </button>
                  }
                >
                  <button
                    type="button"
                    class="btn sm"
                    onClick={() => {
                      setAdvancedOpen(true);
                      setOauthFailure(undefined);
                      setHostedUnavailableFailure(false);
                    }}
                  >
                    Configure custom OAuth app
                  </button>
                </Show>
              </div>
            </div>
          )}
        </Show>

        <Show when={accountSummaries().length > 0}>
          <div class="jira-accounts-list">
            <For each={accountSummaries()}>
              {(summary) => (
                <section class="card jira-card jira-account-card" aria-label={`Atlassian account ${summary.account.display_name}`}>
                  <div class="card-head">
                    <span class="jira-avatar" aria-hidden="true">
                      <Show when={summary.account.avatar_url} fallback={initialsOf(summary.account.display_name)}>
                        {(avatar) => <img src={avatar()} alt="" />}
                      </Show>
                    </span>
                    <span class="provider-name">
                      <strong>{summary.account.display_name}</strong>
                      <span class="setting-note">
                        {summary.account.email ? `${summary.account.email} · ` : ""}
                        Stored in {summary.account.storage_label}
                      </span>
                    </span>
                    <div class="jira-site-controls">
                      <button
                        type="button"
                        class="btn sm text-danger"
                        aria-label={`Disconnect ${summary.account.display_name}`}
                        onClick={() => setAccountRemoval(summary)}
                      >
                        <Icon name="close" size={14} />
                        Disconnect
                      </button>
                    </div>
                  </div>
                  <Show when={summary.warning || summary.status === "inaccessible"}>
                    <div class="alert" role="alert">
                      <strong>Site access warning</strong>
                      <p>{summary.warning ?? "One or more Jira sites are currently inaccessible for this account."}</p>
                    </div>
                  </Show>
                  <div class="jira-account-sites">
                    <For each={summary.connections}>{(site) => renderSiteCard(site, summary.account)}</For>
                  </div>
                </section>
              )}
            </For>
            <div class="jira-cloud-footer-actions">
              <button
                type="button"
                class="btn sm"
                disabled={oauthRun() !== undefined}
                onClick={() => void startCloudConnect()}
              >
                <Icon name="plus" size={14} />
                Connect another account
              </button>
              <button type="button" class="btn sm" onClick={() => props.onManageIntegrations?.()}>
                <Icon name="plug" size={14} />
                Manage integrations
              </button>
            </div>
          </div>
        </Show>

        <div class="jira-advanced-disclosure">
          <button
            type="button"
            class="jira-advanced-toggle"
            aria-expanded={advancedOpen()}
            onClick={() => setAdvancedOpen((open) => !open)}
          >
            <span class="jira-advanced-chevron" aria-hidden="true">
              <Icon name="chevron" size={14} />
            </span>
            <span>Advanced</span>
          </button>

          <Show when={advancedOpen()}>
            <div class="jira-advanced-section">
              <h4>Hosted REST OAuth</h4>
              <p class="setting-note">
                Connect with hosted Atlassian REST OAuth (3LO) when configured for this build.
              </p>
              <Show when={hostedUnavailable() && !hostedUnavailableFailure()}>
                <p class="field-note" role="note">
                  <Icon name="warning" size={14} />{" "}
                  {options.data?.hosted_unavailable_reason ??
                    "Hosted Atlassian OAuth is not configured in this build. Use one-click Connect to Jira above or a custom OAuth app below."}
                </p>
              </Show>
              <div class="jira-oauth-actions">
                <button type="button" class="btn" disabled={oauthRun() !== undefined} onClick={() => void startAdvancedOAuth("hosted")}>
                  <Icon name="key" size={14} />
                  Sign in with hosted REST OAuth
                </button>
              </div>
            </div>

            <form
              class="jira-byo-form"
              aria-label="Custom Atlassian OAuth app"
              onSubmit={(event) => {
                event.preventDefault();
                void startAdvancedOAuth("custom");
              }}
            >
              <h4>Custom OAuth app (REST)</h4>
              <div class="jira-byo-grid">
                <label class="field">
                  <span class="field-label">Client ID</span>
                  <span class="input">
                    <input
                      type="text"
                      class="mono"
                      aria-label="OAuth Client ID"
                      placeholder="Your Atlassian OAuth 2.0 Client ID"
                      spellcheck={false}
                      autocomplete="off"
                      value={clientId()}
                      onInput={(event) => setClientId(event.currentTarget.value)}
                    />
                  </span>
                </label>
                <label class="field">
                  <span class="field-label">Client Secret</span>
                  <span class="input">
                    <Icon name="lock" size={14} />
                    <input
                      type="password"
                      aria-label="OAuth Client Secret"
                      placeholder="Your Atlassian OAuth 2.0 Client Secret"
                      spellcheck={false}
                      autocomplete="off"
                      value={clientSecret()}
                      onInput={(event) => setClientSecret(event.currentTarget.value)}
                    />
                  </span>
                </label>
                <label class="field">
                  <span class="field-label">Callback port</span>
                  <span class="input" classList={{ invalid: parsedPort() === undefined }}>
                    <input
                      type="text"
                      class="mono"
                      inputMode="numeric"
                      aria-label="Callback port"
                      aria-invalid={parsedPort() === undefined}
                      value={callbackPort()}
                      onInput={(event) => {
                        setPortTouched(true);
                        setCallbackPort(event.currentTarget.value);
                      }}
                    />
                  </span>
                  <Show when={parsedPort() === undefined}>
                    <span class="field-note error">Enter a port between 1024 and 65535.</span>
                  </Show>
                </label>
              </div>
              <div class="jira-callback-preview">
                <span>Callback URL:</span>
                <code>{oauthCallbackUrl(previewPort())}</code>
              </div>
              <div class="jira-oauth-actions">
                <button type="submit" class="btn primary" disabled={!canStartByo()}>
                  <Icon name="key" size={14} />
                  Sign in with custom OAuth app
                </button>
              </div>
            </form>

            <div class="jira-advanced-section">
              <h4>Legacy Cloud API token</h4>
              <p class="setting-note">
                Connect a Jira Cloud site with an email and Atlassian API token (stored unencrypted in the YForge database).
              </p>
              <div class="jira-oauth-actions">
                <button type="button" class="btn" onClick={() => setEditor({ kind: "add" })}>
                  <Icon name="key" size={14} />
                  Connect with Cloud API token
                </button>
              </div>
            </div>
          </Show>
        </div>
      </section>

      <section class="card jira-card jira-dc-card" aria-label="Jira Data Center">
        <div class="card-head">
          <span class="provider-logo neutral" aria-hidden="true">
            <Icon name="issue" />
          </span>
          <span class="provider-name">
            <strong>Jira Data Center</strong>
            <span class="setting-note">Connect a self-hosted Jira Server or Data Center instance with a personal access token.</span>
          </span>
        </div>
        <form
          class="jira-dc-form"
          onSubmit={(event) => {
            event.preventDefault();
            void submitDataCenter();
          }}
        >
          <div class="jira-fields">
            <label class="field">
              <span class="field-label">Jira Server URL</span>
              <span class="input" classList={{ invalid: dcSiteError() !== undefined }}>
                <input
                  type="text"
                  class="mono"
                  aria-label="Jira Server URL"
                  aria-invalid={dcSiteError() !== undefined}
                  placeholder="https://jira.example.com"
                  spellcheck={false}
                  autocapitalize="off"
                  autocomplete="off"
                  value={dcSite()}
                  onInput={(event) => setDcSite(event.currentTarget.value)}
                />
              </span>
              <Show when={dcSiteError()}>{(text) => <span class="field-note error">{text()}</span>}</Show>
            </label>
            <label class="field">
              <span class="field-label">Personal access token</span>
              <span class="input" classList={{ invalid: dcTokenError() !== undefined }}>
                <Icon name="lock" size={14} />
                <input
                  type="password"
                  aria-label="Personal access token"
                  aria-invalid={dcTokenError() !== undefined}
                  placeholder="Paste a personal access token from your Jira profile"
                  spellcheck={false}
                  autocapitalize="off"
                  autocomplete="off"
                  value={dcToken()}
                  onInput={(event) => setDcToken(event.currentTarget.value)}
                />
              </span>
              <Show when={dcTokenError()}>{(text) => <span class="field-note error">{text()}</span>}</Show>
            </label>
          </div>
          <p class="field-note">Stored unencrypted in the YForge database and never shown again.</p>
          <Show when={dcFailure()}>
            {(text) => (
              <p class="field-note error" role="alert">
                {text()}
              </p>
            )}
          </Show>
          <Show when={dcStatus()}>
            {(text) => (
              <p class="field-note" role="status">
                <Icon name="check" size={14} /> {text()}
              </p>
            )}
          </Show>
          <div class="jira-actions">
            <button type="submit" class="btn primary" disabled={dcBusy()} aria-disabled={dcBlocked() || dcBusy()} aria-busy={dcBusy()}>
              {dcBusy() ? "Connecting…" : "Connect Jira Data Center"}
            </button>
          </div>
        </form>
      </section>

      <Show when={editor()} keyed>
        {(current) => (
          <ConnectCard
            editor={current}
            closable={true}
            initialKind={current.kind === "edit" ? current.connection.kind : "cloud"}
            onClose={() => setEditor(undefined)}
            onSaved={() => {
              setEditor(undefined);
              void refresh();
            }}
          />
        )}
      </Show>

      <Show when={failure()}>
        {(text) => (
          <div class="alert" role="alert">
            <p>{text()}</p>
          </div>
        )}
      </Show>

      <Show when={connections.isPending}>
        <p class="setting-note" role="status" aria-busy="true">
          Loading Jira connections…
        </p>
      </Show>

      <Show when={standaloneConnections().length > 0}>
        <div class="jira-standalone-list">
          <For each={standaloneConnections()}>{(connection) => renderSiteCard(connection)}</For>
        </div>
      </Show>

      <Show when={removal()}>
        {(connection) => (
          <ConfirmDialog
            copy={removeJiraConnectionCopy(connection().host, connection().display_name)}
            onCancel={() => setRemoval(undefined)}
            onConfirm={() => void confirmRemoval()}
          />
        )}
      </Show>
      <Show when={accountRemoval()}>
        {(summary) => (
          <ConfirmDialog
            copy={disconnectAccountCopy(summary().account, summary().connections)}
            onCancel={() => setAccountRemoval(undefined)}
            onConfirm={() => void confirmAccountDisconnect()}
          />
        )}
      </Show>
    </div>
  );
}
