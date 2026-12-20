import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { Suspense } from "solid-js";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { AtlassianAccount } from "../ipc/bindings/AtlassianAccount";
import type { AtlassianOAuthOptions } from "../ipc/bindings/AtlassianOAuthOptions";
import type { JiraConnection } from "../ipc/bindings/JiraConnection";
import { ATLASSIAN_OAUTH_STAGE_EVENT } from "../ipc/client";
import { JiraSettings } from "./JiraSettings";
import { buttonNamed, flush, mountWithApp, type } from "./testkit";

let dispose: (() => void) | undefined;

beforeEach(() => {
  mockWindows("main");
});

afterEach(async () => {
  dispose?.();
  dispose = undefined;
  await flush();
  document.body.innerHTML = "";
  clearMocks();
});

const defaultOptions = (overrides: Partial<AtlassianOAuthOptions> = {}): AtlassianOAuthOptions => ({
  hosted_available: true,
  hosted_unavailable_reason: null,
  storage_label: "macOS Keychain",
  default_callback_port: 17492,
  ...overrides,
});

const accountFixture = (overrides: Partial<AtlassianAccount> = {}): AtlassianAccount => ({
  id: "acc-1",
  account_id: "atlassian-uid-1",
  display_name: "Sam Lee",
  email: "sam@example.com",
  avatar_url: null,
  auth_kind: "hosted",
  client_id: "hosted-client",
  exchange_url: "https://auth.yforge.app/atlassian/exchange",
  callback_port: 17492,
  scopes: "read:jira-work write:jira-work offline_access",
  storage_label: "macOS Keychain",
  created_at: 1,
  updated_at: 1,
  ...overrides,
});

const oauthSite = (overrides: Partial<JiraConnection> = {}): JiraConnection => ({
  id: "j-oauth-1",
  kind: "cloud",
  auth_method: "oauth_cloud",
  account_id: "acc-1",
  cloud_id: "cloud-1",
  site: "https://acme.atlassian.net",
  host: "acme.atlassian.net",
  email: "sam@example.com",
  display_name: "Sam Lee",
  projects: [
    { key: "ABC", name: "Accounts" },
    { key: "WEB", name: "Website" },
  ],
  enabled: true,
  last_synced_at: Math.floor(Date.now() / 1000) - 120,
  sync_error: null,
  created_at: 1,
  ...overrides,
});

const cloud = (overrides: Partial<JiraConnection> = {}): JiraConnection => ({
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
  created_at: 1,
  ...overrides,
});

const server = (overrides: Partial<JiraConnection> = {}): JiraConnection =>
  cloud({
    id: "j2",
    kind: "data_center",
    auth_method: "pat",
    site: "https://jira.corp-b.internal",
    host: "jira.corp-b.internal",
    email: null,
    display_name: "you",
    projects: [{ key: "OPS", name: "Operations" }],
    ...overrides,
  });

type Call = { cmd: string; args: Record<string, unknown> };

