import { useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import type { AtlassianAccount } from "../ipc/bindings/AtlassianAccount";
import type { AtlassianOAuthStage } from "../ipc/bindings/AtlassianOAuthStage";
import type { JiraAuthMethod } from "../ipc/bindings/JiraAuthMethod";
import type { JiraConnection } from "../ipc/bindings/JiraConnection";
import type { JiraKind } from "../ipc/bindings/JiraKind";
import { client, IpcError, type JiraMcpIssue } from "../ipc/client";
import { relativeAge } from "../format";
import { removeJiraConnectionCopy, type ConfirmCopy } from "../state/confirmCopy";
import {
  connectionSubtitle,
  DEFAULT_ATLASSIAN_OAUTH_PORT,
  JIRA_KINDS,
  jiraFields,
  jiraKindCard,
  jiraProblems,
  normalizeJiraCloudSiteUrl,
  oauthCallbackUrl,
  parseOAuthCallbackPort,
  projectsText,
  safeOAuthCallbackPort,
  siteHost,
  tokenNote,
  type JiraField,
} from "../state/jiraModel";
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

const authMethodLabel = (method: JiraAuthMethod): string => {
  switch (method) {
    case "oauth_cloud":
      return "Atlassian OAuth";
    case "oauth_dc":
      return "Data Center OAuth";
    case "pat":
      return "Data Center PAT";
    case "api_token":
      return "Cloud API token";
  }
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

const removeAccountCopy = (account: AtlassianAccount, sites: readonly JiraConnection[]): ConfirmCopy => ({
  title: "Sign out of this Atlassian account?",
  names: [account.email ? `${account.display_name} (${account.email})` : account.display_name, ...sites.map((site) => site.host)],
  consequences: [
    `Its OAuth refresh token is deleted from ${account.storage_label}, and ${sites.length === 1 ? "its connected site is" : `all ${sites.length} connected sites are`} removed from YForge.`,
    "Issues in Jira are not changed.",
  ],
  confirmLabel: "Sign out account",
});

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
  const [kind, setKind] = createSignal<JiraKind>(editing()?.kind ?? props.initialKind ?? "data_center");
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
  const reason = () => (kind() === "cloud" ? "Enter the site address, the email, and the API token to connect" : "Enter the site address and the token to connect");

  async function submit(): Promise<void> {
    setTouched(true);
    if (blocked() || busy()) return;
    setFailure(undefined);
    setBusy(true);
    try {
      await client.jiraConnectionAdd(kind(), site().trim(), kind() === "cloud" ? email().trim() : null, token().trim());
    } catch (error) {
      setFailure(platformFailure(error).message);
      setBusy(false);
      return;
    }
    const previous = editing();
    if (previous !== undefined) {
      try {
        await client.jiraConnectionRemove(previous.id);
      } catch (error) {
        props.onSaved();
        setFailure(`The new connection was saved, but the old one could not be removed: ${platformFailure(error).message}`);
        setBusy(false);
        return;
      }
    }
    setBusy(false);
    props.onSaved();
    props.onClose();
  }

  const input = (field: JiraField, value: () => string, set: (value: string) => void, extra: { type?: string; placeholder: string; mono?: boolean }) => (
    <label class="field">
      <span class="field-label">{FIELD_LABELS[field](kind())}</span>
      <span class="input" classList={{ invalid: shown(field) !== undefined }}>
        <Show when={field === "token"}>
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
            <button type="button" role="radio" aria-checked={kind() === entry.kind} classList={{ on: kind() === entry.kind }} onClick={() => setKind(entry.kind)}>
              {entry.title}
            </button>
          )}
        </For>
      </div>
      <div class="jira-fields">
        {input("site", site, setSite, { placeholder: card().sitePlaceholder, mono: true })}
        <Show when={jiraFields(kind()).includes("email")}>{input("email", email, setEmail, { placeholder: "you@example.com" })}</Show>
      </div>
      {input("token", token, setToken, { type: "password", placeholder: editing() === undefined ? card().tokenPlaceholder : "Paste a new token" })}
      <p class="field-note">{editing() === undefined ? card().tokenHint : "The saved token is never shown. Paste a new one; YForge tests it before saving."}</p>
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
        <span class="field-note">{busy() ? `Checking ${siteHost(site())} and reading your projects…` : blocked() ? reason() : "API tokens and PATs are stored unencrypted in the YForge database."}</span>
      </div>
    </form>
  );
}

