import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it } from "vitest";
import type { JiraBoardSnapshot } from "../ipc/bindings/JiraBoardSnapshot";
import type { JiraConnection } from "../ipc/bindings/JiraConnection";
import type { JiraIssue } from "../ipc/bindings/JiraIssue";
import type { JiraIssueDetail } from "../ipc/bindings/JiraIssueDetail";
import type { PullRequest } from "../ipc/bindings/PullRequest";
import {
  adfBlocks,
  authMethodLabel,
  chipTitle,
  connectionSubtitle,
  defaultBranchNameForIssue,
  expandBranchTemplate,
  extractIssueKeys,
  filterIssues,
  friendlyJiraError,
  groupBoardIssues,
  issueFacts,
  issueRowLabel,
  JIRA_KINDS,
  jiraEpochSeconds,
  jiraFields,
  jiraProblems,
  linkedBranchesForIssue,
  linkedPullsForIssue,
  loadingIssuesText,
  normalizeJiraCloudSiteUrl,
  oauthCallbackUrl,
  parseOAuthCallbackPort,
  projectsText,
  safeOAuthCallbackPort,
  siteHost,
  statusTone,
  syncAgeText,
  tokenNote,
  uniqueKeys,
} from "./jiraModel";

afterEach(() => clearMocks());

