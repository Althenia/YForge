import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AtlassianAccount } from "../ipc/bindings/AtlassianAccount";
import type { AtlassianOAuthOptions } from "../ipc/bindings/AtlassianOAuthOptions";
import type { JiraConnection } from "../ipc/bindings/JiraConnection";
import type { AtlassianAccountSummary, JiraCloudConnectResult } from "../ipc/client";
import { JiraSettings } from "./JiraSettings";
import { buttonNamed, flush, mountWithApp, type } from "./testkit";

let dispose: (() => void) | undefined;

afterEach(async () => {
  dispose?.();
  dispose = undefined;
  clearMocks();
  await flush();
  document.body.innerHTML = "";
});

const defaultOptions = (overrides: Partial<AtlassianOAuthOptions> = {}): AtlassianOAuthOptions => ({
  hosted_available: false,
  hosted_unavailable_reason: "Hosted Atlassian OAuth is not configured in this build.",
  storage_label: "macOS Keychain",
  default_callback_port: 17492,
  ...overrides,
});

const accountFixture = (overrides: Partial<AtlassianAccount> = {}): AtlassianAccount => ({
  id: "acc-1",
  account_id: "atlassian-uid-1",
  display_name: "Sam Lee",
  email: "sam@acme.test",
  avatar_url: null,
  auth_kind: "mcp_oauth",
  client_id: "yforge-mcp-client",
  exchange_url: null,
  callback_port: 17492,
  scopes: "read:me read:account offline_access read:jira:agent-interface write:jira:agent-interface search:jira:agent-interface",
  storage_label: "macOS Keychain",
  created_at: 1,
  updated_at: 1,
  ...overrides,
});

const oauthSite = (overrides: Partial<JiraConnection> = {}): JiraConnection => ({
  id: "j-oauth-1",
  kind: "cloud",
  auth_method: "mcp_oauth",
  account_id: "acc-1",
  cloud_id: "cloud-1",
  site: "https://acme.atlassian.net",
  host: "acme.atlassian.net",
  email: "sam@acme.test",
  display_name: "Sam Lee",
  projects: [{ key: "ABC", name: "Accounts" }],
  enabled: true,
  last_synced_at: 1700000000,
  sync_error: null,
  capabilities: {
    can_search: true,
    can_comment: true,
    can_transition: true,
    can_edit_issue: true,
    can_assign: true,
    can_download_attachments: false,
  },
  created_at: 1,
  ...overrides,
});

const cloudLegacy = (overrides: Partial<JiraConnection> = {}): JiraConnection => ({
  id: "j1",
  kind: "cloud",
  auth_method: "api_token",
  account_id: null,
  cloud_id: null,
  site: "https://your-site.atlassian.net",
  host: "your-site.atlassian.net",
  email: "you@example.com",
  display_name: "Sam Lee",
  projects: [
    { key: "ABC", name: "Accounts" },
    { key: "WEB", name: "Website" },
  ],
  enabled: true,
  last_synced_at: null,
  sync_error: null,
  capabilities: {
    can_search: true,
    can_comment: true,
    can_transition: true,
    can_edit_issue: true,
    can_assign: true,
    can_download_attachments: true,
  },
  created_at: 1,
  ...overrides,
});

const dataCenter = (overrides: Partial<JiraConnection> = {}): JiraConnection =>
  cloudLegacy({
    id: "j2",
    kind: "data_center",
    auth_method: "pat",
    site: "https://jira.corp-b.internal",
    host: "jira.corp-b.internal",
    email: null,
    projects: [],
    ...overrides,
  });

const input = (host: HTMLElement, label: string) => host.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);