export function JiraSettings() {
  const queryClient = useQueryClient();
  const options = useQuery(() => ({
    queryKey: ["jira", "oauth-options"] as const,
    queryFn: () => client.atlassianOAuthOptions(),
  }));
  const mcpSite = useQuery(() => ({
    queryKey: ["jira", "mcp-site"] as const,
    queryFn: () => client.jiraMcpSite(),
  }));
  const accounts = useQuery(() => ({
    queryKey: ["jira", "atlassian-accounts"] as const,
    queryFn: () => client.atlassianAccountsList(),
  }));
  const connections = useQuery(() => ({
    queryKey: ["jira", "connections"] as const,
    queryFn: () => client.jiraConnectionsList(),
  }));

  const [siteUrl, setSiteUrl] = createSignal("");
  const [siteUrlTouched, setSiteUrlTouched] = createSignal(false);
  const [oauthRun, setOauthRun] = createSignal<OAuthRun | undefined>();
  const [oauthStatus, setOauthStatus] = createSignal<string | undefined>();
  const [oauthFailure, setOauthFailure] = createSignal<string | undefined>();
  const [hostedUnavailableFailure, setHostedUnavailableFailure] = createSignal(false);
  const [lastOAuthMode, setLastOAuthMode] = createSignal<"mcp" | "hosted" | "custom">("mcp");
  const [advancedOpen, setAdvancedOpen] = createSignal(false);
  const [clientId, setClientId] = createSignal("");
  const [clientSecret, setClientSecret] = createSignal("");
  const [callbackPort, setCallbackPort] = createSignal(String(DEFAULT_ATLASSIAN_OAUTH_PORT));
  const [portTouched, setPortTouched] = createSignal(false);

  const [mcpIssueKey, setMcpIssueKey] = createSignal("");
  const [mcpIssueTouched, setMcpIssueTouched] = createSignal(false);
  const [mcpIssueBusy, setMcpIssueBusy] = createSignal(false);
  const [mcpIssueResult, setMcpIssueResult] = createSignal<JiraMcpIssue | undefined>();
  const [mcpIssueFailure, setMcpIssueFailure] = createSignal<string | undefined>();
  const [mcpDisconnecting, setMcpDisconnecting] = createSignal(false);
  const [mcpDisconnectFailure, setMcpDisconnectFailure] = createSignal<string | undefined>();

  const [fallbackOpen, setFallbackOpen] = createSignal(false);
  const [editor, setEditor] = createSignal<Editor | undefined>();
  const [removal, setRemoval] = createSignal<JiraConnection | undefined>();
  const [accountRemoval, setAccountRemoval] = createSignal<AtlassianAccount | undefined>();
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
  const accountList = () => accounts.data ?? [];
  const mcpSiteUrl = () => {
    const value = mcpSite.data?.trim();
    return value ? value : undefined;
  };
  const storageLabel = () => options.data?.storage_label ?? "macOS Keychain";
  const hostedUnavailable = () => options.data !== undefined && options.data !== null && !options.data.hosted_available;
  const refresh = () => queryClient.invalidateQueries({ queryKey: ["jira"] });

  const accountIds = createMemo(() => new Set(accountList().map((account) => account.id)));
  const sitesForAccount = (accountId: string) => list().filter((connection) => connection.account_id === accountId);
  const standaloneConnections = createMemo(() =>
    list().filter((connection) => connection.account_id === null || connection.account_id === undefined || !accountIds().has(connection.account_id)),
  );

  const siteUrlResult = createMemo(() => normalizeJiraCloudSiteUrl(siteUrl()));
  const siteUrlError = () => {
    if (!siteUrlTouched()) return undefined;
    const res = siteUrlResult();
    return res.ok ? undefined : res.error;
  };
  const parsedPort = createMemo(() => parseOAuthCallbackPort(callbackPort()));
  const previewPort = () => parsedPort() ?? safeOAuthCallbackPort(options.data?.default_callback_port);
  const canStartByo = () => oauthRun() === undefined && clientId().trim() !== "" && clientSecret().trim() !== "" && parsedPort() !== undefined;
  const fallbackInitialSite = () => {
    const res = siteUrlResult();
    return res.ok ? res.origin : "";
  };
  const fallbackInitialKind = (): JiraKind => (siteUrlResult().ok ? "cloud" : "data_center");
  const mcpIssueKeyError = () => (mcpIssueTouched() && mcpIssueKey().trim() === "" ? "Enter an issue key, such as ABC-123." : undefined);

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

  async function startOAuth(mode: "mcp" | "hosted" | "custom"): Promise<void> {
    if (oauthRun() !== undefined) return;
    setLastOAuthMode(mode);
    setHostedUnavailableFailure(false);
    const urlCheck = siteUrlResult();
    if (mode === "mcp") {
      setSiteUrlTouched(true);
      if (!urlCheck.ok) return;
    } else if (mode === "hosted") {
      setSiteUrlTouched(true);
      if (!urlCheck.ok) return;
      if (hostedUnavailable()) {
        setOauthStatus(undefined);
        setHostedUnavailableFailure(true);
        setOauthFailure(
          options.data?.hosted_unavailable_reason ??
            "Hosted Atlassian REST OAuth is not configured in this build. Use a custom OAuth app below, or connect with an API token.",
        );
        return;
      }
    } else {
      if (siteUrl().trim() !== "" && !urlCheck.ok) {
        setSiteUrlTouched(true);
        return;
      }
      if (!canStartByo()) return;
    }
    const runId = `atlassian-oauth-${Date.now()}-${(oauthSequence += 1)}`;
    const normalizedSiteUrl = urlCheck.ok ? urlCheck.origin : null;
    setOauthFailure(undefined);
    setOauthStatus(undefined);
    setOauthRun({ runId, stage: undefined });
    let stop: (() => void) | undefined;
    let openedUrl: string | undefined;
    try {
      stop = await client.onAtlassianOAuthStage((event) => {
        if (event.operation === runId) {
          setOauthRun({ runId, stage: event.stage });
          if (event.stage.stage === "browser" && event.stage.url && openedUrl !== event.stage.url) {
            openedUrl = event.stage.url;
            void client.openUrl(event.stage.url).catch(() => undefined);
          }
        }
      });
      if (mode === "mcp") {
        const connectedOrigin = await client.jiraMcpConnect(urlCheck.ok ? urlCheck.origin : "", runId);
        setMcpIssueResult(undefined);
        setMcpIssueFailure(undefined);
        setMcpDisconnectFailure(undefined);
        await refresh();
        setOauthStatus(`Connected to ${connectedOrigin} via Atlassian MCP (issue lookup).`);
      } else {
        const port = parsedPort();
        const result = await client.atlassianOAuthStart(
          mode === "hosted"
            ? { runId, siteUrl: normalizedSiteUrl, clientId: null, clientSecret: null, callbackPort: null }
            : { runId, siteUrl: normalizedSiteUrl, clientId: clientId().trim(), clientSecret: clientSecret().trim(), callbackPort: port ?? null },
        );
        if (mode === "custom") {
          setClientSecret("");
        }
        await refresh();
        const count = result.connections.length;
        setOauthStatus(`Signed in as ${result.account.display_name} (${count} ${count === 1 ? "site" : "sites"} connected).`);
      }
    } catch (error) {
      if (!(error instanceof IpcError && error.kind === "cancelled")) {
        setOauthFailure(platformFailure(error).message);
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
    }
  }

  async function lookupMcpIssue(): Promise<void> {
    setMcpIssueTouched(true);
    const key = mcpIssueKey().trim();
    if (key === "" || mcpIssueBusy()) return;
    setMcpIssueBusy(true);
    setMcpIssueFailure(undefined);
    try {
      const issue = await client.jiraMcpIssue(key);
      setMcpIssueResult(issue);
    } catch (error) {
      setMcpIssueResult(undefined);
      setMcpIssueFailure(platformFailure(error).message);
    } finally {
      setMcpIssueBusy(false);
    }
  }

  async function disconnectMcp(): Promise<void> {
    if (mcpDisconnecting()) return;
    setMcpDisconnecting(true);
    setMcpDisconnectFailure(undefined);
    try {
      await client.jiraMcpDisconnect();
      setMcpIssueResult(undefined);
      setMcpIssueFailure(undefined);
      setOauthStatus(undefined);
      await refresh();
    } catch (error) {
      setMcpDisconnectFailure(platformFailure(error).message);
    } finally {
      setMcpDisconnecting(false);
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
      recordSync(connection.id, { kind: "failed", message: platformFailure(error).message });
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
      setFailure(platformFailure(error).message);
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
      setFailure(platformFailure(error).message);
    }
    await refresh();
  }

  async function confirmAccountRemoval(): Promise<void> {
    const account = accountRemoval();
    setAccountRemoval(undefined);
    if (account === undefined) return;
    setFailure(undefined);
    try {
      await client.atlassianAccountRemove(account.id);
    } catch (error) {
      setFailure(platformFailure(error).message);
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
              : `OAuth refresh token stored in ${account?.storage_label ?? storageLabel()}, never in plaintext SQLite.`}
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
              <span class="chip chip-success">
                <Icon name="check" size={14} />
                Connected as {outcome().name}
              </span>
            </p>
          )}
        </Show>
        <Show when={syncOutcome()?.kind === "ok" ? (syncOutcome() as Extract<SyncResult, { kind: "ok" }>) : undefined}>
          {(outcome) => (
            <p class="field-note" role="status">
              <Icon name="check" size={14} /> {outcome().message}
            </p>
          )}
        </Show>
        <Show when={syncOutcome()?.kind === "failed" ? (syncOutcome() as Extract<SyncResult, { kind: "failed" }>) : undefined}>
          {(outcome) => (
            <p class="field-note error" role="alert">
              {outcome().message}
            </p>
          )}
        </Show>
        <Show when={failed()}>
          {(problem) => (
            <div class="alert" role="alert">
              <strong>{problem().message}</strong>
              <Show when={problem().action && isLegacy(connection)}>
                <p>The token was refused (it may have expired). Issue chips from this site show their key only until you paste a new token.</p>
              </Show>
              <div class="acts">
                <Show when={problem().action && isLegacy(connection)}>
                  <button type="button" class="btn sm" onClick={() => setEditor({ kind: "edit", connection })}>
                    Edit connection
                  </button>
                </Show>
                <button type="button" class="btn sm" onClick={() => void testConnection(connection)}>
                  Test again
                </button>
              </div>
            </div>
          )}
        </Show>
      </section>
    );
  };

  const stageBrowserUrl = () => {
    const stage = oauthRun()?.stage;
    return stage?.stage === "browser" ? stage.url : undefined;
  };

  return (
    <div class="jira-settings-stack">
      <div class="provider-head-row" id={settingAnchor("jira")} tabindex={-1}>
        <h2>Jira</h2>
      </div>

      <section class="settings-card jira-oauth-card" aria-label="Atlassian Cloud sign-in">
        <div class="settings-card-head">
          <div class="settings-card-head-title">
            <h3>Atlassian Cloud</h3>
          </div>
          <div class="settings-card-head-meta">
            <span class="status-chip ok">
              <Icon name="lock" size={14} />
              OAuth 2.0 (MCP)
            </span>
          </div>
        </div>
        <div class="settings-card-body">
          <p class="setting-note">
            Enter your Jira Cloud site URL to sign in automatically with Atlassian MCP OAuth for issue lookup — no API token or custom OAuth app required. For full REST boards, sprints, and sync, use REST OAuth under Advanced or an API token below.
          </p>

          <Show
            when={oauthRun()}
            fallback={
              <>
                <form
                  class="jira-oauth-primary-form"
                  aria-label="Jira Cloud OAuth sign-in"
                  onSubmit={(event) => {
                    event.preventDefault();
                    void startOAuth("mcp");
                  }}
                >
                  <div class="jira-oauth-primary-row">
                    <label class="field">
                      <span class="field-label">Jira Cloud site URL</span>
                      <span class="input" classList={{ invalid: siteUrlError() !== undefined }}>
                        <input
                          type="text"
                          inputMode="url"
                          class="mono"
                          aria-label="Jira Cloud site URL"
                          aria-invalid={siteUrlError() !== undefined}
                          placeholder="https://your-site.atlassian.net"
                          spellcheck={false}
                          autocapitalize="off"
                          autocomplete="off"
                          value={siteUrl()}
                          onInput={(event) => {
                            setSiteUrl(event.currentTarget.value);
                            if (oauthFailure() !== undefined) {
                              setOauthFailure(undefined);
                              setHostedUnavailableFailure(false);
                            }
                          }}
                        />
                      </span>
                      <Show when={siteUrlError()}>{(text) => <span class="field-note error">{text()}</span>}</Show>
                    </label>
                    <button type="submit" class="btn primary">
                      <Icon name="key" size={14} />
                      Sign in with Atlassian
                    </button>
                  </div>
                </form>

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
                        Connect with hosted Atlassian REST OAuth (3LO) for full board sync, sprints, transitions, and comments.
                      </p>
                      <Show when={hostedUnavailable() && !hostedUnavailableFailure()}>
                        <p class="field-note" role="note">
                          <Icon name="warning" size={14} />{" "}
                          {options.data?.hosted_unavailable_reason ??
                            "Hosted Atlassian OAuth is not configured in this build. Use a custom OAuth app below, or connect with an API token."}
                        </p>
                      </Show>
                      <div class="jira-oauth-actions">
                        <button type="button" class="btn" onClick={() => void startOAuth("hosted")}>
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
                        void startOAuth("custom");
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
                  </Show>
                </div>
              </>
            }
          >
            {(run) => (
              <div class="jira-oauth-progress" aria-busy="true">
                <p class="setting-note" role="status">
                  <span class="busy-spinner" aria-hidden="true" />
                  {oauthStageLabel(run().stage)}
                </p>
                <Show when={stageBrowserUrl()}>
                  {(url) => <CopyField label="Authorization URL" value={url()} />}
                </Show>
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
                    Cancel
                  </button>
                </div>
              </div>
            )}
          </Show>

          <p class="field-note">
            <Icon name="lock" size={14} /> OAuth refresh tokens are stored in {storageLabel()}, never in plaintext SQLite.
          </p>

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
                      <button type="button" class="btn sm" onClick={() => void startOAuth(lastOAuthMode())}>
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
                      Use custom OAuth app
                    </button>
                    <button
                      type="button"
                      class="btn sm"
                      onClick={() => {
                        setFallbackOpen(true);
                        setOauthFailure(undefined);
                        setHostedUnavailableFailure(false);
                      }}
                    >
                      Use API token
                    </button>
                  </Show>
                </div>
              </div>
            )}
          </Show>
          <Show when={options.error}>
            {(error) => (
              <p class="field-note error" role="alert">
                {platformFailure(error()).message}
              </p>
            )}
          </Show>
        </div>
      </section>

      <Show when={mcpSiteUrl()}>
        {(site) => (
          <section class="card jira-card jira-mcp-card" aria-label="Atlassian MCP connection">
            <div class="card-head">
              <span class="provider-logo neutral" aria-hidden="true">
                <Icon name="issue" />
              </span>
              <span class="provider-name">
                <strong class="mono">{siteHost(site())}</strong>
                <span class="setting-note">Connected via Atlassian MCP ({site()})</span>
              </span>
              <span class="status-chip ok">MCP OAuth</span>
              <span class="status-chip info">Issue lookup only</span>
              <div class="jira-site-controls">
                <button
                  type="button"
                  class="btn sm text-danger"
                  aria-label="Disconnect Atlassian MCP"
                  disabled={mcpDisconnecting()}
                  aria-busy={mcpDisconnecting()}
                  onClick={() => void disconnectMcp()}
                >
                  <Icon name="close" size={14} />
                  {mcpDisconnecting() ? "Disconnecting…" : "Disconnect"}
                </button>
              </div>
            </div>
            <p class="setting-note">
              MCP supports issue lookup only. REST boards, sprints, transitions, and background sync require a REST connection below.
            </p>
            <form
              class="jira-mcp-lookup-form"
              aria-label="Look up Jira issue via MCP"
              onSubmit={(event) => {
                event.preventDefault();
                void lookupMcpIssue();
              }}
            >
              <div class="jira-mcp-lookup-row">
                <label class="field">
                  <span class="field-label">Issue key</span>
                  <span class="input" classList={{ invalid: mcpIssueKeyError() !== undefined }}>
                    <input
                      type="text"
                      class="mono"
                      aria-label="Jira issue key"
                      aria-invalid={mcpIssueKeyError() !== undefined}
                      placeholder="ABC-123"
                      spellcheck={false}
                      autocapitalize="characters"
                      autocomplete="off"
                      value={mcpIssueKey()}
                      onInput={(event) => {
                        setMcpIssueKey(event.currentTarget.value);
                        if (mcpIssueFailure() !== undefined) setMcpIssueFailure(undefined);
                      }}
                    />
                  </span>
                  <Show when={mcpIssueKeyError()}>{(text) => <span class="field-note error">{text()}</span>}</Show>
                </label>
                <button type="submit" class="btn sm primary" disabled={mcpIssueBusy()} aria-busy={mcpIssueBusy()}>
                  {mcpIssueBusy() ? "Looking up…" : "Get issue"}
                </button>
              </div>
            </form>
            <Show when={mcpIssueResult()}>
              {(issue) => (
                <div class="jira-mcp-issue" role="status">
                  <strong class="mono">{issue().key}</strong>
                  <span class="jira-mcp-issue-summary">{issue().summary}</span>
                  <span class="status-chip info">{issue().status}</span>
                </div>
              )}
            </Show>
            <Show when={mcpIssueFailure()}>
              {(text) => (
                <div class="alert" role="alert">
                  <p>{text()}</p>
                  <div class="jira-oauth-alert-actions">
                    <button type="button" class="btn sm" disabled={mcpIssueBusy()} onClick={() => void lookupMcpIssue()}>
                      Retry
                    </button>
                  </div>
                </div>
              )}
            </Show>
            <Show when={mcpDisconnectFailure()}>
              {(text) => (
                <p class="field-note error" role="alert">
                  {text()}
                </p>
              )}
            </Show>
          </section>
        )}
      </Show>

      <Show when={connections.isPending}>
        <p class="setting-note" role="status" aria-busy="true">
          Loading Jira connections…
        </p>
      </Show>

      <Show when={connections.isSuccess && !mcpSite.isPending && list().length === 0 && accountList().length === 0 && !mcpSiteUrl()}>
        <p class="setting-note">
          No Jira site is connected. Sign in with Atlassian above, or connect a Jira Data Center or API token site below.
        </p>
      </Show>

      <For each={accountList()}>
        {(account) => {
          const sites = () => sitesForAccount(account.id);
          return (
            <section class="jira-account-group" aria-label={`Atlassian account ${account.display_name}`}>
              <div class="jira-account-head">
                <div class="jira-account-identity">
                  <span class="provider-logo neutral" aria-hidden="true">
                    <Icon name="identity" />
                  </span>
                  <strong>{account.display_name}</strong>
                  <Show when={account.email}>
                    {(email) => <span class="setting-note">{email()}</span>}
                  </Show>
                  <span class="status-chip info">
                    {account.auth_kind === "hosted" ? "Atlassian OAuth" : "Custom OAuth app"}
                  </span>
                </div>
                <button
                  type="button"
                  class="btn sm text-danger"
                  aria-label={`Sign out ${account.display_name}`}
                  onClick={() => setAccountRemoval(account)}
                >
                  Sign out
                </button>
              </div>
              <div class="jira-account-sites">
                <For
                  each={sites()}
                  fallback={<p class="setting-note">No Jira sites discovered for this Atlassian account.</p>}
                >
                  {(connection) => renderSiteCard(connection, account)}
                </For>
              </div>
            </section>
          );
        }}
      </For>

      <Show when={standaloneConnections().length > 0}>
        <For each={standaloneConnections()}>{(connection) => renderSiteCard(connection)}</For>
      </Show>

      <Show when={editor()?.kind === "edit" ? editor() : undefined} keyed>
        {(current) => (
          <ConnectCard
            editor={current}
            closable={true}
            onClose={() => setEditor(undefined)}
            onSaved={() => void refresh()}
          />
        )}
      </Show>

      <section class="settings-card" aria-label="Jira Data Center and API token">
        <button
          type="button"
          class="jira-fallback-toggle"
          aria-expanded={fallbackOpen()}
          onClick={() => setFallbackOpen((open) => !open)}
        >
          <span>Jira Data Center &amp; API Token</span>
          <span class="jira-fallback-chevron" aria-hidden="true">
            <Icon name="chevron" size={16} />
          </span>
        </button>
        <Show when={fallbackOpen()}>
          <div class="settings-card-body">
            <p class="setting-note">
              Connect a self-hosted Jira Data Center server with a personal access token, or Jira Cloud with a legacy API token.
            </p>
            <ConnectCard
              editor={{ kind: "add" }}
              closable={true}
              initialSite={fallbackInitialSite()}
              initialKind={fallbackInitialKind()}
              onClose={() => setFallbackOpen(false)}
              onSaved={() => {
                setFallbackOpen(false);
                void refresh();
              }}
            />
          </div>
        </Show>
      </section>

      <Show when={connections.error}>{(error) => <p class="field-note error" role="alert">{platformFailure(error()).message}</p>}</Show>
      <Show when={accounts.error}>{(error) => <p class="field-note error" role="alert">{platformFailure(error()).message}</p>}</Show>
      <Show when={failure()}>
        {(text) => (
          <p class="field-note error" role="alert">
            {text()}
          </p>
        )}
      </Show>
      <Show when={list().length > 0}>
        <p class="field-note">Keys from enabled connected sites are recognised in every repository.</p>
      </Show>
      <Show when={removal()} keyed>
        {(connection) => (
          <ConfirmDialog
            copy={removeJiraConnectionCopy(connection.host, connection.display_name)}
            onConfirm={() => void confirmRemoval()}
            onCancel={() => setRemoval(undefined)}
          />
        )}
      </Show>
      <Show when={accountRemoval()} keyed>
        {(account) => (
          <ConfirmDialog
            copy={removeAccountCopy(account, sitesForAccount(account.id))}
            onConfirm={() => void confirmAccountRemoval()}
            onCancel={() => setAccountRemoval(undefined)}
          />
        )}
      </Show>
    </div>
  );
}
