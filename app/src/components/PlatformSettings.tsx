import { createForm } from "@tanstack/solid-form";
import { useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import type { PlatformConnection } from "../ipc/bindings/PlatformConnection";
import type { PlatformKind } from "../ipc/bindings/PlatformKind";
import type { PlatformOAuthMethod } from "../ipc/bindings/PlatformOAuthMethod";
import type { PlatformOAuthStage } from "../ipc/bindings/PlatformOAuthStage";
import { client, IpcError } from "../ipc/client";
import { useApp } from "../state/app";
import { takeConnectKind } from "../state/connectRequest";
import { removeConnectionCopy } from "../state/confirmCopy";
import { cardOfPlatform, CONNECTION_FIELDS, connectionFieldProblem, PLATFORM_CARDS, platformFailure, type ConnectionProblem, type ConnectionProblems, type PlatformFailure } from "../state/platformModel";
import { platformConnectionsOptions } from "../state/platformQueries";
import { platformKeys } from "../state/queryKeys";
import { useQuery } from "../state/query";
import { createSettled } from "../state/settled";
import { settingAnchor } from "../state/settingsSearch";
import { ConfirmDialog } from "./ConfirmDialog";
import { CopyField } from "./SignInPanel";
import { DialogFrame } from "./DialogFrame";
import { Icon } from "./Icon";
import { tip } from "./Tooltip";

export type PlatformDialogStart = { kind: "add"; platform?: PlatformKind } | { kind: "edit"; connection: PlatformConnection };

type TestResult = { kind: "ok"; login: string } | { kind: "failed"; failure: PlatformFailure };

const INSECURE_WARNING =
  "Use this only for a self-hosted server with a self-signed certificate. YForge will then accept any certificate the server shows, so anyone on your network could read your token and your code. Leave it off for github.com, gitlab.com, and bitbucket.org.";

export function PlatformGlyph(props: { kind: PlatformKind }) {
  return (
    <span class="provider-logo neutral" aria-hidden="true">
      <Icon name={cardOfPlatform(props.kind).icon} />
    </span>
  );
}

let platformOperationSequence = 0;

function ConnectionDialog(props: { start: PlatformDialogStart; onClose: () => void; onSaved: () => void }) {
  const editing = () => (props.start.kind === "edit" ? props.start.connection : undefined);
  const [failure, setFailure] = createSignal<string | undefined>();
  const [touched, setTouched] = createSignal(false);
  const [nameEdited, setNameEdited] = createSignal(editing() !== undefined);
  const [authMethod, setAuthMethod] = createSignal<"token" | "oauth">(editing()?.auth_method === "o_auth" ? "oauth" : "token");
  const [clientId, setClientId] = createSignal(editing()?.oauth_client_id ?? "");
  const [clientSecret, setClientSecret] = createSignal("");
  const [oauthBusy, setOauthBusy] = createSignal(false);
  const [oauthStage, setOauthStage] = createSignal<PlatformOAuthStage | undefined>();
  const [oauthOperation, setOauthOperation] = createSignal<string | undefined>();
  const form = createForm(() => ({
    defaultValues: {
      kind: (editing()?.kind ?? (props.start.kind === "add" ? props.start.platform : undefined) ?? "github") as PlatformKind,
      host: editing()?.host ?? "",
      name: editing()?.name ?? cardOfPlatform((props.start.kind === "add" ? props.start.platform : undefined) ?? "github").title,
      token: "",
      insecureTls: editing()?.insecure_tls ?? false,
    },
    onSubmit: async ({ value }) => {
      setFailure(undefined);
      try {
        await client.platformConnectionAdd(value.kind, value.host.trim(), value.name.trim(), value.token.trim(), value.insecureTls);
      } catch (error) {
        setFailure(platformFailure(error).message);
        return;
      }
      const previous = editing();
      if (previous !== undefined) {
        try {
          await client.platformConnectionRemove(previous.id);
        } catch (error) {
          props.onSaved();
          setFailure(`The new connection was saved, but the old one could not be removed: ${platformFailure(error).message}`);
          return;
        }
      }
      props.onSaved();
      props.onClose();
    },
  }));
  const values = form.useSelector((state) => state.values);
  const problems = createSettled(
    () => ({ host: values().host, name: values().name, token: values().token, client_id: clientId(), oauth: authMethod() === "oauth" }),
    async (draft) => {
      const fields: readonly ConnectionProblem[] = draft.oauth ? ["host", "name", "client_id"] : CONNECTION_FIELDS;
      const entries = await Promise.all(fields.map(async (field) => [field, await connectionFieldProblem(field, draft[field] ?? "")] as const));
      return Object.fromEntries(entries.filter(([, problem]) => problem !== undefined)) as ConnectionProblems;
    },
  );
  const shown = (field: ConnectionProblem) => (touched() ? problems()?.[field] : undefined);
  const latestProblems = () => problems() ?? {};
  const blocked = () => oauthBusy() || problems.pending() || Object.keys(latestProblems()).length > 0;
  const isBitbucketDataCenter = () => values().kind === "bitbucket" && values().host.trim() !== "" && values().host.trim().toLowerCase() !== "bitbucket.org";
  async function startOAuth(method: PlatformOAuthMethod): Promise<void> {
    setTouched(true);
    if (blocked()) return;
    setFailure(undefined);
    const operationId = `platform-${Date.now()}-${(platformOperationSequence += 1)}`;
    setOauthOperation(operationId);
    setOauthStage(undefined);
    setOauthBusy(true);
    let stop: (() => void) | undefined;
    try {
      stop = await client.onPlatformSignIn((event) => {
        if (event.operation === operationId) setOauthStage(event.stage);
      });
      await client.platformOAuthSignIn({
        operationId,
        existingId: editing()?.id ?? null,
        kind: values().kind,
        host: values().host.trim(),
        name: values().name.trim(),
        clientId: clientId().trim(),
        clientSecret: clientSecret().trim() === "" ? null : clientSecret(),
        insecureTls: values().insecureTls,
        method,
      });
      props.onSaved();
      props.onClose();
    } catch (error) {
      if (!(error instanceof IpcError && error.kind === "cancelled")) setFailure(platformFailure(error).message);
    } finally {
      stop?.();
      setOauthBusy(false);
      setOauthOperation(undefined);
    }
  }
  const cancelOAuth = () => {
    const operation = oauthOperation();
    if (operation !== undefined) void client.operationCancel(operation).catch(() => undefined);
  };
  const choose = (kind: PlatformKind) => {
    form.setFieldValue("kind", kind);
    if (!nameEdited()) form.setFieldValue("name", cardOfPlatform(kind).title);
  };

  return (
    <DialogFrame title={editing() === undefined ? "Add a platform connection" : "Edit connection"} onEscape={props.onClose}>
      <form
        class="entry-form"
        onSubmit={(event) => {
          event.preventDefault();
          setTouched(true);
          if (authMethod() === "oauth") return;
          if (!blocked() && !form.state.isSubmitting) void form.handleSubmit();
        }}
      >
        <div class="segmented" role="radiogroup" aria-label="Platform">
          <For each={PLATFORM_CARDS}>
            {(card) => (
              <button type="button" role="radio" aria-checked={values().kind === card.kind} classList={{ on: values().kind === card.kind }} onClick={() => choose(card.kind)}>
                <Icon name={card.icon} />
                {card.title}
              </button>
            )}
          </For>
        </div>
        <div class="field">
          <span class="field-label">Authentication</span>
          <div class="segmented" aria-label="Authentication">
            <button type="button" aria-pressed={authMethod() === "token"} classList={{ on: authMethod() === "token" }} onClick={() => setAuthMethod("token")}>
              Personal access token
            </button>
            <button type="button" aria-pressed={authMethod() === "oauth"} classList={{ on: authMethod() === "oauth" }} onClick={() => setAuthMethod("oauth")}>
              OAuth sign-in
            </button>
          </div>
          <Show when={isBitbucketDataCenter()}>
            <span class="field-note">Bitbucket Data Center uses personal access tokens; paste an HTTP access token instead.</span>
          </Show>
        </div>
        <label class="field">
          <span class="field-label">Host</span>
          <span class="input" classList={{ invalid: shown("host") !== undefined }}>
            <form.Field name="host">
              {(field) => (
                <input
                  type="text"
                  spellcheck={false}
                  autocapitalize="off"
                  aria-label="Host"
                  placeholder={cardOfPlatform(values().kind).hostPlaceholder}
                  ref={(element) => queueMicrotask(() => element.focus())}
                  value={field().state.value}
                  aria-invalid={shown("host") !== undefined}
                  onInput={(event) => field().handleChange(event.currentTarget.value)}
                />
              )}
            </form.Field>
          </span>
          <Show when={shown("host")} fallback={<span class="field-note">The address you clone from, without https:// or a path.</span>}>
            {(text) => <span class="field-note error">{text()}</span>}
          </Show>
        </label>
        <label class="field">
          <span class="field-label">Name</span>
          <span class="input" classList={{ invalid: shown("name") !== undefined }}>
            <form.Field name="name">
              {(field) => (
                <input
                  type="text"
                  aria-label="Name"
                  value={field().state.value}
                  aria-invalid={shown("name") !== undefined}
                  onInput={(event) => {
                    setNameEdited(true);
                    field().handleChange(event.currentTarget.value);
                  }}
                />
              )}
            </form.Field>
          </span>
          <Show when={shown("name")}>{(text) => <span class="field-note error">{text()}</span>}</Show>
        </label>
        <Show when={authMethod() === "oauth"}>
          <label class="field">
            <span class="field-label">OAuth Client ID</span>
            <span class="input" classList={{ invalid: shown("client_id") !== undefined }}>
              <input type="text" spellcheck={false} autocapitalize="off" aria-label="OAuth client ID" placeholder="OAuth client ID" value={clientId()} aria-invalid={shown("client_id") !== undefined} onInput={(event) => setClientId(event.currentTarget.value)} />
            </span>
            <Show when={shown("client_id")} fallback={<span class="field-note">The client ID of the OAuth application you registered with the platform.</span>}>
              {(text) => <span class="field-note error">{text()}</span>}
            </Show>
          </label>
          <label class="field">
            <span class="field-label">Client secret</span>
            <span class="input">
              <input type="password" autocomplete="off" aria-label="Client secret" placeholder="Optional (required for confidential Bitbucket apps)" value={clientSecret()} onInput={(event) => setClientSecret(event.currentTarget.value)} />
            </span>
            <span class="field-note">Stored unencrypted in the YForge database and never shown again.</span>
          </label>
          <div class="sign-in-run">
            <Show when={oauthBusy()}>
              <p class="setting-note" role="status" aria-busy="true">
                Signing in… finish in your browser or with the code below.
              </p>
              <Show when={oauthStage()?.kind === "device_code" ? (oauthStage() as Extract<PlatformOAuthStage, { kind: "device_code" }>) : undefined}>
                {(stage) => (
                  <>
                    <CopyField label="Address" value={stage().url} />
                    <CopyField label="Code" value={stage().code} />
                  </>
                )}
              </Show>
              <button type="button" class="btn sm" onClick={cancelOAuth}>
                <Icon name="close" size={14} />
                Cancel sign-in
              </button>
            </Show>
            <Show when={!oauthBusy()}>
              <div class="hrow">
                <button type="button" class="btn sm" onClick={() => void startOAuth("browser")}>
                  <Icon name="key" size={14} />
                  Sign in with browser
                </button>
                <Show when={values().kind === "github"}>
                  <button type="button" class="btn sm" onClick={() => void startOAuth("device_code")}>
                    <Icon name="terminal" size={14} />
                    No browser? Use a code
                  </button>
                </Show>
              </div>
            </Show>
          </div>
        </Show>
        <Show when={authMethod() === "token"}>
        <label class="field">
          <span class="field-label">Access token</span>
          <span class="input" classList={{ invalid: shown("token") !== undefined }}>
            <form.Field name="token">
              {(field) => (
                <input
                  type="password"
                  autocomplete="off"
                  aria-label="Access token"
                  placeholder={editing() === undefined ? "Paste your personal access token" : "Paste a new token"}
                  value={field().state.value}
                  aria-invalid={shown("token") !== undefined}
                  onInput={(event) => field().handleChange(event.currentTarget.value)}
                />
              )}
            </form.Field>
          </span>
          <Show when={shown("token")} fallback={<span class="field-note">{editing() === undefined ? "Stored unencrypted in the YForge database and never shown again." : "The saved token is never shown. Paste a new one; YForge tests it before saving."}</span>}>
            {(text) => <span class="field-note error">{text()}</span>}
          </Show>
        </label>
        </Show>
        <label class="choice">
          <form.Field name="insecureTls">
            {(field) => <input type="checkbox" checked={field().state.value} onChange={(event) => field().handleChange(event.currentTarget.checked)} />}
          </form.Field>
          <span class="choice-text">Accept an untrusted certificate</span>
        </label>
        <p class="field-note" classList={{ error: values().insecureTls }} role={values().insecureTls ? "alert" : undefined}>
          <Icon name="warning" size={14} /> {INSECURE_WARNING}
        </p>
        <Show when={failure()}>
          {(text) => (
            <p class="field-note error" role="alert">
              {text()}
            </p>
          )}
        </Show>
        <div class="foot">
          <button type="button" class="btn" onClick={props.onClose}>
            Cancel
          </button>
          <Show when={authMethod() === "token"}>
            <button type="submit" class="btn primary" disabled={form.state.isSubmitting} aria-busy={form.state.isSubmitting}>
              {editing() === undefined ? "Add and test connection" : "Save and test connection"}
            </button>
          </Show>
        </div>
      </form>
    </DialogFrame>
  );
}

export function PlatformSettings(props: { initialDialog?: PlatformDialogStart }) {
  const app = useApp();
  const queryClient = useQueryClient();
  const connections = useQuery(platformConnectionsOptions);
  const [dialog, setDialog] = createSignal<PlatformDialogStart | undefined>(props.initialDialog ?? (app.takePlatformAddRequest() ? { kind: "add", platform: takeConnectKind() } : undefined));
  const [removal, setRemoval] = createSignal<PlatformConnection | undefined>();
  const [results, setResults] = createSignal<Record<string, TestResult>>({});
  const [testing, setTesting] = createSignal<ReadonlySet<string>>(new Set());
  const [failure, setFailure] = createSignal<string | undefined>();
  const list = () => connections.data ?? [];
  const refresh = () => queryClient.invalidateQueries({ queryKey: platformKeys.all });

  const record = (id: string, result: TestResult | undefined) =>
    setResults((current) => {
      const { [id]: _dropped, ...rest } = current;
      return result === undefined ? rest : { ...rest, [id]: result };
    });

  async function test(connection: PlatformConnection): Promise<void> {
    setTesting((current) => new Set(current).add(connection.id));
    record(connection.id, undefined);
    try {
      record(connection.id, { kind: "ok", login: await client.platformConnectionTest(connection.id) });
    } catch (error) {
      record(connection.id, { kind: "failed", failure: platformFailure(error) });
    } finally {
      setTesting((current) => new Set([...current].filter((id) => id !== connection.id)));
    }
  }

  async function confirmRemoval(): Promise<void> {
    const connection = removal();
    setRemoval(undefined);
    if (connection === undefined) return;
    setFailure(undefined);
    try {
      await client.platformConnectionRemove(connection.id);
      record(connection.id, undefined);
    } catch (error) {
      setFailure(platformFailure(error).message);
    }
    await refresh();
  }

  return (
    <>
      <h2>Platforms</h2>
      <p class="setting-note">Connect GitHub, GitLab, or Bitbucket to list, create, and merge pull requests for repositories cloned from that host. Tokens are stored unencrypted in the YForge database, so anyone who can read it or its backups can read them; Git itself keeps using your SSH keys and credentials.</p>
      <div class="provider-head-row" id={settingAnchor("platform-connections")} tabindex={-1}>
        <h3>Connections</h3>
        <button type="button" class="btn" onClick={() => setDialog({ kind: "add" })}>
          <Icon name="plus" />
          Add connection
        </button>
      </div>
      <ul class="provider-list" aria-label="Platform connections" aria-busy={connections.isFetching}>
        <For each={list()} fallback={<li class="setting-note">No connections yet. Add one to see pull requests next to your branches.</li>}>
          {(connection) => {
            const result = () => results()[connection.id];
            const busy = () => testing().has(connection.id);
            return (
              <li class="provider-row platform-row">
                <PlatformGlyph kind={connection.kind} />
                <span class="provider-name">
                  <strong>{connection.name}</strong>
                  <span class="setting-note">
                    {cardOfPlatform(connection.kind).title} · <span class="mono">{connection.host}</span>
                  </span>
                  <Show when={connection.auth_method === "o_auth"}>
                    <span class="setting-note">This connected account also authenticates HTTPS Git operations (clone, fetch, pull, push) automatically, without storing tokens in the OS Keychain.</span>
                  </Show>
                </span>
                <Show when={connection.auth_method === "o_auth"}>
                  <span class="chip">OAuth</span>
                  <Show when={connection.login}>
                    {(login) => <span class="mono">@{login()}</span>}
                  </Show>
                </Show>
                <Show when={connection.insecure_tls}>
                  <span class="chip chip-attention">
                    <Icon name="warning" size={14} />
                    Certificate not checked
                  </span>
                </Show>
                <span class="recent-acts">
                  <Show when={connection.auth_method === "o_auth"}>
                    <button type="button" class="btn sm" onClick={() => setDialog({ kind: "edit", connection })}>
                      Reconnect
                    </button>
                  </Show>
                  <button type="button" class="btn sm" disabled={busy()} aria-busy={busy()} onClick={() => void test(connection)}>
                    <Icon name="sync" size={14} />
                    Test
                  </button>
                  <button type="button" class="icon-btn dense" {...tip(`Edit ${connection.name}`)} onClick={() => setDialog({ kind: "edit", connection })}>
                    <Icon name="edit" />
                  </button>
                  <button type="button" class="icon-btn dense" {...tip(`Remove ${connection.name}`)} onClick={() => setRemoval(connection)}>
                    <Icon name="trash" />
                  </button>
                </span>
                <Show when={result()}>
                  {(outcome) => (
                    <Show
                      when={outcome().kind === "failed" ? (outcome() as Extract<TestResult, { kind: "failed" }>).failure : undefined}
                      fallback={
                        <p class="platform-result" role="status">
                          <span class="chip chip-success">
                            <Icon name="check" size={14} />
                            Connected as {(outcome() as Extract<TestResult, { kind: "ok" }>).login}
                          </span>
                        </p>
                      }
                    >
                      {(problem) => (
                        <p class="platform-result field-note error" role="alert">
                          <Icon name="warning" size={14} />
                          {problem().message}
                          <Show when={problem().action}>
                            <button type="button" class="btn sm" onClick={() => setDialog({ kind: "edit", connection })}>
                              Edit connection
                            </button>
                          </Show>
                        </p>
                      )}
                    </Show>
                  )}
                </Show>
              </li>
            );
          }}
        </For>
      </ul>
      <Show when={connections.error}>{(error) => <p class="field-note error" role="alert">{platformFailure(error()).message}</p>}</Show>
      <Show when={failure()}>
        {(text) => (
          <p class="field-note error" role="alert">
            {text()}
          </p>
        )}
      </Show>
      <p class="field-note">GitHub, GitLab, and Bitbucket are named only to say which service a connection reaches; YForge is not affiliated with them.</p>
      <Show when={dialog()} keyed>
        {(start) => <ConnectionDialog start={start} onClose={() => setDialog(undefined)} onSaved={() => void refresh()} />}
      </Show>
      <Show when={removal()} keyed>
        {(connection) => <ConfirmDialog copy={removeConnectionCopy(connection.name, connection.host)} onConfirm={() => void confirmRemoval()} onCancel={() => setRemoval(undefined)} />}
      </Show>
    </>
  );
}