async function mount(
  initial: JiraConnection[],
  respond: (call: Call) => unknown = () => undefined,
  opts: { accounts?: AtlassianAccount[]; oauthOptions?: AtlassianOAuthOptions; mcpSite?: string | null; problemDelayMs?: number } = {},
) {
  const calls: Call[] = [];
  let list = [...initial];
  let accounts = [...(opts.accounts ?? [])];
  let mcpSite: string | null = opts.mcpSite ?? null;
  const oauthOptions = opts.oauthOptions ?? defaultOptions();
  const problemDelayMs = opts.problemDelayMs ?? 0;
  mockIPC(
    (cmd, args) => {
      const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
      calls.push(call);
      if (cmd === "atlassian_oauth_options") return oauthOptions;
      if (cmd === "atlassian_accounts_list") return accounts;
      if (cmd === "jira_connections_list") return list;
      if (cmd === "jira_mcp_site") return mcpSite;
      if (cmd === "jira_field_problem") {
        const { field, value } = call.args as { field: string; value: string };
        const problem =
          field === "site" && value.trim() === ""
            ? "enter the site address, such as https://your-site.atlassian.net"
            : field === "email" && !value.includes("@")
              ? "enter the email address of the Atlassian account that owns the API token"
              : field === "token" && value.trim() === ""
                ? "the access token is required"
                : null;
        return problemDelayMs === 0 ? problem : new Promise((resolve) => setTimeout(() => resolve(problem), problemDelayMs));
      }
      const custom = respond(call);
      if (cmd === "jira_mcp_connect" && typeof custom === "string") mcpSite = custom;
      if (cmd === "jira_mcp_disconnect" && custom === undefined) {
        mcpSite = null;
        return null;
      }
      if (cmd === "jira_connection_add" && custom !== undefined) list = [...list, custom as JiraConnection];
      if (cmd === "jira_connection_remove") list = list.filter((entry) => entry.id !== call.args.id);
      if (cmd === "jira_connection_set_enabled") {
        list = list.map((entry) => (entry.id === call.args.id ? { ...entry, enabled: Boolean(call.args.enabled) } : entry));
        return null;
      }
      if (cmd === "atlassian_account_remove") {
        accounts = accounts.filter((entry) => entry.id !== call.args.accountId);
        list = list.filter((entry) => entry.account_id !== call.args.accountId);
        return null;
      }
      return custom ?? null;
    },
    { shouldMockEvents: true },
  );
  const view = mountWithApp(() => (
    <Suspense fallback={<p>Loading the page…</p>}>
      <JiraSettings />
    </Suspense>
  ));
  dispose = view.dispose;
  await flush(40);
  return { ...view, calls };
}

const input = (host: ParentNode, label: string) => host.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);