async function mount(
  initial: JiraConnection[],
  handler?: (call: { cmd: string; args: Record<string, unknown> }) => unknown,
  opts: {
    accounts?: AtlassianAccount[];
    accountSummaries?: AtlassianAccountSummary[];
    oauthOptions?: AtlassianOAuthOptions;
    onManageIntegrations?: () => void;
  } = {},
) {
  let list = [...initial];
  let accounts = [...(opts.accounts ?? [])];
  let summaries: AtlassianAccountSummary[] =
    opts.accountSummaries ??
    accounts.map((account) => ({
      account,
      connections: list.filter((conn) => conn.account_id === account.id),
      status: "connected",
    }));
  const oauthOptions = opts.oauthOptions ?? defaultOptions();
  const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
  mockIPC(
    (cmd, args) => {
      const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
      calls.push(call);
      const custom = handler?.(call);
      if (cmd === "atlassian_oauth_options") return oauthOptions;
      if (cmd === "jira_accounts_list") return custom ?? summaries;
      if (cmd === "atlassian_accounts_list") return custom ?? accounts;
      if (cmd === "jira_connections_list") return custom ?? list;
      if (cmd === "jira_field_problem") {
        const value = String(call.args.value ?? "").trim();
        if (value === "") {
          return call.args.field === "site"
            ? "enter the site address, such as https://jira.example.com"
            : call.args.field === "email"
              ? "enter the email address of the Atlassian account that owns the API token"
              : "paste the token";
        }
        return null;
      }
      if (cmd === "jira_cloud_connect" && custom !== undefined) {
        const applyConnect = (result: JiraCloudConnectResult): JiraCloudConnectResult => {
          accounts = [...accounts.filter((a) => a.id !== result.account.id), result.account];
          list = [...list.filter((c) => c.account_id !== result.account.id), ...result.connections];
          summaries = [
            ...summaries.filter((s) => s.account.id !== result.account.id),
            { account: result.account, connections: result.connections, status: "connected" },
          ];
          return result;
        };
        if (custom instanceof Promise) {
          return (custom as Promise<JiraCloudConnectResult>).then(applyConnect);
        }
        return applyConnect(custom as JiraCloudConnectResult);
      }
      if (cmd === "jira_account_disconnect") {
        const accountId = String(call.args.accountId);
        accounts = accounts.filter((entry) => entry.id !== accountId);
        list = list.filter((entry) => entry.account_id !== accountId);
        summaries = summaries.filter((entry) => entry.account.id !== accountId);
        return null;
      }
      if (cmd === "jira_connection_add" && custom !== undefined) list = [...list, custom as JiraConnection];
      if (cmd === "jira_connection_remove") list = list.filter((entry) => entry.id !== call.args.id);
      if (cmd === "jira_connection_set_enabled") {
        list = list.map((entry) => (entry.id === call.args.id ? { ...entry, enabled: Boolean(call.args.enabled) } : entry));
        summaries = summaries.map((summary) => ({
          ...summary,
          connections: summary.connections.map((entry) =>
            entry.id === call.args.id ? { ...entry, enabled: Boolean(call.args.enabled) } : entry,
          ),
        }));
        return null;
      }
      if (cmd === "atlassian_account_remove") {
        const accountId = String(call.args.accountId);
        accounts = accounts.filter((entry) => entry.id !== accountId);
        list = list.filter((entry) => entry.account_id !== accountId);
        summaries = summaries.filter((entry) => entry.account.id !== accountId);
        return null;
      }
      return custom ?? null;
    },
    { shouldMockEvents: true },
  );
  const view = mountWithApp(() => <JiraSettings onManageIntegrations={opts.onManageIntegrations} />);
  dispose = view.dispose;
  await flush(40);
  return { ...view, calls };
}