const connection = (overrides: Partial<JiraConnection> = {}): JiraConnection => ({
  id: "j1",
  kind: "cloud",
  auth_method: "api_token",
  account_id: "acc-sam",
  cloud_id: "cloud-1",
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

const issue = (overrides: Partial<JiraIssue> = {}): JiraIssue => ({
  key: "ABC-155",
  summary: "Show the account switcher on the login screen",
  status: "In Progress",
  status_category: "in_progress",
  issue_type: "Story",
  project: "ABC",
  assignee: "Sam Lee",
  updated_at: "2026-10-01T09:30:00.000+0000",
  web_url: "https://your-site.atlassian.net/browse/ABC-155",
  connection_id: "j1",
  ...overrides,
});

const issueDetail = (overrides: Partial<JiraIssueDetail> = {}): JiraIssueDetail => ({
  connection_id: "j1",
  key: "ABC-155",
  issue_id: "1001",
  summary: "Show the account switcher on the login screen",
  description_adf: null,
  description_text: "",
  status_id: "3",
  status: "In Progress",
  status_category: "in_progress",
  issue_type: "Story",
  priority: "High",
  project: "ABC",
  assignee_id: "acc-sam",
  assignee: "Sam Lee",
  sprint_id: 12,
  board_id: 7,
  labels: ["auth"],
  parent_key: null,
  updated_at: "2026-10-01T09:30:00.000+0000",
  web_url: "https://your-site.atlassian.net/browse/ABC-155",
  synced_at: 1700000000,
  attachments: [],
  remote_links: [],
  capabilities: {
    can_search: true,
    can_comment: true,
    can_transition: true,
    can_edit_issue: true,
    can_assign: true,
    can_download_attachments: true,
  },
  ...overrides,
});

const pullRequest = (overrides: Partial<PullRequest> = {}): PullRequest => ({
  draft: false,
  number: 42,
  title: "ABC-155 add account switcher",
  body: "",
  state: "open",
  source_ref: "feature/ABC-155-account-switcher",
  target_ref: "main",
  author: "sam",
  created_at: "2026-10-01T09:00:00Z",
  updated_at: "2026-10-01T09:30:00Z",
  mergeable: true,
  web_url: "https://github.com/org/repo/pull/42",
  ...overrides,
});

describe("Jira kinds", () => {
  it("offers Cloud with an email and an API token and Data Center with a personal access token only", () => {
    expect(JIRA_KINDS.map((entry) => [entry.kind, entry.title, entry.tokenLabel])).toEqual([
      ["cloud", "Jira Cloud", "API token"],
      ["data_center", "Jira Data Center", "Personal access token"],
    ]);
    expect(jiraFields("cloud")).toEqual(["site", "email", "token"]);
    expect(jiraFields("data_center")).toEqual(["site", "token"]);
  });

  it("asks the core for each field the kind needs and keeps only the problems", async () => {
    const asked: string[] = [];
    mockIPC((_cmd, args) => {
      const { field, value } = args as { field: string; value: string };
      asked.push(field);
      return field === "site" && value === "" ? "enter the site address" : null;
    }, { shouldMockEvents: true });

    expect(await jiraProblems({ kind: "data_center", site: "", email: "ignored", token: "pat" })).toEqual({ site: "enter the site address" });
    expect(asked).toEqual(["site", "token"]);
  });
});

describe("issue words", () => {
  it("tones the status chip by category and always carries the status word", () => {
    expect(statusTone("todo")).toBe("neutral");
    expect(statusTone("in_progress")).toBe("info");
    expect(statusTone("done")).toBe("ok");
    expect(issueRowLabel(issue())).toBe("ABC-155 Show the account switcher on the login screen, In Progress");
  });

  it("titles a chip with the summary and status, or says the details are unavailable", () => {
    expect(chipTitle("ABC-155", { key: "ABC-155", issue: issue(), failure: null })).toBe("ABC-155 · Show the account switcher on the login screen · In Progress");
    expect(chipTitle("OPS-9", { key: "OPS-9", issue: null, failure: "Could not reach jira.corp: could not connect" })).toBe("OPS-9 · issue details unavailable: Could not reach jira.corp: could not connect");
    expect(chipTitle("OPS-9", { key: "OPS-9", issue: null, failure: null })).toBe("OPS-9 · issue details unavailable");
    expect(chipTitle("OPS-9", undefined)).toBe("OPS-9");
  });

  it("filters issues by key, summary, status, and project case-insensitively", () => {
    const list = [issue(), issue({ key: "OPS-9", summary: "Proxy settings", status: "To Do", project: "OPS" })];
    expect(filterIssues(list, "").length).toBe(2);
    expect(filterIssues(list, "ops-9").map((entry) => entry.key)).toEqual(["OPS-9"]);
    expect(filterIssues(list, "SWITCHER").map((entry) => entry.key)).toEqual(["ABC-155"]);
    expect(filterIssues(list, "to do").map((entry) => entry.key)).toEqual(["OPS-9"]);
  });

  it("collects each key once in first-seen order", () => {
    expect(uniqueKeys([["ABC-1", "OPS-2"], [], ["OPS-2", "ABC-3"]])).toEqual(["ABC-1", "OPS-2", "ABC-3"]);
  });
});

describe("connection words", () => {
  it("says who the connection is signed in as and where the token lives", () => {
    expect(connectionSubtitle(connection())).toBe("Jira Cloud · Connected as Sam Lee");
    expect(connectionSubtitle(connection({ kind: "data_center", auth_method: "pat", email: null, display_name: "you" }))).toBe("Jira Data Center · Connected as you");
    expect(tokenNote(connection())).toBe("API token for you@example.com, stored in the YForge database (unencrypted)");
    expect(tokenNote(connection({ kind: "data_center", auth_method: "pat", email: null }))).toBe("Personal access token, stored in the YForge database (unencrypted)");
    expect(tokenNote(connection({ auth_method: "oauth_cloud" }))).toContain("Atlassian OAuth");
    expect(tokenNote(connection({ auth_method: "oauth_cloud" }))).toContain("secure platform storage");
    expect(tokenNote(connection({ kind: "data_center", auth_method: "oauth_dc", email: null }))).toContain("secure platform storage");
    expect(projectsText(connection())).toBe("ABC Accounts · WEB Website");
    expect(projectsText(connection({ projects: [] }))).toBe("No projects visible to this account");
  });

  it("labels every auth method and formats sync age", () => {
    expect(authMethodLabel("oauth_cloud")).toBe("Atlassian OAuth");
    expect(authMethodLabel("oauth_dc")).toBe("Data Center OAuth");
    expect(authMethodLabel("api_token")).toBe("API token");
    expect(authMethodLabel("pat")).toBe("Personal access token");

    expect(syncAgeText(null, 1000)).toBe("Never synced");
    expect(syncAgeText(undefined, 1000)).toBe("Never synced");
    expect(syncAgeText(998, 1000)).toBe("Synced just now");
    expect(syncAgeText(880, 1000)).toBe("Synced 2m ago");
  });

  it("names at most the first three projects and counts the rest, however many the account sees", () => {
    const projects = Array.from({ length: 1000 }, (_, index) => ({ key: `P${index}`, name: `Project ${index}` }));

    expect(projectsText(connection({ projects: projects.slice(0, 3) }))).toBe("P0 Project 0 · P1 Project 1 · P2 Project 2");
    expect(projectsText(connection({ projects }))).toBe("1000 projects: P0 Project 0 · P1 Project 1 · P2 Project 2 and 997 more");
  });

  it("names the sites an issue list is loading from", () => {
    expect(loadingIssuesText([connection(), connection({ id: "j2", host: "jira.corp-b.internal" })])).toBe("Loading issues from your-site.atlassian.net and jira.corp-b.internal…");
    expect(loadingIssuesText([connection()])).toBe("Loading issues from your-site.atlassian.net…");
  });
});

describe("site address", () => {
  it("shows only the host of what the user typed", () => {
    expect(siteHost(" https://jira.corp-b.internal/jira ")).toBe("jira.corp-b.internal");
    expect(siteHost("your-site.atlassian.net")).toBe("your-site.atlassian.net");
    expect(siteHost("")).toBe("");
  });
});

describe("issue inspector facts", () => {
  it("reads Jira's offset without a colon the way a browser engine can parse it", () => {
    expect(jiraEpochSeconds("2026-10-01T09:30:00.000+0000")).toBe(Date.UTC(2026, 9, 1, 9, 30) / 1000);
    expect(jiraEpochSeconds("2026-10-01T16:30:00.000+0700")).toBe(Date.UTC(2026, 9, 1, 9, 30) / 1000);
    expect(jiraEpochSeconds("2026-10-01T09:30:00Z")).toBe(Date.UTC(2026, 9, 1, 9, 30) / 1000);
    expect(jiraEpochSeconds("")).toBeUndefined();
  });

  it("states the site, project, assignee, and update time in text", () => {
    const conn = connection({ email: "a@b.c", projects: [{ key: "ABC", name: "Accounts" }] });
    const now = Date.UTC(2026, 9, 1, 12, 30) / 1000;

    expect(issueFacts(issue(), conn, now)).toEqual({
      origin: "your-site.atlassian.net · Accounts",
      assignee: "Assigned to you",
      updated: "Updated 3h ago",
    });
    expect(issueFacts(issue({ assignee: null, updated_at: "" }), undefined, now)).toEqual({ origin: "ABC", assignee: "Unassigned", updated: "Update time unknown" });
  });
});

describe("Git branch and PR linking", () => {
  it("matches branches containing the exact issue key without prefix or suffix collisions", () => {
    const branches = [
      "main",
      "feature/ABC-155-account-switcher",
      "abc-155/fix",
      "feature/ABC-1550-different",
      "feature/XABC-155-different",
      "ABC-155",
    ];
    expect(linkedBranchesForIssue("ABC-155", branches)).toEqual([
      "feature/ABC-155-account-switcher",
      "abc-155/fix",
      "ABC-155",
    ]);
  });

  it("matches pull requests by title or source branch with key boundaries", () => {
    const pulls = [
      pullRequest({ number: 42, title: "Fix account switcher", source_ref: "feature/ABC-155-login" }),
      pullRequest({ number: 43, title: "ABC-1550 unrelated", source_ref: "feature/ABC-1550" }),
      pullRequest({ number: 44, title: "Handle ABC-155 edge case", source_ref: "fix/login" }),
    ];
    expect(linkedPullsForIssue("ABC-155", pulls).map((pr) => pr.number)).toEqual([42, 44]);
  });

  it("expands branch templates cleanly and trims dangling separators", () => {
    expect(expandBranchTemplate("{key}-{slug}", { key: "ABC-155", summary: "Show the account switcher!" })).toBe(
      "ABC-155-show-the-account-switcher",
    );
    expect(expandBranchTemplate("feat/{project_lower}/{key_lower}-{slug}", { key: "ABC-155", summary: "Fix OAuth 2.0" })).toBe(
      "feat/abc/abc-155-fix-oauth-2-0",
    );
    expect(expandBranchTemplate("", { key: "ABC-155", summary: "" })).toBe("ABC-155");
  });
});

describe("board grouping and filtering", () => {
  const snapshot = (): JiraBoardSnapshot => ({
    connection: connection(),
    boards: [
      {
        connection_id: "j1",
        board_id: 7,
        name: "Accounts Scrum",
        board_type: "scrum",
        project_key: "ABC",
        columns: [
          { name: "To Do", status_ids: ["1"] },
          { name: "In Progress", status_ids: ["3"] },
          { name: "Done", status_ids: ["5"] },
        ],
        synced_at: 1700000000,
      },
    ],
    selected_board: {
      connection_id: "j1",
      board_id: 7,
      name: "Accounts Scrum",
      board_type: "scrum",
      project_key: "ABC",
      columns: [
        { name: "To Do", status_ids: ["1"] },
        { name: "In Progress", status_ids: ["3"] },
        { name: "Done", status_ids: ["5"] },
      ],
      synced_at: 1700000000,
    },
    sprints: [],
    selected_sprint_id: 12,
    issues: [
      issueDetail({ key: "ABC-101", status_id: "1", status: "To Do", status_category: "todo", assignee_id: "acc-other", assignee: "Alex Rivera", sprint_id: null }),
      issueDetail({ key: "ABC-155", status_id: "3", status: "In Progress", status_category: "in_progress", assignee_id: "acc-sam", assignee: "Sam Lee", sprint_id: 12 }),
      issueDetail({ key: "ABC-200", status_id: "5", status: "Done", status_category: "done", assignee_id: "acc-sam", assignee: "Sam Lee", sprint_id: 12, summary: "Ship OAuth" }),
    ],
    sync_state: null,
    pending_outbox: [],
  });

  it("groups issues into board columns and filters by assignee, Git links, backlog, and query", () => {
    const all = groupBoardIssues(snapshot(), {});
    expect(all.map((col) => [col.name, col.issues.map((item) => item.key)])).toEqual([
      ["To Do", ["ABC-101"]],
      ["In Progress", ["ABC-155"]],
      ["Done", ["ABC-200"]],
    ]);

    const mine = groupBoardIssues(snapshot(), { assignedToMe: true });
    expect(mine.map((col) => col.issues.map((item) => item.key))).toEqual([[], ["ABC-155"], ["ABC-200"]]);

    const linked = groupBoardIssues(snapshot(), {
      linkedToRepo: true,
      branches: ["feature/ABC-155-account-switcher"],
      pulls: [pullRequest({ number: 50, title: "ABC-200 OAuth", source_ref: "oauth" })],
    });
    expect(linked.map((col) => col.issues.map((item) => item.key))).toEqual([[], ["ABC-155"], ["ABC-200"]]);

    const backlog = groupBoardIssues(snapshot(), { backlogOnly: true });
    expect(backlog.map((col) => col.issues.map((item) => item.key))).toEqual([["ABC-101"], [], []]);

    const searched = groupBoardIssues(snapshot(), { query: "oauth" });
    expect(searched.map((col) => col.issues.map((item) => item.key))).toEqual([[], [], ["ABC-200"]]);
  });
});

describe("ADF parsing", () => {
  it("parses headings, formatted text, lists, code blocks, blockquotes, mentions, and safe links while stripping unsafe URLs", () => {
    const adf = JSON.stringify({
      type: "doc",
      version: 1,
      content: [
        { type: "heading", attrs: { level: 2 }, content: [{ type: "text", text: "Overview" }] },
        {
          type: "paragraph",
          content: [
            { type: "text", text: "See ", marks: [{ type: "strong" }] },
            { type: "text", text: "docs", marks: [{ type: "link", attrs: { href: "https://example.com/spec" } }] },
            { type: "text", text: " and " },
            { type: "text", text: "bad", marks: [{ type: "link", attrs: { href: "javascript:alert(1)" } }] },
            { type: "text", text: " " },
            { type: "mention", attrs: { text: "@Sam Lee" } },
          ],
        },
        {
          type: "bulletList",
          content: [
            { type: "listItem", content: [{ type: "paragraph", content: [{ type: "text", text: "First item", marks: [{ type: "code" }] }] }] },
          ],
        },
        { type: "codeBlock", attrs: { language: "ts" }, content: [{ type: "text", text: "const x = 1;" }] },
        { type: "blockquote", content: [{ type: "paragraph", content: [{ type: "text", text: "Quoted", marks: [{ type: "em" }] }] }] },
      ],
    });

    const blocks = adfBlocks(adf, "fallback");
    expect(blocks).toEqual([
      { type: "heading", level: 2, inlines: [{ type: "text", text: "Overview" }] },
      {
        type: "paragraph",
        inlines: [
          { type: "text", text: "See ", strong: true },
          { type: "text", text: "docs", href: "https://example.com/spec" },
          { type: "text", text: " and " },
          { type: "text", text: "bad" },
          { type: "text", text: " " },
          { type: "mention", text: "@Sam Lee" },
        ],
      },
      {
        type: "bulletList",
        items: [[{ type: "paragraph", inlines: [{ type: "text", text: "First item", code: true }] }]],
      },
      { type: "codeBlock", language: "ts", text: "const x = 1;" },
      { type: "blockquote", blocks: [{ type: "paragraph", inlines: [{ type: "text", text: "Quoted", em: true }] }] },
    ]);
  });

  it("falls back to plain text when ADF is missing or malformed", () => {
    expect(adfBlocks("{not-json", "Line one\nLine two\n\nSecond para")).toEqual([
      {
        type: "paragraph",
        inlines: [
          { type: "text", text: "Line one" },
          { type: "hardBreak" },
          { type: "text", text: "Line two" },
        ],
      },
      { type: "paragraph", inlines: [{ type: "text", text: "Second para" }] },
    ]);
    expect(adfBlocks(null, "")).toEqual([]);
  });
});

describe("Jira Cloud OAuth site URL normalization and callback validation", () => {
  it("normalizes valid HTTPS single-label *.atlassian.net URLs to their origin and allows port 443", () => {
    expect(normalizeJiraCloudSiteUrl("https://muangthailife.atlassian.net")).toEqual({
      ok: true,
      origin: "https://muangthailife.atlassian.net",
    });
    expect(normalizeJiraCloudSiteUrl("  HTTPS://ACME.Atlassian.NET/jira/your-work?tab=1#top  ")).toEqual({
      ok: true,
      origin: "https://acme.atlassian.net",
    });
    expect(normalizeJiraCloudSiteUrl("https://acme.atlassian.net:443/jira")).toEqual({
      ok: true,
      origin: "https://acme.atlassian.net",
    });
    expect(normalizeJiraCloudSiteUrl("https://team-1.atlassian.net/")).toEqual({
      ok: true,
      origin: "https://team-1.atlassian.net",
    });
  });

  it("rejects empty, non-HTTPS, non-443, multi-label, spoof, credentialed, loopback, and malicious URLs", () => {
    for (const bad of [
      "",
      "   ",
      "http://acme.atlassian.net",
      "javascript:alert(1)",
      "data:text/html,<script>alert(1)</script>",
      "file:///etc/passwd",
      "ftp://acme.atlassian.net",
      "https://user:pass@acme.atlassian.net",
      "https://acme.atlassian.net@evil.example",
      "https://localhost",
      "https://127.0.0.1",
      "https://[::1]",
      "https://169.254.169.254/latest/meta-data",
      "https://acme.atlassian.net\\evil.example",
      "https://acme.atlassian.net\r\nX-Injected: 1",
      "https://intranet",
      "https://jira.company.co.th/browse/ABC-1",
      "https://acme.atlassian.net.evil.example",
      "https://evil-atlassian.net",
      "https://atlassian.net",
      "https://a.b.atlassian.net",
      "https://-acme.atlassian.net",
      "https://acme-.atlassian.net",
      "https://acme.atlassian.net:8443",
      "https://acme.atlassian.net:444/jira",
      "https://acme.atlassian.net.",
      "not a url",
    ]) {
      expect(normalizeJiraCloudSiteUrl(bad), bad).toMatchObject({ ok: false });
    }
  });

  it("enforces valid non-zero callback ports and uses /oauth/callback", () => {
    expect(parseOAuthCallbackPort("17492")).toBe(17492);
    expect(parseOAuthCallbackPort("1024")).toBe(1024);
    expect(parseOAuthCallbackPort("65535")).toBe(65535);
    for (const bad of ["", "0", "80", "1023", "65536", "-1", "17492.5", "17492abc"]) {
      expect(parseOAuthCallbackPort(bad), bad).toBeUndefined();
    }
    expect(safeOAuthCallbackPort(0)).toBe(17492);
    expect(safeOAuthCallbackPort(null)).toBe(17492);
    expect(safeOAuthCallbackPort(18421)).toBe(18421);
    expect(oauthCallbackUrl(18421)).toBe("http://127.0.0.1:18421/oauth/callback");
  });
});

describe("ADF media, table, rule, and remote branch matching", () => {
  it("parses ADF mediaSingle/mediaGroup, table headers/rows, and rule blocks", () => {
    const adf = JSON.stringify({
      type: "doc",
      version: 1,
      content: [
        {
          type: "mediaSingle",
          content: [
            { type: "media", attrs: { id: "m-1", url: "https://acme.atlassian.net/media/1", alt: "Screenshot", filename: "login.png" } },
          ],
        },
        {
          type: "table",
          content: [
            {
              type: "tableRow",
              content: [
                { type: "tableHeader", content: [{ type: "paragraph", content: [{ type: "text", text: "Field" }] }] },
                { type: "tableHeader", content: [{ type: "paragraph", content: [{ type: "text", text: "Value" }] }] },
              ],
            },
            {
              type: "tableRow",
              content: [
                { type: "tableCell", content: [{ type: "paragraph", content: [{ type: "text", text: "Env" }] }] },
                { type: "tableCell", content: [{ type: "paragraph", content: [{ type: "text", text: "Prod" }] }] },
              ],
            },
          ],
        },
        { type: "rule" },
      ],
    });

    expect(adfBlocks(adf, "")).toEqual([
      { type: "media", id: "m-1", url: "https://acme.atlassian.net/media/1", alt: "Screenshot", filename: "login.png" },
      { type: "table", headers: ["Field", "Value"], rows: [["Env", "Prod"]] },
      { type: "rule" },
    ]);
  });

  it("matches remote branches with strict issue-key boundaries alongside local branches", () => {
    const branches = [
      "origin/feature/ABC-155-auth",
      "upstream/ABC-155",
      "feature_abc-155_login",
      "origin/ABC-1550-other",
      "origin/XABC-155-other",
      "origin/main",
    ];
    expect(linkedBranchesForIssue("ABC-155", branches)).toEqual([
      "origin/feature/ABC-155-auth",
      "upstream/ABC-155",
      "feature_abc-155_login",
    ]);
    expect(extractIssueKeys("fix_proj-1_auth and PROJ-10")).toEqual(["PROJ-1", "PROJ-10"]);
    expect(linkedBranchesForIssue("PROJ-1", ["fix/PROJ-10-other", "fix/XPROJ-1-other", "fix_proj-1_ok"])).toEqual(["fix_proj-1_ok"]);
  });

  it("formats default branch name as KEY-slugified-summary and redacts sensitive Jira errors", () => {
    expect(defaultBranchNameForIssue({ key: "abc-42", summary: "Fix OAuth 2.1 login & consent!" })).toBe(
      "ABC-42-fix-oauth-2-1-login-consent",
    );
    expect(friendlyJiraError(new Error("401 Unauthorized Bearer secret_token_123"))).toContain("401");
    expect(friendlyJiraError(new Error("401 Unauthorized Bearer secret_token_123"))).not.toContain("secret_token_123");
    expect(friendlyJiraError(new Error("X-Seraph-LoginReason: AUTHENTICATION_DENIED CAPTCHA"))).toContain("CAPTCHA");
    expect(friendlyJiraError(new Error("Site inaccessible for account"))).toContain("inaccessible");
  });

  it("labels mcp_oauth auth method cleanly", () => {
    expect(authMethodLabel("mcp_oauth")).toBe("Atlassian Cloud");
    expect(tokenNote(connection({ auth_method: "mcp_oauth" }))).toContain("secure platform storage");
  });
});