describe("Settings → Jira (S39)", () => {
  it("uses automatic MCP OAuth as the primary sign-in with only a valid site URL, streams browser consent, and cancels cleanly", async () => {
    let rejectStart: ((reason: unknown) => void) | undefined;
    let startedRunId = "";
    const { host, calls } = await mount(
      [],
      (call) => {
        if (call.cmd === "open_url") return null;
        if (call.cmd === "jira_mcp_connect") {
          startedRunId = String(call.args.runId);
          return new Promise((_, reject) => {
            rejectStart = reject;
          });
        }
        return undefined;
      },
      {
        oauthOptions: defaultOptions({
          hosted_available: false,
          hosted_unavailable_reason: "YFORGE_ATLASSIAN_OAUTH is not configured in this build.",
        }),
      },
    );

    expect(host.textContent).toContain("OAuth refresh tokens are stored in macOS Keychain, never in plaintext SQLite.");
    expect(host.textContent).toContain("issue lookup");
    expect(input(host, "OAuth Client ID")).toBeNull();
    const siteField = input(host, "Jira Cloud site URL");
    expect(siteField).not.toBeNull();
    const signIn = buttonNamed(host, "Sign in with Atlassian");
    expect(signIn).toBeDefined();

    for (const bad of [
      "http://acme.atlassian.net",
      "javascript:alert(1)",
      "https://user:pass@acme.atlassian.net",
      "https://acme.atlassian.net@evil.example",
      "https://127.0.0.1",
      "https://acme.atlassian.net.evil.example",
      "https://a.b.atlassian.net",
      "https://acme.atlassian.net:8443",
      "https://jira.company.co.th",
    ]) {
      type(siteField, bad);
      await flush();
      signIn?.click();
      await flush();
      expect(calls.some((call) => call.cmd === "jira_mcp_connect")).toBe(false);
      expect(calls.some((call) => call.cmd === "atlassian_oauth_start")).toBe(false);
      expect(siteField?.getAttribute("aria-invalid")).toBe("true");
    }

    type(siteField, "  HTTPS://ACME.Atlassian.NET/jira/your-work?tab=1#top  ");
    await flush();
    signIn?.click();
    await flush();

    expect(calls.find((call) => call.cmd === "jira_mcp_connect")?.args).toEqual({
      runId: startedRunId,
      siteUrl: "https://acme.atlassian.net",
    });
    expect(calls.some((call) => call.cmd === "atlassian_oauth_start")).toBe(false);
    expect(host.textContent).toContain("Opening browser…");

    const authUrl = "https://auth.atlassian.com/authorize?state=1";
    await emit(ATLASSIAN_OAUTH_STAGE_EVENT, { operation: startedRunId, stage: { stage: "browser", url: authUrl } });
    await flush();
    expect(host.textContent).toContain("Waiting for Atlassian consent…");
    expect(host.textContent).toContain(authUrl);
    expect(calls.filter((call) => call.cmd === "open_url" && call.args.url === authUrl)).toHaveLength(1);

    buttonNamed(host, "Open in browser")?.click();
    await flush();
    expect(calls.filter((call) => call.cmd === "open_url" && call.args.url === authUrl)).toHaveLength(2);

    await emit(ATLASSIAN_OAUTH_STAGE_EVENT, { operation: startedRunId, stage: { stage: "exchanging" } });
    await flush();
    expect(host.textContent).toContain("Exchanging token…");

    buttonNamed(host, "Cancel")?.click();
    await flush();
    expect(calls.some((call) => call.cmd === "atlassian_oauth_cancel" && call.args.runId === startedRunId)).toBe(true);

    rejectStart?.({ kind: "cancelled", message: "Cancelled", output: null });
    await flush(40);
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(buttonNamed(host, "Sign in with Atlassian")).toBeDefined();
    expect(input(host, "Jira Cloud site URL")?.value).toBe("  HTTPS://ACME.Atlassian.NET/jira/your-work?tab=1#top  ");
  });

  it("connects via automatic MCP regardless of hosted REST availability, looks up issues with failure retry, and disconnects", async () => {
    let issueAttempts = 0;
    const { host, calls } = await mount(
      [],
      (call) => {
        if (call.cmd === "jira_mcp_connect") return "https://acme.atlassian.net";
        if (call.cmd === "jira_mcp_issue") {
          issueAttempts += 1;
          if (issueAttempts === 1) {
            return Promise.reject({ kind: "failed", message: "MCP session timed out", output: null });
          }
          return { key: "ABC-42", summary: "Fix OAuth redirect", status: "In Progress" };
        }
        return undefined;
      },
      {
        oauthOptions: defaultOptions({
          hosted_available: false,
          hosted_unavailable_reason: "YFORGE_ATLASSIAN_OAUTH is not configured in this build.",
        }),
      },
    );

    type(input(host, "Jira Cloud site URL"), "https://acme.atlassian.net/projects");
    await flush();
    buttonNamed(host, "Sign in with Atlassian")?.click();
    await flush(60);

    expect(calls.some((call) => call.cmd === "jira_mcp_connect" && call.args.siteUrl === "https://acme.atlassian.net")).toBe(true);
    const mcpCard = host.querySelector('section[aria-label="Atlassian MCP connection"]');
    expect(mcpCard).not.toBeNull();
    expect(mcpCard?.textContent).toContain("acme.atlassian.net");
    expect(mcpCard?.textContent).toContain("Issue lookup only");
    expect(mcpCard?.textContent).toContain("REST");

    type(input(host, "Jira issue key"), "  ABC-42  ");
    await flush();
    buttonNamed(host, "Get issue")?.click();
    await flush(40);

    expect(mcpCard?.querySelector('[role="alert"]')?.textContent).toContain("MCP session timed out");
    buttonNamed(mcpCard as HTMLElement, "Retry")?.click();
    await flush(40);

    const lookups = calls.filter((call) => call.cmd === "jira_mcp_issue");
    expect(lookups).toHaveLength(2);
    expect(lookups[1]?.args).toEqual({ key: "ABC-42" });
    expect(mcpCard?.textContent).toContain("ABC-42");
    expect(mcpCard?.textContent).toContain("Fix OAuth redirect");
    expect(mcpCard?.textContent).toContain("In Progress");

    host.querySelector<HTMLButtonElement>('button[aria-label="Disconnect Atlassian MCP"]')?.click();
    await flush(40);
    expect(calls.some((call) => call.cmd === "jira_mcp_disconnect")).toBe(true);
    expect(host.querySelector('section[aria-label="Atlassian MCP connection"]')).toBeNull();
  });

  it("restores a saved MCP session automatically on reopen and allows immediate issue lookup", async () => {
    const { host, calls } = await mount(
      [],
      (call) => {
        if (call.cmd === "jira_mcp_issue") {
          return { key: "OPS-7", summary: "Rotate staging key", status: "To Do" };
        }
        return undefined;
      },
      { mcpSite: "https://saved.atlassian.net" },
    );

    const mcpCard = host.querySelector('section[aria-label="Atlassian MCP connection"]');
    expect(mcpCard).not.toBeNull();
    expect(mcpCard?.textContent).toContain("saved.atlassian.net");
    expect(host.textContent).not.toContain("No Jira site is connected");

    type(input(host, "Jira issue key"), "OPS-7");
    await flush();
    buttonNamed(host, "Get issue")?.click();
    await flush(40);

    expect(calls.some((call) => call.cmd === "jira_mcp_issue" && call.args.key === "OPS-7")).toBe(true);
    expect(mcpCard?.textContent).toContain("OPS-7");
    expect(mcpCard?.textContent).toContain("Rotate staging key");
    expect(mcpCard?.textContent).toContain("To Do");
  });

  it("shows an actionable error with Retry when automatic MCP sign-in fails and preserves the site URL", async () => {
    let attempt = 0;
    const { host, calls } = await mount([], (call) => {
      if (call.cmd === "jira_mcp_connect") {
        attempt += 1;
        if (attempt === 1) {
          return Promise.reject({ kind: "failed", message: "The Atlassian account does not have access to https://acme.atlassian.net.", output: null });
        }
        return "https://acme.atlassian.net";
      }
      return undefined;
    });

    type(input(host, "Jira Cloud site URL"), "https://acme.atlassian.net/projects");
    await flush();
    buttonNamed(host, "Sign in with Atlassian")?.click();
    await flush(40);

    expect(host.querySelector('[role="alert"]')?.textContent).toContain("does not have access to https://acme.atlassian.net");
    buttonNamed(host, "Retry")?.click();
    await flush(40);

    const starts = calls.filter((call) => call.cmd === "jira_mcp_connect");
    expect(starts).toHaveLength(2);
    expect(starts[1]?.args).toMatchObject({ siteUrl: "https://acme.atlassian.net" });
    expect(host.querySelector('section[aria-label="Atlassian MCP connection"]')?.textContent).toContain("acme.atlassian.net");
  });

  it("preserves explicit hosted REST OAuth alongside an active MCP connection, with failure Retry", async () => {
    const acc = accountFixture();
    const site = oauthSite();
    let attempt = 0;
    const { host, calls } = await mount(
      [],
      (call) => {
        if (call.cmd === "atlassian_oauth_start") {
          attempt += 1;
          if (attempt === 1) {
            return Promise.reject({ kind: "failed", message: "REST exchange failed", output: null });
          }
          return { account: acc, sites: [], connections: [site] };
        }
        return undefined;
      },
      { mcpSite: "https://acme.atlassian.net", oauthOptions: defaultOptions({ hosted_available: true }) },
    );

    expect(host.querySelector('section[aria-label="Atlassian MCP connection"]')).not.toBeNull();
    type(input(host, "Jira Cloud site URL"), "https://acme.atlassian.net/projects");
    await flush();
    buttonNamed(host, "Advanced")?.click();
    await flush();
    buttonNamed(host, "Sign in with hosted REST OAuth")?.click();
    await flush(40);

    expect(host.querySelector('[role="alert"]')?.textContent).toContain("REST exchange failed");
    buttonNamed(host, "Retry")?.click();
    await flush(40);

    const starts = calls.filter((call) => call.cmd === "atlassian_oauth_start");
    expect(starts).toHaveLength(2);
    expect(starts[1]?.args).toMatchObject({
      siteUrl: "https://acme.atlassian.net",
      clientId: null,
      clientSecret: null,
      callbackPort: null,
    });
    expect(host.textContent).toContain("Signed in as Sam Lee (1 site connected).");
    expect(host.querySelector('section[aria-label="Atlassian MCP connection"]')).not.toBeNull();
  });

  it("keeps custom REST OAuth under Advanced when hosted REST binding is missing, rejects port 0, and uses /oauth/callback", async () => {
    const acc = accountFixture({ auth_kind: "custom", client_id: "my-client" });
    const site = oauthSite();
    const { host, calls } = await mount(
      [],
      (call) => {
        if (call.cmd === "atlassian_oauth_start") {
          return { account: acc, sites: [], connections: [site] };
        }
        return undefined;
      },
      {
        oauthOptions: defaultOptions({
          hosted_available: false,
          hosted_unavailable_reason: "YFORGE_ATLASSIAN_OAUTH is not configured in this build.",
          default_callback_port: 0,
        }),
      },
    );

    const siteField = input(host, "Jira Cloud site URL");
    expect(siteField).not.toBeNull();
    expect(buttonNamed(host, "Sign in with Atlassian")).toBeDefined();
    expect(input(host, "OAuth Client ID")).toBeNull();

    const advancedToggle = buttonNamed(host, "Advanced");
    expect(advancedToggle?.getAttribute("aria-expanded")).toBe("false");

    type(siteField, "https://acme.atlassian.net/jira");
    await flush();
    advancedToggle?.click();
    await flush();
    expect(advancedToggle?.getAttribute("aria-expanded")).toBe("true");
    expect(host.textContent).toContain("YFORGE_ATLASSIAN_OAUTH is not configured in this build.");

    buttonNamed(host, "Sign in with hosted REST OAuth")?.click();
    await flush();
    expect(calls.some((call) => call.cmd === "atlassian_oauth_start")).toBe(false);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("YFORGE_ATLASSIAN_OAUTH is not configured in this build.");

    buttonNamed(host, "Use custom OAuth app")?.click();
    await flush();
    expect(input(host, "Jira Cloud site URL")?.value).toBe("https://acme.atlassian.net/jira");

    expect(input(host, "Callback port")?.value).toBe("17492");
    expect(host.textContent).toContain("http://127.0.0.1:17492/oauth/callback");
    expect(host.textContent).not.toContain("http://127.0.0.1:0/");

    type(input(host, "OAuth Client ID"), "my-client-id");
    type(input(host, "OAuth Client Secret"), "my-secret");
    type(input(host, "Callback port"), "0");
    await flush();
    expect(buttonNamed(host, "Sign in with custom OAuth app")?.disabled).toBe(true);
    expect(host.textContent).not.toContain("http://127.0.0.1:0/");

    type(input(host, "Callback port"), "19000");
    await flush();
    expect(host.textContent).toContain("http://127.0.0.1:19000/oauth/callback");

    buttonNamed(host, "Sign in with custom OAuth app")?.click();
    await flush(40);

    expect(calls.find((call) => call.cmd === "atlassian_oauth_start")?.args).toMatchObject({
      siteUrl: "https://acme.atlassian.net",
      clientId: "my-client-id",
      clientSecret: "my-secret",
      callbackPort: 19000,
    });
    expect(host.textContent).toContain("Signed in as Sam Lee (1 site connected).");
  });

  it("preserves the typed site URL when switching from hosted REST unavailable alert to the token/Data Center fallback and back", async () => {
    const { host } = await mount([], () => undefined, {
      oauthOptions: defaultOptions({
        hosted_available: false,
        hosted_unavailable_reason: "YFORGE_ATLASSIAN_OAUTH is not configured in this build.",
      }),
    });

    type(input(host, "Jira Cloud site URL"), "https://acme.atlassian.net/projects");
    await flush();
    buttonNamed(host, "Advanced")?.click();
    await flush();
    buttonNamed(host, "Sign in with hosted REST OAuth")?.click();
    await flush();

    buttonNamed(host, "Use API token")?.click();
    await flush();

    const fallbackToggle = buttonNamed(host, "Jira Data Center & API Token");
    expect(fallbackToggle?.getAttribute("aria-expanded")).toBe("true");
    expect(input(host, "Site address")?.value).toBe("https://acme.atlassian.net");
    expect(input(host, "Email")).not.toBeNull();
    expect(input(host, "Jira Cloud site URL")?.value).toBe("https://acme.atlassian.net/projects");

    buttonNamed(host, "Cancel")?.click();
    await flush();
    expect(input(host, "Jira Cloud site URL")?.value).toBe("https://acme.atlassian.net/projects");
  });

  it("does not prefill the fallback token form with an invalid or spoof site URL", async () => {
    const { host } = await mount([], () => undefined);

    type(input(host, "Jira Cloud site URL"), "https://acme.atlassian.net.evil.example/jira");
    await flush();
    buttonNamed(host, "Jira Data Center & API Token")?.click();
    await flush();

    expect(input(host, "Site address")?.value).toBe("");
    const dcRadio = [...host.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find((radio) => radio.textContent === "Jira Data Center");
    expect(dcRadio?.getAttribute("aria-checked")).toBe("true");
  });

  it("rejects spoof site URL in custom OAuth and sends null siteUrl when left blank", async () => {
    const acc = accountFixture({ auth_kind: "custom", client_id: "my-client" });
    const site = oauthSite();
    const { host, calls } = await mount([], (call) => {
      if (call.cmd === "atlassian_oauth_start") return { account: acc, sites: [], connections: [site] };
      return undefined;
    });

    buttonNamed(host, "Advanced")?.click();
    await flush();
    type(input(host, "OAuth Client ID"), "my-client-id");
    type(input(host, "OAuth Client Secret"), "my-secret");
    type(input(host, "Jira Cloud site URL"), "https://acme.atlassian.net:8443");
    await flush();
    buttonNamed(host, "Sign in with custom OAuth app")?.click();
    await flush();
    expect(calls.some((call) => call.cmd === "atlassian_oauth_start")).toBe(false);
    expect(input(host, "Jira Cloud site URL")?.getAttribute("aria-invalid")).toBe("true");

    type(input(host, "Jira Cloud site URL"), "");
    await flush();
    buttonNamed(host, "Sign in with custom OAuth app")?.click();
    await flush(40);
    expect(calls.find((call) => call.cmd === "atlassian_oauth_start")?.args).toMatchObject({
      siteUrl: null,
      clientId: "my-client-id",
      clientSecret: "my-secret",
      callbackPort: 17492,
    });
  });

  it("groups multi-site OAuth connections under their Atlassian account, toggles enabled, syncs, and confirms account sign-out", async () => {
    const acc = accountFixture();
    const siteA = oauthSite({ id: "s1", host: "acme.atlassian.net", enabled: true });
    const siteB = oauthSite({
      id: "s2",
      host: "beta.atlassian.net",
      site: "https://beta.atlassian.net",
      enabled: false,
      last_synced_at: null,
      sync_error: "Rate limited by Jira",
    });
    const { host, calls } = await mount(
      [siteA, siteB],
      (call) => {
        if (call.cmd === "jira_my_issues") return { connection_id: "s1", issues: [{ key: "ABC-1", summary: "Fix", status: "To Do", status_category: "todo", issue_type: "Task", project: "ABC", assignee: "Sam Lee", updated_at: "2026-12-12T00:00:00.000+0000", url: "https://acme.atlassian.net/browse/ABC-1" }] };
        return undefined;
      },
      { accounts: [acc] },
    );

    const group = host.querySelector('section[aria-label="Atlassian account Sam Lee"]');
    expect(group).not.toBeNull();
    expect(group?.textContent).toContain("sam@example.com");
    expect(group?.textContent).toContain("Atlassian OAuth");
    expect(group?.textContent).toContain("acme.atlassian.net");
    expect(group?.textContent).toContain("beta.atlassian.net");
    expect(group?.textContent).toContain("Never synced");
    expect(group?.textContent).toContain("Rate limited by Jira");

    const toggle = host.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Enable beta.atlassian.net"]');
    expect(toggle?.getAttribute("aria-checked")).toBe("false");
    toggle?.click();
    await flush(40);
    expect(calls.some((call) => call.cmd === "jira_connection_set_enabled" && call.args.id === "s2" && call.args.enabled === true)).toBe(true);

    host.querySelector<HTMLButtonElement>('button[aria-label="Sync acme.atlassian.net"]')?.click();
    await flush(40);
    expect(calls.some((call) => call.cmd === "jira_my_issues" && call.args.id === "s1")).toBe(true);
    expect(host.textContent).toContain("Synced 1 issue");

    host.querySelector<HTMLButtonElement>('button[aria-label="Sign out Sam Lee"]')?.click();
    await flush();
    const dialog = document.querySelector('[role="alertdialog"]') as HTMLElement;
    const confirm = buttonNamed(dialog, "Sign out account");
    expect(confirm?.classList.contains("danger")).toBe(true);
    expect(document.activeElement).not.toBe(confirm);
    confirm?.click();
    await flush(40);
    expect(calls.some((call) => call.cmd === "atlassian_account_remove" && call.args.accountId === "acc-1")).toBe(true);
  });

  it("keeps Data Center PAT and Cloud API token inside a collapsible fallback disclosure", async () => {
    const { host, calls } = await mount([], (call) => (call.cmd === "jira_connection_add" ? cloud() : undefined));

    const toggle = buttonNamed(host, "Jira Data Center & API Token");
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");
    expect(input(host, "Site address")).toBeNull();

    toggle?.click();
    await flush();
    expect(toggle?.getAttribute("aria-expanded")).toBe("true");
    expect(input(host, "Site address")).not.toBeNull();
    expect(input(host, "Personal access token")).not.toBeNull();

    [...host.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find((radio) => radio.textContent === "Jira Cloud")?.click();
    await flush();
    expect(input(host, "Email")).not.toBeNull();
    expect(input(host, "API token")?.type).toBe("password");
    expect(host.textContent).toContain("Stored unencrypted in the YForge database and never shown again");

    type(input(host, "Site address"), " https://your-site.atlassian.net ");
    type(input(host, "Email"), "you@example.com");
    type(input(host, "API token"), "tok-1");
    await flush(40);

    buttonNamed(host, "Connect")?.click();
    await flush(60);

    expect(calls.find((call) => call.cmd === "jira_connection_add")?.args).toEqual({
      kind: "cloud",
      site: "https://your-site.atlassian.net",
      email: "you@example.com",
      token: "tok-1",
    });
  });

  it("lists legacy standalone connections with unencrypted SQLite storage note, Test, Replace token, and Remove confirmation", async () => {
    const { host, calls } = await mount([cloud(), server()], (call) => {
      if (call.cmd === "jira_connection_test") return "Sam Lee";
      if (call.cmd === "jira_connection_add") return cloud({ id: "j9" });
      return undefined;
    });

    const cards = [...host.querySelectorAll("section.jira-card")];
    expect(cards).toHaveLength(2);
    expect(cards[0]?.textContent).toContain("your-site.atlassian.net");
    expect(cards[0]?.textContent).toContain("Cloud API token");
    expect(cards[0]?.textContent).toContain("ABC Accounts · WEB Website");
    expect(cards[0]?.textContent).toContain("API token for you@example.com, stored in the YForge database (unencrypted)");
    expect(cards[1]?.textContent).toContain("Data Center PAT");
    expect(cards[1]?.textContent).toContain("Personal access token, stored in the YForge database (unencrypted)");

    host.querySelector<HTMLButtonElement>('button[aria-label="Test your-site.atlassian.net"]')?.click();
    await flush(40);
    expect(host.querySelector('[role="status"]')?.textContent).toContain("Connected as Sam Lee");

    host.querySelector<HTMLButtonElement>('button[aria-label="Edit your-site.atlassian.net"]')?.click();
    await flush();
    expect((input(host, "API token") as HTMLInputElement).value).toBe("");
    type(input(host, "API token"), "new-token");
    await flush(40);
    buttonNamed(host, "Save and test connection")?.click();
    await flush(60);

    const order = calls.map((call) => call.cmd).filter((cmd) => cmd === "jira_connection_add" || cmd === "jira_connection_remove");
    expect(order).toEqual(["jira_connection_add", "jira_connection_remove"]);

    host.querySelector<HTMLButtonElement>('button[aria-label="Remove jira.corp-b.internal"]')?.click();
    await flush();
    const dialog = document.querySelector('[role="alertdialog"]') as HTMLElement;
    const remove = buttonNamed(dialog, "Remove connection");
    expect(remove?.classList.contains("danger")).toBe(true);
    expect(document.activeElement).not.toBe(remove);
    remove?.click();
    await flush(40);
    expect(calls.some((call) => call.cmd === "jira_connection_remove" && call.args.id === "j2")).toBe(true);
  });
});