describe("Settings → Jira (S39)", () => {
  it("leads in Not Connected state with a single one-click Connect to Jira button without upfront site URL, token, or developer setup (Image 4)", async () => {
    let resolveConnect: ((value: JiraCloudConnectResult) => void) | undefined;
    let startedRunId = "";
    const { host, calls } = await mount([], (call) => {
      if (call.cmd === "jira_cloud_connect") {
        startedRunId = String(call.args.runId);
        return new Promise<JiraCloudConnectResult>((resolve) => {
          resolveConnect = resolve;
        });
      }
      return undefined;
    });

    expect(host.textContent).toContain("Not Connected");
    expect(input(host, "Jira Cloud site URL")).toBeNull();
    expect(input(host, "OAuth Client ID")).toBeNull();

    const connectBtn = buttonNamed(host, "Connect to Jira");
    expect(connectBtn).toBeDefined();
    connectBtn?.click();
    await flush();

    expect(calls.find((call) => call.cmd === "jira_cloud_connect")?.args).toEqual({
      runId: startedRunId,
      siteUrl: null,
    });

    await emit("atlassian-oauth-stage", {
      operation: startedRunId,
      stage: { stage: "browser", url: "https://auth.atlassian.com/authorize?state=1" },
    });
    await flush();
    expect(host.textContent).toContain("Waiting for Atlassian consent…");

    buttonNamed(host, "Cancel sign-in")?.click();
    await flush();
    expect(calls.some((call) => call.cmd === "atlassian_oauth_cancel" && call.args.runId === startedRunId)).toBe(true);
    expect(buttonNamed(host, "Connect to Jira")).toBeDefined();
    resolveConnect?.({ account: accountFixture(), connections: [oauthSite()], selected_connection_id: "j-oauth-1" });
    await flush();
  });

  it("renders a connected Jira Cloud profile card with identity, sites, Disconnect confirmation, Connect another account, and Manage integrations (Image 2)", async () => {
    const acc = accountFixture();
    const siteA = oauthSite({ id: "s1", host: "acme.atlassian.net", enabled: true });
    const siteB = oauthSite({
      id: "s2",
      host: "beta.atlassian.net",
      site: "https://beta.atlassian.net",
      enabled: false,
      sync_error: "Rate limited by Jira",
    });
    const onManageIntegrations = vi.fn();
    const { host, calls } = await mount(
      [siteA, siteB],
      (call) => {
        if (call.cmd === "jira_my_issues") {
          return {
            issues: [
              {
                key: "ABC-1",
                summary: "Fix",
                status: "To Do",
                status_category: "todo",
                issue_type: "Task",
                project: "ABC",
                assignee: "Sam Lee",
                updated_at: "2026-12-12T00:00:00.000+0000",
                web_url: "https://acme.atlassian.net/browse/ABC-1",
                connection_id: "s1",
              },
            ],
            total: 1,
            capped: false,
          };
        }
        if (call.cmd === "jira_cloud_connect") {
          return {
            account: accountFixture({ id: "acc-2", display_name: "Alex Rivera", email: "alex@beta.test" }),
            connections: [oauthSite({ id: "s3", account_id: "acc-2", host: "gamma.atlassian.net", site: "https://gamma.atlassian.net" })],
            selected_connection_id: "s3",
          };
        }
        return undefined;
      },
      { accounts: [acc], onManageIntegrations },
    );

    const profileCard = host.querySelector('section[aria-label="Atlassian account Sam Lee"]');
    expect(profileCard).not.toBeNull();
    expect(profileCard?.textContent).toContain("Sam Lee");
    expect(profileCard?.textContent).toContain("sam@acme.test");
    expect(profileCard?.textContent).toContain("acme.atlassian.net");
    expect(profileCard?.textContent).toContain("beta.atlassian.net");
    expect(profileCard?.textContent).toContain("Rate limited by Jira");

    const toggle = host.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Enable beta.atlassian.net"]');
    expect(toggle?.getAttribute("aria-checked")).toBe("false");
    toggle?.click();
    await flush();
    expect(calls.some((call) => call.cmd === "jira_connection_set_enabled" && call.args.id === "s2" && call.args.enabled === true)).toBe(true);

    host.querySelector<HTMLButtonElement>('button[aria-label="Sync acme.atlassian.net"]')?.click();
    await flush();
    expect(calls.some((call) => call.cmd === "jira_my_issues" && call.args.id === "s1")).toBe(true);

    buttonNamed(host, "Manage integrations")?.click();
    expect(onManageIntegrations).toHaveBeenCalledTimes(1);

    buttonNamed(host, "Connect another account")?.click();
    await flush(40);
    expect(calls.some((call) => call.cmd === "jira_cloud_connect" && call.args.siteUrl === null)).toBe(true);
    expect(host.textContent).toContain("Alex Rivera");

    host.querySelector<HTMLButtonElement>('button[aria-label="Disconnect Sam Lee"]')?.click();
    await flush();
    const dialog = host.querySelector('[role="alertdialog"]') as HTMLElement;
    expect(dialog).not.toBeNull();
    expect(dialog.textContent).toContain("Sam Lee");
    buttonNamed(dialog, "Disconnect")?.click();
    await flush(40);
    expect(calls.some((call) => call.cmd === "jira_account_disconnect" && call.args.accountId === "acc-1")).toBe(true);
    expect(host.textContent).toContain("Alex Rivera");
  });

  it("offers a dedicated sibling Jira Data Center (host + PAT) setup alongside Jira Cloud (Image 1)", async () => {
    const { host, calls } = await mount([], (call) => (call.cmd === "jira_connection_add" ? dataCenter() : undefined));

    const dcSection = host.querySelector('section[aria-label="Jira Data Center"]') as HTMLElement;
    expect(dcSection).not.toBeNull();

    type(input(dcSection, "Jira Server URL")!, " https://jira.corp-b.internal ");
    type(input(dcSection, "Personal access token")!, "pat-secret-123");
    await flush(40);
    buttonNamed(dcSection, "Connect Jira Data Center")?.click();
    await flush(40);

    expect(calls.find((call) => call.cmd === "jira_connection_add")?.args).toEqual({
      kind: "data_center",
      site: "https://jira.corp-b.internal",
      email: null,
      token: "pat-secret-123",
    });
  });

  it("keeps Advanced REST OAuth (hosted and custom OAuth app) available without blocking one-click Cloud Connect", async () => {
    const acc = accountFixture({ auth_kind: "custom" });
    const site = oauthSite({ auth_method: "oauth_cloud" });
    const { host, calls } = await mount(
      [],
      (call) => {
        if (call.cmd === "atlassian_oauth_start") return { account: acc, sites: [], connections: [site] };
        return undefined;
      },
      { oauthOptions: defaultOptions({ hosted_available: true }) },
    );

    buttonNamed(host, "Advanced")?.click();
    await flush();
    expect(buttonNamed(host, "Sign in with hosted REST OAuth")).toBeDefined();

    type(input(host, "OAuth Client ID")!, "my-client-id");
    type(input(host, "OAuth Client Secret")!, "my-client-secret");
    await flush();
    buttonNamed(host, "Sign in with custom OAuth app")?.click();
    await flush(40);

    expect(calls.find((call) => call.cmd === "atlassian_oauth_start")?.args).toMatchObject({
      clientId: "my-client-id",
      clientSecret: "my-client-secret",
    });
  });

  it("lists legacy standalone connections with unencrypted SQLite storage note, Test, Replace token, and Remove confirmation", async () => {
    const { host, calls } = await mount([cloudLegacy(), dataCenter()], (call) => {
      if (call.cmd === "jira_connection_test") return "Sam Lee";
      if (call.cmd === "jira_connection_add") return cloudLegacy({ id: "j9" });
      return undefined;
    });

    const cards = [...host.querySelectorAll("section.jira-site-card")];
    expect(cards).toHaveLength(2);
    expect(cards[0]?.textContent).toContain("your-site.atlassian.net");
    expect(cards[0]?.textContent).toContain("unencrypted");
    expect(cards[1]?.textContent).toContain("jira.corp-b.internal");

    host.querySelector<HTMLButtonElement>('button[aria-label="Test your-site.atlassian.net"]')?.click();
    await flush();
    expect(host.textContent).toContain("Connected as Sam Lee");

    host.querySelector<HTMLButtonElement>('button[aria-label="Edit your-site.atlassian.net"]')?.click();
    await flush();
    type(input(host, "API token")!, "new-secret");
    await flush(40);
    buttonNamed(host, "Save and test connection")?.click();
    await flush(40);
    const order = calls.map((call) => call.cmd).filter((cmd) => cmd === "jira_connection_add" || cmd === "jira_connection_remove");
    expect(order).toEqual(["jira_connection_add", "jira_connection_remove"]);

    host.querySelector<HTMLButtonElement>('button[aria-label="Remove jira.corp-b.internal"]')?.click();
    await flush();
    const dialog = host.querySelector('[role="alertdialog"]') as HTMLElement;
    expect(dialog).not.toBeNull();
    buttonNamed(dialog, "Remove connection")?.click();
    await flush(40);
    expect(calls.some((call) => call.cmd === "jira_connection_remove" && call.args.id === "j2")).toBe(true);
  });

  it("preserves existing signed-in Cloud and Data Center connections when cancelling Connect another account", async () => {
    const acc = accountFixture();
    const cloud = oauthSite();
    const dc = dataCenter();
    const { host, calls } = await mount(
      [cloud, dc],
      (call) => {
        if (call.cmd === "jira_cloud_connect") {
          throw { kind: "cancelled", message: "Sign-in cancelled", output: null };
        }
        return undefined;
      },
      { accounts: [acc] },
    );

    expect(host.textContent).toContain("Sam Lee");
    expect(host.textContent).toContain("jira.corp-b.internal");

    buttonNamed(host, "Connect another account")?.click();
    await flush(40);

    expect(calls.some((call) => call.cmd === "jira_cloud_connect")).toBe(true);
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(host.textContent).toContain("Sam Lee");
    expect(host.textContent).toContain("acme.atlassian.net");
    expect(host.textContent).toContain("jira.corp-b.internal");
  });
});
