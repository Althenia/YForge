import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AtlassianAccount } from "../ipc/bindings/AtlassianAccount";
import type { AtlassianOAuthOptions } from "../ipc/bindings/AtlassianOAuthOptions";
import type { JiraBoard as JiraBoardModel } from "../ipc/bindings/JiraBoard";
import type { JiraBoardSnapshot } from "../ipc/bindings/JiraBoardSnapshot";
import type { JiraCapabilities } from "../ipc/bindings/JiraCapabilities";
import type { JiraConnection } from "../ipc/bindings/JiraConnection";
import type { JiraIssue } from "../ipc/bindings/JiraIssue";
import type { JiraIssueDraft } from "../ipc/bindings/JiraIssueDraft";
import type { JiraIssueFull } from "../ipc/bindings/JiraIssueFull";
import type { JiraRelatedBranch } from "../ipc/bindings/JiraRelatedBranch";
import type { JiraTransition } from "../ipc/bindings/JiraTransition";
import type { RepoJiraBinding } from "../ipc/bindings/RepoJiraBinding";
import type { RepoSnapshot } from "../ipc/bindings/RepoSnapshot";
import { client, type AtlassianAccountSummary, type JiraCloudConnectResult } from "../ipc/client";
import { createIssueChips, createJiraIssues } from "../state/jiraIssues";
import { detailToIssue, extractIssueKeys, linkedBranchesForIssue } from "../state/jiraModel";
import type { RepoActions } from "../state/repoActions";
import type { WorktreeActions } from "../state/worktreeActions";
import { JiraBoard } from "./JiraBoard";
import { JiraIssueInspector } from "./JiraIssueInspector";
import { JiraSettings } from "./JiraSettings";
import { Sidebar } from "./Sidebar";
import { buttonNamed, flush, mountWithApp, testUiPrefs, type } from "./testkit";
import { stubScrollLayout } from "./virtualTestkit";

const FULL_CAPS: JiraCapabilities = {
  can_search: true,
  can_comment: true,
  can_transition: true,
  can_edit_issue: true,
  can_assign: true,
  can_download_attachments: true,
};

const READ_ONLY_CAPS: JiraCapabilities = {
  can_search: true,
  can_comment: false,
  can_transition: false,
  can_edit_issue: false,
  can_assign: false,
  can_download_attachments: false,
};

const OAUTH_OPTIONS: AtlassianOAuthOptions = {
  hosted_available: false,
  hosted_unavailable_reason: "Hosted Atlassian OAuth is not configured in this build.",
  storage_label: "macOS Keychain",
  default_callback_port: 17492,
};

const REPO_BRANCHES = ["main", "feat/PROJ-101-jira-auth", "fix/PROJ-102-attachments"];
const REPO_REMOTE_BRANCHES = ["origin/main", "origin/fix/PROJ-102-attachments", "origin/chore/PROJ-10-boundary"];

const REPO_SNAPSHOT = {
  root: "/synthetic/repo-a",
  head: { kind: "branch", name: "feat/PROJ-101-jira-auth", sha: "5f623ab" },
  upstream: null,
  counts: { modified: 0, added: 0, deleted: 0, renamed: 0, untracked: 0, conflicted: 0 },
  branches: REPO_BRANCHES,
  remote_branches: REPO_REMOTE_BRANCHES,
  remotes: ["origin"],
  tags: [],
  stashes: [],
  worktrees: [],
} as unknown as RepoSnapshot;

function makeTransitions(): JiraTransition[] {
  return [
    { id: "11", name: "To Do", to_status_id: "10000", to_status_name: "To Do", to_status_category: "todo", has_required_fields: false },
    { id: "21", name: "Start Progress", to_status_id: "10001", to_status_name: "In Progress", to_status_category: "in_progress", has_required_fields: false },
    { id: "31", name: "Done", to_status_id: "10002", to_status_name: "Done", to_status_category: "done", has_required_fields: false },
  ];
}

function makeAccount(id: string, displayName: string, email: string): AtlassianAccount {
  return {
    id,
    account_id: `atlassian-${id}`,
    display_name: displayName,
    email,
    avatar_url: null,
    auth_kind: "mcp_oauth",
    client_id: "yforge-mcp-client",
    exchange_url: null,
    callback_port: 17492,
    scopes: "read:me read:account offline_access read:jira:agent-interface write:jira:agent-interface search:jira:agent-interface",
    storage_label: "macOS Keychain",
    created_at: 1700000000,
    updated_at: 1700000000,
  };
}

function makeCloudConnection(id: string, accountId: string, host: string, displayName: string, email: string, projectKey: string): JiraConnection {
  return {
    id,
    kind: "cloud",
    auth_method: "mcp_oauth",
    account_id: accountId,
    cloud_id: `cloud-${id}`,
    site: `https://${host}`,
    host,
    email,
    display_name: displayName,
    projects: [{ key: projectKey, name: `${projectKey} Project` }],
    enabled: true,
    last_synced_at: 1700000000,
    sync_error: null,
    capabilities: { ...FULL_CAPS },
    created_at: 1700000000,
  };
}

function makeDcConnection(id: string, site: string): JiraConnection {
  const host = new URL(site).host;
  return {
    id,
    kind: "data_center",
    auth_method: "pat",
    account_id: null,
    cloud_id: null,
    site,
    host,
    email: null,
    display_name: "Sam Lee",
    projects: [{ key: "PROJ", name: "Synthetic Project" }],
    enabled: true,
    last_synced_at: 1700000000,
    sync_error: null,
    capabilities: { ...FULL_CAPS },
    created_at: 1700000000,
  };
}

function makeIssueFull(connectionId: string, key: string, overrides: Partial<JiraIssueFull["issue"]> = {}): JiraIssueFull {
  const transitions = makeTransitions();
  const baseHost = connectionId === "conn-beta" ? "beta.atlassian.net" : "jira.dc.example.invalid";
  return {
    issue: {
      connection_id: connectionId,
      key,
      issue_id: `id-${key}`,
      summary: `Synthetic summary for ${key}`,
      description_adf: JSON.stringify({
        type: "doc",
        version: 1,
        content: [
          { type: "heading", attrs: { level: 2 }, content: [{ type: "text", text: "Acceptance Details" }] },
          {
            type: "paragraph",
            content: [
              { type: "text", text: "Review " },
              { type: "text", text: "Synthetic Spec", marks: [{ type: "link", attrs: { href: "https://docs.example.invalid/spec" } }] },
            ],
          },
          { type: "codeBlock", attrs: { language: "json" }, content: [{ type: "text", text: `{"issue":"${key}"}` }] },
          { type: "mediaSingle", content: [{ type: "media", attrs: { id: "m-1", url: `https://${baseHost}/media/m-1`, alt: "Flow diagram", filename: "flow-diagram.png" } }] },
          {
            type: "table",
            content: [
              { type: "tableRow", content: [{ type: "tableHeader", content: [{ type: "paragraph", content: [{ type: "text", text: "Check" }] }] }] },
              { type: "tableRow", content: [{ type: "tableCell", content: [{ type: "paragraph", content: [{ type: "text", text: "Isolated" }] }] }] },
            ],
          },
          { type: "rule" },
        ],
      }),
      description_text: `Plain description for ${key}`,
      status_id: "10001",
      status: "In Progress",
      status_category: "in_progress",
      issue_type: "Story",
      priority: "High",
      project: key.split("-")[0] ?? "PROJ",
      assignee_id: "dc-sam-lee",
      assignee: "Sam Lee",
      reporter_name: "Alex Rivera",
      reporter_avatar: null,
      created_at: "2026-12-20T09:00:00.000+0000",
      updated_at_remote: "2026-12-26T10:45:00.000+0000",
      sprint_id: 10,
      board_id: connectionId === "conn-beta" ? 2 : 1,
      labels: ["attachments", "inspector"],
      parent_key: key === "PROJ-102" ? "PROJ-101" : null,
      parent_summary: key === "PROJ-102" ? "Verify one-click Cloud and Data Center Jira sign-in" : null,
      updated_at: "2026-12-26T10:45:00.000+0000",
      web_url: `https://${baseHost}/browse/${key}`,
      synced_at: 1700000000,
      attachments:
        key === "PROJ-102"
          ? [
              {
                id: "att-102-1",
                filename: "spec-artifact.json",
                mime_type: "application/json",
                size_bytes: 512,
                author_name: "Sam Lee",
                created_at: "2026-12-23T12:00:00.000+0000",
                content_url: `https://${baseHost}/secure/attachment/att-102-1/spec-artifact.json`,
                thumbnail_url: null,
                downloadable: true,
              },
              {
                id: "att-102-2",
                filename: "external-preview.pdf",
                mime_type: "application/pdf",
                size_bytes: 4096,
                author_name: "Alex Rivera",
                created_at: "2026-12-24T12:00:00.000+0000",
                content_url: `https://${baseHost}/secure/attachment/att-102-2/external-preview.pdf`,
                thumbnail_url: null,
                downloadable: false,
              },
            ]
          : [],
      remote_links:
        key === "PROJ-102"
          ? [
              {
                id: "rl-9002",
                title: "Synthetic Build Artifact #102",
                url: "https://ci.example.invalid/builds/102",
                relationship: "artifact",
                icon_url: null,
                summary: "Test artifact link for PROJ-102",
              },
            ]
          : [],
      capabilities: { ...FULL_CAPS },
      ...overrides,
    },
    comments: [
      {
        connection_id: connectionId,
        comment_id: `c-seed-${key}`,
        issue_key: key,
        author_id: "dc-sam-lee",
        author_name: "Sam Lee",
        body_adf: null,
        body_text: `Seed comment on ${key}.`,
        created_at: "2026-12-24T09:00:00.000+0000",
        updated_at: "2026-12-24T09:00:00.000+0000",
        is_mine: true,
        pending_outbox_id: null,
      },
    ],
    transitions,
    pending_outbox: [],
  };
}

function createSyntheticJiraBackend() {
  const accounts: AtlassianAccount[] = [];
  const connections: JiraConnection[] = [];
  const repoBindings = new Map<string, RepoJiraBinding>();
  const issues = new Map<string, JiraIssueFull>();
  const drafts = new Map<string, JiraIssueDraft>();
  const processedOps = new Map<string, JiraIssueFull>();
  const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
  let nextCommentSeq = 1;
  let nextCommentFault: { kind: string; message: string } | null = null;
  let holdNextCommentAdd: { resolve: (value: JiraIssueFull) => void } | null = null;
  let shouldHoldNextCommentAdd = false;

  const issueKeyOf = (connectionId: string, key: string) => `${connectionId}::${key}`;
  const draftKeyOf = (connectionId: string, issueKey: string, kind: string) => `${connectionId}::${issueKey}::${kind}`;

  const seedDefaultIssues = () => {
    issues.set(
      issueKeyOf("conn-dc", "PROJ-101"),
      makeIssueFull("conn-dc", "PROJ-101", { summary: "Verify one-click Cloud and Data Center Jira sign-in" }),
    );
    issues.set(
      issueKeyOf("conn-dc", "PROJ-102"),
      makeIssueFull("conn-dc", "PROJ-102", { summary: "Render attachments, remote links, and comments in inspector", status_id: "10000", status: "To Do", status_category: "todo" }),
    );
    issues.set(
      issueKeyOf("conn-dc", "PROJ-10"),
      makeIssueFull("conn-dc", "PROJ-10", { summary: "Strict key boundary check", status_id: "10000", status: "To Do", status_category: "todo" }),
    );
    issues.set(
      issueKeyOf("conn-beta", "BETA-1"),
      makeIssueFull("conn-beta", "BETA-1", { summary: "Beta site isolated issue", project: "BETA", board_id: 2 }),
    );
  };

  seedDefaultIssues();

  let cloudConnectHandler: ((args: Record<string, unknown>) => Promise<JiraCloudConnectResult> | JiraCloudConnectResult) | undefined;

  const summaries = (): AtlassianAccountSummary[] =>
    accounts.map((account) => ({
      account,
      connections: connections.filter((conn) => conn.account_id === account.id),
      status: "connected",
    }));

  const applyCloudConnect = (result: JiraCloudConnectResult): JiraCloudConnectResult => {
    const accIdx = accounts.findIndex((entry) => entry.id === result.account.id);
    if (accIdx >= 0) accounts[accIdx] = result.account;
    else accounts.push(result.account);
    for (let i = connections.length - 1; i >= 0; i -= 1) {
      if (connections[i]?.account_id === result.account.id) connections.splice(i, 1);
    }
    connections.push(...result.connections);
    return result;
  };

  const boardFor = (connectionId: string): JiraBoardModel =>
    connectionId === "conn-beta"
      ? {
          connection_id: "conn-beta",
          board_id: 2,
          name: "BETA Board",
          board_type: "kanban",
          project_key: "BETA",
          columns: [
            { name: "To Do", status_ids: ["10000"] },
            { name: "In Progress", status_ids: ["10001"] },
            { name: "Done", status_ids: ["10002"] },
          ],
          synced_at: 1700000000,
        }
      : {
          connection_id: connectionId,
          board_id: 1,
          name: "PROJ Board",
          board_type: "scrum",
          project_key: "PROJ",
          columns: [
            { name: "To Do", status_ids: ["10000"] },
            { name: "In Progress", status_ids: ["10001"] },
            { name: "Done", status_ids: ["10002"] },
          ],
          synced_at: 1700000000,
        };

  const installMockIPC = () => {
    mockIPC(
      (cmd, rawArgs) => {
        const args = (rawArgs ?? {}) as Record<string, unknown>;
        calls.push({ cmd, args });

        if (cmd === "atlassian_oauth_options") return OAUTH_OPTIONS;
        if (cmd === "jira_accounts_list") return summaries();
        if (cmd === "atlassian_accounts_list") return [...accounts];
        if (cmd === "jira_connections_list") return [...connections];

        if (cmd === "jira_field_problem") {
          const value = String(args.value ?? "").trim();
          if (value === "") return "required";
          return null;
        }

        if (cmd === "jira_cloud_connect") {
          if (!cloudConnectHandler) throw { kind: "cancelled", message: "Sign-in cancelled", output: null };
          const res = cloudConnectHandler(args);
          if (res instanceof Promise) return res.then(applyCloudConnect);
          return applyCloudConnect(res);
        }

        if (cmd === "atlassian_oauth_cancel") return null;

        if (cmd === "jira_account_disconnect") {
          const accountId = String(args.accountId);
          for (let i = accounts.length - 1; i >= 0; i -= 1) {
            if (accounts[i]?.id === accountId) accounts.splice(i, 1);
          }
          for (let i = connections.length - 1; i >= 0; i -= 1) {
            if (connections[i]?.account_id === accountId) connections.splice(i, 1);
          }
          return null;
        }

        if (cmd === "jira_connection_add") {
          const site = String(args.site);
          const conn = makeDcConnection("conn-dc", site);
          const idx = connections.findIndex((entry) => entry.id === conn.id);
          if (idx >= 0) connections[idx] = conn;
          else connections.push(conn);
          return conn;
        }

        if (cmd === "jira_repo_binding_get") {
          return repoBindings.get(String(args.repoPath)) ?? null;
        }

        if (cmd === "jira_boards_list") {
          const connectionId = String(args.connectionId);
          return [boardFor(connectionId)];
        }

        if (cmd === "jira_board_snapshot") {
          const connectionId = String(args.connectionId);
          const conn = connections.find((entry) => entry.id === connectionId);
          const board = boardFor(connectionId);
          const connIssues = [...issues.values()].filter((entry) => entry.issue.connection_id === connectionId).map((entry) => entry.issue);
          const snap: JiraBoardSnapshot = {
            connection: conn ?? makeDcConnection(connectionId, "https://jira.dc.example.invalid"),
            boards: [board],
            selected_board: board,
            sprints:
              board.board_type === "scrum"
                ? [
                    {
                      connection_id: connectionId,
                      sprint_id: 10,
                      board_id: board.board_id,
                      name: "Sprint 10",
                      state: "active",
                      start_date: null,
                      end_date: null,
                      synced_at: 1700000000,
                    },
                  ]
                : [],
            selected_sprint_id: board.board_type === "scrum" ? 10 : null,
            issues: connIssues,
            sync_state: null,
            pending_outbox: [],
          };
          return snap;
        }

        if (cmd === "jira_issues_search") {
          const connectionId = String(args.connectionId);
          const query = String(args.query ?? "").trim().toLowerCase();
          const matched: JiraIssue[] = [...issues.values()]
            .filter((entry) => entry.issue.connection_id === connectionId)
            .map((entry) => detailToIssue(entry.issue))
            .filter(
              (entry) =>
                query === "" ||
                entry.key.toLowerCase().includes(query) ||
                entry.summary.toLowerCase().includes(query),
            );
          return { issues: matched, total: matched.length, capped: false };
        }

        if (cmd === "jira_my_issues") {
          const id = String(args.id);
          const matched: JiraIssue[] = [...issues.values()]
            .filter((entry) => entry.issue.connection_id === id)
            .map((entry) => detailToIssue(entry.issue));
          return { issues: matched, total: matched.length, capped: false };
        }

        if (cmd === "jira_issue_keys") {
          const texts = (args.texts as string[]) ?? [];
          return texts.map((text) => extractIssueKeys(text));
        }

        if (cmd === "jira_issues_lookup") {
          const keys = (args.keys as string[]) ?? [];
          return keys.map((key) => {
            const found = [...issues.values()].find((entry) => entry.issue.key === key);
            return { key, issue: found ? detailToIssue(found.issue) : null, failure: null };
          });
        }

        if (cmd === "jira_issue_branches") {
          const issueKey = String(args.issueKey);
          const local: JiraRelatedBranch[] = linkedBranchesForIssue(issueKey, REPO_BRANCHES).map((name) => ({
            name,
            full_ref: `refs/heads/${name}`,
            is_remote: false,
            remote_name: null,
            is_head: name === "feat/PROJ-101-jira-auth",
            tip_oid: "5f623ab",
            upstream: name === "fix/PROJ-102-attachments" ? "origin/fix/PROJ-102-attachments" : null,
          }));
          const remote: JiraRelatedBranch[] = linkedBranchesForIssue(issueKey, REPO_REMOTE_BRANCHES).map((name) => ({
            name,
            full_ref: `refs/remotes/${name}`,
            is_remote: true,
            remote_name: "origin",
            is_head: false,
            tip_oid: "5462c1c",
            upstream: null,
          }));
          return [...local, ...remote];
        }

        if (cmd === "jira_issue_get") {
          const found = issues.get(issueKeyOf(String(args.connectionId), String(args.issueKey)));
          if (!found) throw { kind: "not_found", message: "Issue not found", output: null };
          return structuredClone(found);
        }

        if (cmd === "jira_issue_transitions") {
          return makeTransitions();
        }

        if (cmd === "jira_outbox_list") {
          return [];
        }

        if (cmd === "jira_draft_get") {
          const found = drafts.get(draftKeyOf(String(args.connectionId), String(args.issueKey), String(args.kind)));
          return found ? { ...found } : null;
        }

        if (cmd === "jira_draft_save") {
          const draft = args.draft as JiraIssueDraft;
          drafts.set(draftKeyOf(draft.connection_id, draft.issue_key, draft.kind), { ...draft });
          return null;
        }

        if (cmd === "jira_draft_delete") {
          drafts.delete(draftKeyOf(String(args.connectionId), String(args.issueKey), String(args.kind)));
          return null;
        }

        if (cmd === "jira_attachment_download") {
          const attId = String(args.attachmentId);
          if (attId === "att-102-2") {
            return {
              filename: "external-preview.pdf",
              mime_type: "application/pdf",
              local_path: null,
              open_url: "https://jira.dc.example.invalid/secure/attachment/att-102-2/external-preview.pdf",
              mode: "browser_only",
            };
          }
          return {
            filename: "spec-artifact.json",
            mime_type: "application/json",
            local_path: "/synthetic/downloads/spec-artifact.json",
            open_url: null,
            mode: "downloaded",
          };
        }

        if (cmd === "jira_comment_add") {
          const connectionId = String(args.connectionId);
          const issueKey = String(args.issueKey);
          const bodyText = String(args.bodyText);
          const clientOpId = args.clientOpId ? String(args.clientOpId) : undefined;

          if (nextCommentFault) {
            const fault = nextCommentFault;
            nextCommentFault = null;
            throw { ...fault, output: null };
          }
          if (clientOpId && processedOps.has(clientOpId)) {
            return structuredClone(processedOps.get(clientOpId)!);
          }

          const applyAdd = (): JiraIssueFull => {
            const current = issues.get(issueKeyOf(connectionId, issueKey))!;
            const updated: JiraIssueFull = {
              ...current,
              comments: [
                ...current.comments,
                {
                  connection_id: connectionId,
                  comment_id: `c-srv-${nextCommentSeq++}`,
                  issue_key: issueKey,
                  author_id: "dc-sam-lee",
                  author_name: "Sam Lee",
                  body_adf: null,
                  body_text: bodyText,
                  created_at: "2026-12-26T13:30:00.000+0000",
                  updated_at: "2026-12-26T13:30:00.000+0000",
                  is_mine: true,
                  pending_outbox_id: null,
                },
              ],
            };
            issues.set(issueKeyOf(connectionId, issueKey), updated);
            if (clientOpId) processedOps.set(clientOpId, updated);
            return structuredClone(updated);
          };

          if (shouldHoldNextCommentAdd) {
            shouldHoldNextCommentAdd = false;
            return new Promise<JiraIssueFull>((resolve) => {
              holdNextCommentAdd = {
                resolve: () => resolve(applyAdd()),
              };
            });
          }
          return applyAdd();
        }

        if (cmd === "jira_issue_update") {
          const connectionId = String(args.connectionId);
          const issueKey = String(args.issueKey);
          const update = args.update as { summary?: string | null; description_text?: string | null; client_op_id?: string | null };
          const opId = update.client_op_id ?? undefined;
          if (opId && processedOps.has(opId)) {
            return structuredClone(processedOps.get(opId)!);
          }
          const current = issues.get(issueKeyOf(connectionId, issueKey))!;
          const updated: JiraIssueFull = {
            ...current,
            issue: {
              ...current.issue,
              summary: update.summary ?? current.issue.summary,
              description_text: update.description_text ?? current.issue.description_text,
            },
          };
          issues.set(issueKeyOf(connectionId, issueKey), updated);
          if (opId) processedOps.set(opId, updated);
          return structuredClone(updated);
        }

        if (cmd === "open_url") return null;

        return null;
      },
      { shouldMockEvents: true },
    );
  };

  return {
    accounts,
    connections,
    repoBindings,
    issues,
    drafts,
    calls,
    installMockIPC,
    setCloudConnectHandler(fn: typeof cloudConnectHandler) {
      cloudConnectHandler = fn;
    },
    setNextCommentFault(fault: { kind: string; message: string } | null) {
      nextCommentFault = fault;
    },
    holdNextComment() {
      shouldHoldNextCommentAdd = true;
    },
    releaseHeldComment() {
      holdNextCommentAdd?.resolve({} as JiraIssueFull);
      holdNextCommentAdd = null;
    },
  };
}

const inputByLabel = (host: ParentNode, label: string) => host.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);

let dispose: (() => void) | undefined;
let restoreLayout: (() => void) | undefined;

beforeEach(() => {
  restoreLayout = stubScrollLayout({ viewport: 600, row: 32, total: 2000 });
  vi.stubGlobal("innerWidth", 1440);
});

afterEach(async () => {
  dispose?.();
  dispose = undefined;
  restoreLayout?.();
  restoreLayout = undefined;
  clearMocks();
  await flush();
  document.body.innerHTML = "";
});

describe("Jira integrated acceptance (real UI controls + real IPC/model handlers, simulated Tauri backend)", () => {
  it("1-2. connects Cloud via one-click consent and Data Center via host+PAT, reloads persistent profile, handles cancel/second-account/isolated disconnect/manage integrations, and enforces site/account/repo boundaries", async () => {
    const backend = createSyntheticJiraBackend();
    backend.installMockIPC();

    let resolveFirstConsent: ((value: JiraCloudConnectResult) => void) | undefined;
    let firstRunId = "";
    backend.setCloudConnectHandler((args) => {
      firstRunId = String(args.runId);
      return new Promise<JiraCloudConnectResult>((resolve) => {
        resolveFirstConsent = resolve;
      });
    });

    const onManageIntegrations = vi.fn();
    const mountSettings = async () => {
      dispose?.();
      document.body.innerHTML = "";
      const view = mountWithApp(() => <JiraSettings onManageIntegrations={onManageIntegrations} />);
      dispose = view.dispose;
      await flush(40);
      return view;
    };

    const first = await mountSettings();
    expect(first.host.textContent).toContain("Not Connected");
    expect(inputByLabel(first.host, "Jira Cloud site URL")).toBeNull();
    expect(inputByLabel(first.host, "API token")).toBeNull();
    expect(inputByLabel(first.host, "OAuth Client ID")).toBeNull();

    buttonNamed(first.host, "Connect to Jira")?.click();
    await flush();
    expect(backend.calls.find((entry) => entry.cmd === "jira_cloud_connect")?.args).toEqual({ runId: firstRunId, siteUrl: null });

    await emit("atlassian-oauth-stage", {
      operation: firstRunId,
      stage: { stage: "browser", url: "https://auth.atlassian.com/authorize?state=synthetic-1" },
    });
    await flush();
    expect(first.host.textContent).toContain("Waiting for Atlassian consent…");

    const accSam = makeAccount("acc-sam", "Sam Lee", "sam@acme.invalid");
    const siteAcme = makeCloudConnection("conn-acme", "acc-sam", "acme.atlassian.net", "Sam Lee", "sam@acme.invalid", "ACME");
    resolveFirstConsent?.({ account: accSam, connections: [siteAcme], selected_connection_id: "conn-acme" });
    await vi.waitFor(() => expect(first.host.textContent).toContain("acme.atlassian.net"));
    expect(first.host.textContent).toContain("Sam Lee");
    expect(first.host.textContent).toContain("sam@acme.invalid");

    const dcSection = first.host.querySelector('section[aria-label="Jira Data Center"]') as HTMLElement;
    expect(dcSection).not.toBeNull();
    type(inputByLabel(dcSection, "Jira Server URL")!, "https://jira.dc.example.invalid");
    type(inputByLabel(dcSection, "Personal access token")!, "synthetic-pat-token");
    await flush(30);
    buttonNamed(dcSection, "Connect Jira Data Center")?.click();
    await vi.waitFor(() => expect(first.host.textContent).toContain("jira.dc.example.invalid"));
    expect(backend.calls.find((entry) => entry.cmd === "jira_connection_add")?.args).toEqual({
      kind: "data_center",
      site: "https://jira.dc.example.invalid",
      email: null,
      token: "synthetic-pat-token",
    });

    const reloaded = await mountSettings();
    expect(reloaded.host.textContent).toContain("Sam Lee");
    expect(reloaded.host.textContent).toContain("sam@acme.invalid");
    expect(reloaded.host.textContent).toContain("acme.atlassian.net");
    expect(reloaded.host.textContent).toContain("jira.dc.example.invalid");

    buttonNamed(reloaded.host, "Manage integrations")?.click();
    expect(onManageIntegrations).toHaveBeenCalledTimes(1);

    backend.setCloudConnectHandler(() => {
      throw { kind: "cancelled", message: "Sign-in cancelled", output: null };
    });
    buttonNamed(reloaded.host, "Connect another account")?.click();
    await flush(40);
    expect(reloaded.host.querySelector('[role="alert"]')).toBeNull();
    expect(reloaded.host.textContent).toContain("Sam Lee");
    expect(reloaded.host.textContent).toContain("jira.dc.example.invalid");

    const accAlex = makeAccount("acc-alex", "Alex Rivera", "alex@beta.invalid");
    const siteBeta = makeCloudConnection("conn-beta", "acc-alex", "beta.atlassian.net", "Alex Rivera", "alex@beta.invalid", "BETA");
    backend.setCloudConnectHandler(() => ({
      account: accAlex,
      connections: [siteBeta],
      selected_connection_id: "conn-beta",
    }));
    buttonNamed(reloaded.host, "Connect another account")?.click();
    await vi.waitFor(() => expect(reloaded.host.textContent).toContain("Alex Rivera"));
    expect(reloaded.host.textContent).toContain("beta.atlassian.net");

    reloaded.host.querySelector<HTMLButtonElement>('button[aria-label="Disconnect Sam Lee"]')?.click();
    await flush();
    const dialog = reloaded.host.querySelector('[role="alertdialog"]') as HTMLElement;
    expect(dialog).not.toBeNull();
    buttonNamed(dialog, "Disconnect")?.click();
    await vi.waitFor(() => expect(reloaded.host.textContent).not.toContain("acme.atlassian.net"));
    expect(reloaded.host.textContent).toContain("Alex Rivera");
    expect(reloaded.host.textContent).toContain("beta.atlassian.net");
    expect(reloaded.host.textContent).toContain("jira.dc.example.invalid");

    backend.repoBindings.set("/synthetic/repo-a", {
      repo_path: "/synthetic/repo-a",
      connection_id: "conn-dc",
      project_keys: ["PROJ"],
      default_board_id: 1,
      branch_template: "{key}-{slug}",
      auto_transition_on_branch: null,
      updated_at: 1,
    });
    backend.repoBindings.set("/synthetic/repo-b", {
      repo_path: "/synthetic/repo-b",
      connection_id: "conn-beta",
      project_keys: ["BETA"],
      default_board_id: 2,
      branch_template: "{key}-{slug}",
      auto_transition_on_branch: null,
      updated_at: 1,
    });

    dispose?.();
    document.body.innerHTML = "";
    const boardA = mountWithApp(() => (
      <JiraBoard
        repoPath="/synthetic/repo-a"
        connections={[...backend.connections]}
        branches={REPO_BRANCHES}
        remoteBranches={REPO_REMOTE_BRANCHES}
        currentBranch="feat/PROJ-101-jira-auth"
        pulls={[]}
        onSelectIssue={vi.fn()}
        onCreateBranch={vi.fn()}
        onCheckoutBranch={vi.fn()}
        onCheckoutRemoteBranch={vi.fn()}
        onSelectPull={vi.fn()}
        onOpenInBrowser={vi.fn()}
        onOpenSettings={vi.fn()}
        onClose={vi.fn()}
      />
    ));
    dispose = boardA.dispose;
    await vi.waitFor(() => expect(boardA.host.textContent).toContain("PROJ-101"));
    expect(boardA.host.textContent).not.toContain("BETA-1");

    dispose?.();
    document.body.innerHTML = "";
    const boardB = mountWithApp(() => (
      <JiraBoard
        repoPath="/synthetic/repo-b"
        connections={[...backend.connections]}
        branches={["main"]}
        remoteBranches={["origin/main"]}
        currentBranch="main"
        pulls={[]}
        onSelectIssue={vi.fn()}
        onCreateBranch={vi.fn()}
        onCheckoutBranch={vi.fn()}
        onCheckoutRemoteBranch={vi.fn()}
        onSelectPull={vi.fn()}
        onOpenInBrowser={vi.fn()}
        onOpenSettings={vi.fn()}
        onClose={vi.fn()}
      />
    ));
    dispose = boardB.dispose;
    await vi.waitFor(() => expect(boardB.host.textContent).toContain("BETA-1"));
    expect(boardB.host.textContent).not.toContain("PROJ-101");
  });

  it("3. searches Jira issues via UI controls and renders rich ADF, attachments/browser fallback, remote artifacts, and comments", async () => {
    const backend = createSyntheticJiraBackend();
    const dcConn = makeDcConnection("conn-dc", "https://jira.dc.example.invalid");
    backend.connections.push(dcConn);
    backend.installMockIPC();

    let selected: { key: string; connectionId: string } | undefined;
    const board = mountWithApp(() => (
      <JiraBoard
        repoPath="/synthetic/repo-a"
        connections={[dcConn]}
        branches={REPO_BRANCHES}
        remoteBranches={REPO_REMOTE_BRANCHES}
        currentBranch="feat/PROJ-101-jira-auth"
        pulls={[]}
        onSelectIssue={(key, connectionId) => {
          selected = { key, connectionId };
        }}
        onCreateBranch={vi.fn()}
        onCheckoutBranch={vi.fn()}
        onCheckoutRemoteBranch={vi.fn()}
        onSelectPull={vi.fn()}
        onOpenInBrowser={vi.fn()}
        onOpenSettings={vi.fn()}
        onClose={vi.fn()}
      />
    ));
    dispose = board.dispose;

    await vi.waitFor(() => expect(board.host.textContent).toContain("PROJ-101"));
    const searchInput = board.host.querySelector<HTMLInputElement>('input[aria-label="Filter board issues"]')!;
    type(searchInput, "PROJ-102");
    await flush();
    buttonNamed(board.host, "Search Jira")?.click();

    await vi.waitFor(() => expect(board.host.querySelector('[data-search-issue-key="PROJ-102"]')).not.toBeNull());
    board.host.querySelector<HTMLButtonElement>('[data-search-issue-key="PROJ-102"]')?.click();
    expect(selected).toEqual({ key: "PROJ-102", connectionId: "conn-dc" });

    dispose?.();
    document.body.innerHTML = "";
    const inspector = mountWithApp(() => (
      <JiraIssueInspector
        issueKey={selected!.key}
        issue={detailToIssue(backend.issues.get("conn-dc::PROJ-102")!.issue)}
        connection={dcConn}
        repoPath="/synthetic/repo-a"
        branches={REPO_BRANCHES}
        remoteBranches={REPO_REMOTE_BRANCHES}
        currentBranch="feat/PROJ-101-jira-auth"
        onOpen={vi.fn()}
      />
    ));
    dispose = inspector.dispose;

    await vi.waitFor(() => expect(inspector.host.textContent).toContain("Acceptance Details"));
    expect(inspector.host.textContent).toContain("Alex Rivera");
    expect(inspector.host.textContent).toContain("PROJ-101");
    expect(inspector.host.querySelector(".jira-adf-code")?.textContent).toContain('"issue":"PROJ-102"');
    expect(inspector.host.textContent).toContain("flow-diagram.png");
    expect(inspector.host.querySelector("table.jira-adf-table")).not.toBeNull();
    expect(inspector.host.querySelector("hr.jira-adf-rule")).not.toBeNull();
    expect(inspector.host.textContent).toContain("spec-artifact.json");
    expect(inspector.host.textContent).toContain("Synthetic Build Artifact #102");
    expect(inspector.host.textContent).toContain("Seed comment on PROJ-102.");

    const downloadButtons = [...inspector.host.querySelectorAll<HTMLButtonElement>("button")].filter((btn) => btn.textContent?.trim() === "Download");
    expect(downloadButtons.length).toBeGreaterThanOrEqual(1);
    downloadButtons[0]?.click();
    await vi.waitFor(() => expect(inspector.host.textContent).toContain("/synthetic/downloads/spec-artifact.json"));

    const openLink = inspector.host.querySelector<HTMLAnchorElement>(".jira-link");
    openLink?.click();
    await flush();
    expect(backend.calls.some((entry) => entry.cmd === "open_url" && entry.args.url === "https://docs.example.invalid/spec")).toBe(true);
  });

  it("4. supports two-way local and remote branch navigation with strict issue-key boundaries (PROJ-10 vs PROJ-101/PROJ-102)", async () => {
    const backend = createSyntheticJiraBackend();
    const dcConn = makeDcConnection("conn-dc", "https://jira.dc.example.invalid");
    backend.connections.push(dcConn);
    backend.installMockIPC();

    const openedKeys: string[] = [];
    const actions = {
      openRefMenu: vi.fn(),
      openStashMenu: vi.fn(),
      activateRef: vi.fn(),
      deleteBranches: vi.fn(),
      deleteTags: vi.fn(),
      dropStashes: vi.fn(),
      fetchAll: vi.fn(),
      openCreateBranchFromIssue: vi.fn(),
      refresh: async () => undefined,
    } as unknown as RepoActions;
    const worktrees = {
      open: vi.fn(),
      openTerminal: vi.fn(),
      integrate: vi.fn(),
      remove: vi.fn(),
      removeMany: vi.fn(),
      openCreate: vi.fn(),
    } as unknown as WorktreeActions;

    const sidebar = mountWithApp(() => {
      const jira = {
        state: createJiraIssues(),
        chips: createIssueChips(() => [...REPO_BRANCHES, ...REPO_REMOTE_BRANCHES]),
        openSettings: vi.fn(),
        openBoard: vi.fn(),
        select: (key: string) => openedKeys.push(key),
        openInBrowser: vi.fn(),
      };
      return (
        <Sidebar
          snapshot={REPO_SNAPSHOT}
          actions={actions}
          worktrees={worktrees}
          uiPrefs={testUiPrefs()}
          selection={undefined}
          onSelectStash={vi.fn()}
          onOpenPanel={vi.fn()}
          jira={jira}
        />
      );
    });
    dispose = sidebar.dispose;
    await flush(80);

    const local101Chip = sidebar.host.querySelector<HTMLButtonElement>('[data-nav="branch:feat/PROJ-101-jira-auth"] button.chip.key');
    expect(local101Chip?.textContent).toBe("PROJ-101");
    expect(sidebar.host.querySelector('[data-nav="branch:main"] button.chip.key')).toBeNull();

    const remote10Chip = sidebar.host.querySelector<HTMLButtonElement>('[data-nav="remote:origin/chore/PROJ-10-boundary"] button.chip.key');
    expect(remote10Chip?.textContent).toBe("PROJ-10");
    remote10Chip?.click();
    await flush();
    expect(openedKeys).toEqual(["PROJ-10"]);

    dispose?.();
    document.body.innerHTML = "";
    const onCheckoutBranch = vi.fn();
    const onCheckoutRemoteBranch = vi.fn();
    const inspector10 = mountWithApp(() => (
      <JiraIssueInspector
        issueKey="PROJ-10"
        issue={detailToIssue(backend.issues.get("conn-dc::PROJ-10")!.issue)}
        connection={dcConn}
        repoPath="/synthetic/repo-a"
        branches={REPO_BRANCHES}
        remoteBranches={REPO_REMOTE_BRANCHES}
        currentBranch="feat/PROJ-101-jira-auth"
        onOpen={vi.fn()}
        onCheckoutBranch={onCheckoutBranch}
        onCheckoutRemoteBranch={onCheckoutRemoteBranch}
      />
    ));
    dispose = inspector10.dispose;
    await vi.waitFor(() => expect(inspector10.host.textContent).toContain("origin/chore/PROJ-10-boundary"));
    const gitContext10 = inspector10.host.querySelector('section[aria-label="Linked Git context"]') as HTMLElement;
    expect(gitContext10.textContent).not.toContain("feat/PROJ-101-jira-auth");
    expect(gitContext10.textContent).not.toContain("fix/PROJ-102-attachments");
    buttonNamed(gitContext10, "Checkout")?.click();
    expect(onCheckoutRemoteBranch).toHaveBeenCalledWith("origin/chore/PROJ-10-boundary");

    dispose?.();
    document.body.innerHTML = "";
    const inspector102 = mountWithApp(() => (
      <JiraIssueInspector
        issueKey="PROJ-102"
        issue={detailToIssue(backend.issues.get("conn-dc::PROJ-102")!.issue)}
        connection={dcConn}
        repoPath="/synthetic/repo-a"
        branches={REPO_BRANCHES}
        remoteBranches={REPO_REMOTE_BRANCHES}
        currentBranch="feat/PROJ-101-jira-auth"
        onOpen={vi.fn()}
        onCheckoutBranch={onCheckoutBranch}
        onCheckoutRemoteBranch={onCheckoutRemoteBranch}
      />
    ));
    dispose = inspector102.dispose;
    await vi.waitFor(() => expect(inspector102.host.textContent).toContain("origin/fix/PROJ-102-attachments"));
    const gitContext102 = inspector102.host.querySelector('section[aria-label="Linked Git context"]') as HTMLElement;
    expect(gitContext102.textContent).toContain("fix/PROJ-102-attachments");
    expect(gitContext102.textContent).toContain("origin/fix/PROJ-102-attachments");
    expect(gitContext102.textContent).not.toContain("PROJ-10-boundary");
    const checkoutButtons = [...gitContext102.querySelectorAll<HTMLButtonElement>("button")].filter((btn) => btn.textContent?.trim() === "Checkout");
    expect(checkoutButtons).toHaveLength(2);
    checkoutButtons[0]?.click();
    checkoutButtons[1]?.click();
    expect(onCheckoutBranch).toHaveBeenCalledWith("fix/PROJ-102-attachments");
    expect(onCheckoutRemoteBranch).toHaveBeenCalledWith("origin/fix/PROJ-102-attachments");
  });

  it("5. posts updates once with idempotency keys and reflects the confirmed server result without duplicates", async () => {
    const backend = createSyntheticJiraBackend();
    const dcConn = makeDcConnection("conn-dc", "https://jira.dc.example.invalid");
    backend.connections.push(dcConn);
    backend.installMockIPC();

    const view = mountWithApp(() => (
      <JiraIssueInspector
        issueKey="PROJ-101"
        issue={detailToIssue(backend.issues.get("conn-dc::PROJ-101")!.issue)}
        connection={dcConn}
        onOpen={vi.fn()}
      />
    ));
    dispose = view.dispose;
    await vi.waitFor(() => expect(view.host.querySelector('textarea[aria-label="Add comment"]')).not.toBeNull());

    backend.holdNextComment();
    const commentBox = view.host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Add comment"]')!;
    type(commentBox, "Single post verified");
    await flush();
    commentBox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true }));
    commentBox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true }));
    buttonNamed(view.host, "Comment")?.click();
    await flush();

    const addCalls = backend.calls.filter((entry) => entry.cmd === "jira_comment_add");
    expect(addCalls).toHaveLength(1);
    expect(addCalls[0]?.args.clientOpId).toBeTruthy();

    backend.releaseHeldComment();
    await vi.waitFor(() => expect(view.host.textContent).toContain("Single post verified"));
    expect(commentBox.value).toBe("");
    expect(backend.issues.get("conn-dc::PROJ-101")!.comments.filter((c) => c.body_text === "Single post verified")).toHaveLength(1);

    const replay1 = await client.jiraCommentAdd("conn-dc", "PROJ-101", "Idempotent replay note", "op-replay-fixed-1");
    const replay2 = await client.jiraCommentAdd("conn-dc", "PROJ-101", "Idempotent replay note", "op-replay-fixed-1");
    expect(replay1.comments.filter((c) => c.body_text === "Idempotent replay note")).toHaveLength(1);
    expect(replay2.comments.filter((c) => c.body_text === "Idempotent replay note")).toHaveLength(1);

    buttonNamed(view.host, "Edit details")?.click();
    await flush();
    type(view.host.querySelector<HTMLInputElement>('input[aria-label="Issue summary"]')!, "Server-confirmed updated summary");
    await flush();
    buttonNamed(view.host, "Save details")?.click();
    await vi.waitFor(() => expect(view.host.textContent).toContain("Server-confirmed updated summary"));
    const updateCall = backend.calls.find((entry) => entry.cmd === "jira_issue_update");
    expect((updateCall?.args.update as { client_op_id?: string } | undefined)?.client_op_id).toBeTruthy();
  });

  it("6. preserves comment drafts across permission and network failures and full reloads until confirmed post, and enforces read-only capabilities", async () => {
    const backend = createSyntheticJiraBackend();
    const dcConn = makeDcConnection("conn-dc", "https://jira.dc.example.invalid");
    backend.connections.push(dcConn);
    backend.installMockIPC();

    const mountInspector = async (conn: JiraConnection = dcConn) => {
      dispose?.();
      document.body.innerHTML = "";
      const view = mountWithApp(() => (
        <JiraIssueInspector
          issueKey="PROJ-101"
          issue={detailToIssue(backend.issues.get("conn-dc::PROJ-101")!.issue)}
          connection={conn}
          onOpen={vi.fn()}
        />
      ));
      dispose = view.dispose;
      await vi.waitFor(() => expect(view.host.textContent).toContain("Acceptance Details"));
      return view;
    };

    const first = await mountInspector();
    const box1 = first.host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Add comment"]')!;
    type(box1, "Draft surviving permission and network failures");
    await flush(30);

    backend.setNextCommentFault({ kind: "forbidden", message: "Permission denied commenting on PROJ-101" });
    buttonNamed(first.host, "Comment")?.click();
    await vi.waitFor(() => expect(first.host.textContent).toContain("Permission denied commenting on PROJ-101"));
    expect(box1.value).toBe("Draft surviving permission and network failures");
    expect(backend.drafts.get("conn-dc::PROJ-101::comment")?.body_text).toBe("Draft surviving permission and network failures");

    const afterPermReload = await mountInspector();
    await vi.waitFor(() =>
      expect(afterPermReload.host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Add comment"]')?.value).toBe(
        "Draft surviving permission and network failures",
      ),
    );

    backend.setNextCommentFault({ kind: "network", message: "Network unreachable" });
    buttonNamed(afterPermReload.host, "Comment")?.click();
    await vi.waitFor(() => expect(afterPermReload.host.textContent).toContain("Network unreachable"));
    expect(backend.drafts.get("conn-dc::PROJ-101::comment")?.body_text).toBe("Draft surviving permission and network failures");

    const afterNetReload = await mountInspector();
    await vi.waitFor(() =>
      expect(afterNetReload.host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Add comment"]')?.value).toBe(
        "Draft surviving permission and network failures",
      ),
    );

    buttonNamed(afterNetReload.host, "Comment")?.click();
    await vi.waitFor(() => expect(afterNetReload.host.textContent).toContain("Draft surviving permission and network failures"));
    await vi.waitFor(() => expect(afterNetReload.host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Add comment"]')?.value).toBe(""));
    await vi.waitFor(() => expect(backend.drafts.has("conn-dc::PROJ-101::comment")).toBe(false));

    const afterConfirmedReload = await mountInspector();
    expect(afterConfirmedReload.host.textContent).toContain("Draft surviving permission and network failures");
    expect(afterConfirmedReload.host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Add comment"]')?.value).toBe("");

    const readOnlyIssue = backend.issues.get("conn-dc::PROJ-101")!;
    backend.issues.set("conn-dc::PROJ-101", {
      ...readOnlyIssue,
      issue: { ...readOnlyIssue.issue, capabilities: { ...READ_ONLY_CAPS } },
    });
    const readOnlyView = await mountInspector({ ...dcConn, capabilities: { ...READ_ONLY_CAPS } });
    expect(buttonNamed(readOnlyView.host, "Edit details")).toBeUndefined();
    expect(buttonNamed(readOnlyView.host, "Assign to me")).toBeUndefined();
    expect(readOnlyView.host.querySelector('textarea[aria-label="Add comment"]')).toBeNull();
  });
});
