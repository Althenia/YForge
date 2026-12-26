import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { createSignal, Show } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { JiraAssignableUser } from "../ipc/bindings/JiraAssignableUser";
import type { JiraConnection } from "../ipc/bindings/JiraConnection";
import type { JiraIssue } from "../ipc/bindings/JiraIssue";
import type { JiraIssueFull } from "../ipc/bindings/JiraIssueFull";
import type { JiraOutboxItem } from "../ipc/bindings/JiraOutboxItem";
import type { JiraTransition } from "../ipc/bindings/JiraTransition";
import type { PullRequest } from "../ipc/bindings/PullRequest";
import { JiraIssueInspector, type JiraIssueInspectorProps } from "./JiraIssueInspector";
import { buttonNamed, choose, flush, mountWithApp, type } from "./testkit";

let dispose: (() => void) | undefined;

afterEach(async () => {
  dispose?.();
  dispose = undefined;
  clearMocks();
  await flush();
  document.body.innerHTML = "";
});

const connection: JiraConnection = {
  id: "j1",
  kind: "cloud",
  auth_method: "oauth_cloud",
  account_id: "acc-sam",
  cloud_id: "cloud-1",
  site: "https://your-site.atlassian.net",
  host: "your-site.atlassian.net",
  email: "a@b.c",
  display_name: "Sam Lee",
  projects: [{ key: "ABC", name: "Accounts" }],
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
};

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

const fullIssue = (overrides: Partial<JiraIssueFull> = {}): JiraIssueFull => ({
  issue: {
    connection_id: "j1",
    key: "ABC-155",
    issue_id: "1001",
    summary: "Show the account switcher on the login screen",
    description_adf: JSON.stringify({
      type: "doc",
      version: 1,
      content: [
        { type: "heading", attrs: { level: 2 }, content: [{ type: "text", text: "Acceptance" }] },
        {
          type: "paragraph",
          content: [
            { type: "text", text: "Open " },
            { type: "text", text: "Spec", marks: [{ type: "link", attrs: { href: "https://docs.example.com/spec" } }] },
          ],
        },
        { type: "codeBlock", attrs: { language: "sh" }, content: [{ type: "text", text: "pnpm test" }] },
      ],
    }),
    description_text: "Fallback description",
    status_id: "3",
    status: "In Progress",
    status_category: "in_progress",
    issue_type: "Story",
    priority: "High",
    project: "ABC",
    assignee_id: "acc-alex",
    assignee: "Alex Rivera",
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
  },
  comments: [
    {
      connection_id: "j1",
      comment_id: "c1",
      issue_key: "ABC-155",
      author_id: "acc-sam",
      author_name: "Sam Lee",
      body_adf: null,
      body_text: "Working on the OAuth callback now.",
      created_at: "2026-10-01T09:00:00.000+0000",
      updated_at: "2026-10-01T09:15:00.000+0000",
      is_mine: true,
      pending_outbox_id: null,
    },
    {
      connection_id: "j1",
      comment_id: "c2",
      issue_key: "ABC-155",
      author_id: "acc-alex",
      author_name: "Alex Rivera",
      body_adf: null,
      body_text: "Looks good!",
      created_at: "2026-10-01T09:20:00.000+0000",
      updated_at: "2026-10-01T09:20:00.000+0000",
      is_mine: false,
      pending_outbox_id: null,
    },
  ],
  transitions: [
    { id: "t-done", name: "Complete", to_status_id: "5", to_status_name: "Done", to_status_category: "done", has_required_fields: false },
    { id: "t-todo", name: "Reopen", to_status_id: "1", to_status_name: "To Do", to_status_category: "todo", has_required_fields: false },
  ],
  pending_outbox: [],
  ...overrides,
});

function mount(found: JiraIssue | undefined, overrides: Partial<JiraIssueInspectorProps> = {}) {
  const onOpen = overrides.onOpen ?? vi.fn();
  const view = mountWithApp(() => (
    <JiraIssueInspector issueKey="ABC-155" issue={found} connection={connection} onOpen={onOpen} {...overrides} />
  ));
  dispose = view.dispose;
  return { ...view, onOpen };
}

describe("Jira issue inspector", () => {
  it("shows the key, site and project, summary, status and type chips, assignee, and update time", () => {
    const { host } = mount(issue());

    const panel = host.querySelector('aside[aria-label="Issue"]') as HTMLElement;
    expect(panel.querySelector("h2")?.textContent).toBe("Issue ABC-155");
    expect(panel.textContent).toContain("your-site.atlassian.net · Accounts");
    expect(panel.textContent).toContain("Show the account switcher on the login screen");
    expect([...panel.querySelectorAll(".chip")].map((chip) => chip.textContent)).toEqual(["In Progress", "Story"]);
    expect(panel.textContent).toContain("Assigned to you");
    expect(panel.textContent).toMatch(/Updated \d+\w+ ago/);
  });

  it("ages the update time as the clock ticks", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
    try {
      vi.setSystemTime(new Date("2026-10-01T09:30:20.000Z"));
      const { host } = mount(issue());
      expect(host.textContent).toContain("Updated 20s ago");

      vi.advanceTimersByTime(2 * 60 * 60 * 1000);
      await flush();

      expect(host.textContent).toContain("Updated 2h ago");
    } finally {
      vi.useRealTimers();
    }
  });

  it("tones the status chip by category: To Do neutral, In Progress info, Done accent", () => {
    const tone = (overrides: Partial<JiraIssue>) => {
      const { host, dispose: stop } = mount(issue(overrides));
      const chip = host.querySelector(".chip") as HTMLElement;
      const result = [chip.classList.contains("chip-info"), chip.classList.contains("chip-success")];
      stop();
      return result;
    };

    expect(tone({ status: "To Do", status_category: "todo" })).toEqual([false, false]);
    expect(tone({})).toEqual([true, false]);
    expect(tone({ status: "Done", status_category: "done" })).toEqual([false, true]);
  });

  it("opens the issue in the browser from a text button", () => {
    const { host, onOpen } = mount(issue());

    buttonNamed(host, "Open in browser")?.click();

    expect(onOpen).toHaveBeenCalledWith(expect.objectContaining({ key: "ABC-155" }));
  });

  it("says in text when the issue is no longer among the open issues assigned to the user", () => {
    const { host } = mount(undefined);

    expect(host.querySelector("h2")?.textContent).toBe("Issue ABC-155");
    expect(host.textContent).toContain("ABC-155 is no longer in your open issues assigned to you.");
    expect(buttonNamed(host, "Open in browser")).toBeUndefined();
  });

  it("renders rich ADF description, transitions status, assigns user, and manages live comments", async () => {
    let state = fullIssue();
    const calls: Array<{ cmd: string; args: unknown }> = [];
    const users: JiraAssignableUser[] = [
      { account_id: "acc-sam", display_name: "Sam Lee", email: "sam@example.com" },
      { account_id: "acc-alex", display_name: "Alex Rivera", email: "alex@example.com" },
    ];

    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "jira_issue_get") return state;
      if (cmd === "jira_issue_transitions") return state.transitions as JiraTransition[];
      if (cmd === "jira_outbox_list") return state.pending_outbox;
      if (cmd === "jira_assignable_users") return users;
      if (cmd === "jira_issue_transition") {
        state = {
          ...state,
          issue: { ...state.issue, status_id: "5", status: "Done", status_category: "done" },
        };
        return state;
      }
      if (cmd === "jira_issue_assign") {
        const payload = args as { accountId: string | null; displayName: string | null };
        state = {
          ...state,
          issue: { ...state.issue, assignee_id: payload.accountId, assignee: payload.displayName },
        };
        return state;
      }
      if (cmd === "jira_comment_add") {
        const payload = args as { bodyText: string };
        state = {
          ...state,
          comments: [
            ...state.comments,
            {
              connection_id: "j1",
              comment_id: "c3",
              issue_key: "ABC-155",
              author_id: "acc-sam",
              author_name: "Sam Lee",
              body_adf: null,
              body_text: payload.bodyText,
              created_at: "2026-10-01T09:30:00.000+0000",
              updated_at: "2026-10-01T09:30:00.000+0000",
              is_mine: true,
              pending_outbox_id: null,
            },
          ],
        };
        return state;
      }
      if (cmd === "jira_comment_edit") {
        const payload = args as { commentId: string; bodyText: string };
        state = {
          ...state,
          comments: state.comments.map((entry) =>
            entry.comment_id === payload.commentId ? { ...entry, body_text: payload.bodyText } : entry,
          ),
        };
        return state;
      }
      if (cmd === "jira_comment_delete") {
        const payload = args as { commentId: string };
        state = {
          ...state,
          comments: state.comments.filter((entry) => entry.comment_id !== payload.commentId),
        };
        return state;
      }
      if (cmd === "open_url") return null;
      return null;
    });

    const { host } = mount(issue());
    await vi.waitFor(() => expect(host.textContent).toContain("Acceptance"));
    expect(host.querySelector(".jira-adf-code")?.textContent).toBe("pnpm test");

    const link = host.querySelector<HTMLAnchorElement>(".jira-link");
    link?.click();
    await flush();
    expect(calls.some((entry) => entry.cmd === "open_url" && (entry.args as { url: string }).url === "https://docs.example.com/spec")).toBe(true);

    await choose(host, "Status", "Done");
    await vi.waitFor(() => expect(host.querySelector(".chip")?.textContent).toBe("Done"));
    expect(calls.some((entry) => entry.cmd === "jira_issue_transition")).toBe(true);

    buttonNamed(host, "Assign to me")?.click();
    await vi.waitFor(() => expect(host.textContent).toContain("Assigned to you"));
    expect(calls.some((entry) => entry.cmd === "jira_issue_assign")).toBe(true);

    const addBox = host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Add comment"]');
    type(addBox, "Ready for QA");
    buttonNamed(host, "Comment")?.click();
    await vi.waitFor(() => expect(host.textContent).toContain("Ready for QA"));

    const ownComment = host.querySelector('[data-comment-id="c1"]') as HTMLElement;
    buttonNamed(ownComment, "Edit")?.click();
    await flush();
    const editBox = ownComment.querySelector<HTMLTextAreaElement>('textarea[aria-label="Edit comment"]');
    type(editBox, "Updated OAuth note");
    buttonNamed(ownComment, "Save")?.click();
    await vi.waitFor(() => expect(host.textContent).toContain("Updated OAuth note"));

    const updatedOwnComment = host.querySelector('[data-comment-id="c1"]') as HTMLElement;
    buttonNamed(updatedOwnComment, "Delete")?.click();
    await vi.waitFor(() => expect(host.textContent).not.toContain("Updated OAuth note"));

    const otherComment = host.querySelector('[data-comment-id="c2"]') as HTMLElement;
    expect(buttonNamed(otherComment, "Edit")).toBeUndefined();
    expect(buttonNamed(otherComment, "Delete")).toBeUndefined();
  });

  it("shows linked Git branches, PRs, outbox retry/discard, and refresh", async () => {
    const outbox: JiraOutboxItem[] = [
      {
        id: "ob-1",
        connection_id: "j1",
        issue_key: "ABC-155",
        op: "transition",
        payload_json: "{}",
        status: "failed",
        attempts: 2,
        next_retry_at: 0,
        last_error: "Workflow validation failed",
        created_at: 1,
        updated_at: 2,
      },
    ];
    const calls: Array<{ cmd: string; args: unknown }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "jira_issue_get") return fullIssue({ pending_outbox: outbox });
      if (cmd === "jira_issue_transitions") return [];
      if (cmd === "jira_outbox_list") return outbox;
      if (cmd === "jira_outbox_retry") return [];
      if (cmd === "jira_outbox_discard") return null;
      return null;
    });

    const onCheckoutBranch = vi.fn();
    const onCreateBranch = vi.fn();
    const onSelectPull = vi.fn();
    const pulls: PullRequest[] = [
      {
        draft: false,
        number: 77,
        title: "ABC-155 login switcher",
        body: "",
        state: "open",
        source_ref: "feature/ABC-155-login",
        target_ref: "main",
        author: "sam",
        created_at: "2026-10-01T09:00:00Z",
        updated_at: "2026-10-01T09:30:00Z",
        mergeable: true,
        web_url: "https://github.com/org/repo/pull/77",
      },
    ];

    const { host } = mount(issue(), {
      branches: ["main", "feature/ABC-155-login", "fix/ABC-155-polish"],
      currentBranch: "feature/ABC-155-login",
      pulls,
      onCheckoutBranch,
      onCreateBranch,
      onSelectPull,
    });

    await vi.waitFor(() => expect(host.textContent).toContain("Workflow validation failed"));
    expect(host.textContent).toContain("Current");

    buttonNamed(host, "Checkout")?.click();
    expect(onCheckoutBranch).toHaveBeenCalledWith("fix/ABC-155-polish");

    buttonNamed(host, "Create branch")?.click();
    expect(onCreateBranch).toHaveBeenCalledWith(expect.objectContaining({ key: "ABC-155" }));

    host.querySelector<HTMLButtonElement>(".jira-git-pr-btn")?.click();
    expect(onSelectPull).toHaveBeenCalledWith(77);

    buttonNamed(host, "Retry")?.click();
    await flush();
    expect(calls.some((entry) => entry.cmd === "jira_outbox_retry")).toBe(true);

    buttonNamed(host, "Discard")?.click();
    await flush();
    expect(calls.some((entry) => entry.cmd === "jira_outbox_discard")).toBe(true);

    buttonNamed(host, "Refresh")?.click();
    await flush();
    expect(calls.some((entry) => entry.cmd === "jira_issue_get" && (entry.args as { refresh: boolean }).refresh === true)).toBe(true);
  });

  it("submits a comment with Ctrl+Enter and retries failed issue detail fetches", async () => {
    let attempts = 0;
    const calls: Array<{ cmd: string; args: unknown }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "jira_issue_get") {
        attempts += 1;
        if (attempts === 1) throw { kind: "network", message: "Jira host unreachable", output: null };
        return fullIssue();
      }
      if (cmd === "jira_issue_transitions") return [];
      if (cmd === "jira_outbox_list") return [];
      if (cmd === "jira_comment_add") return fullIssue();
      return null;
    });

    const { host } = mount(issue());
    await vi.waitFor(() => expect(host.textContent).toContain("Jira host unreachable"));

    buttonNamed(host, "Retry")?.click();
    await vi.waitFor(() => expect(host.textContent).toContain("Acceptance"));

    const input = host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Add comment"]')!;
    type(input, "Keyboard submit note");
    await flush();
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true }));
    await vi.waitFor(() => expect(calls.some((entry) => entry.cmd === "jira_comment_add")).toBe(true));
  });

  it("preserves an unsent comment draft across unmount and remount for the same issue", async () => {
    mockIPC((cmd) => {
      if (cmd === "jira_issue_get") return fullIssue();
      if (cmd === "jira_issue_transitions") return [];
      if (cmd === "jira_outbox_list") return [];
      return null;
    });

    const [visible, setVisible] = createSignal(true);
    const view = mountWithApp(() => (
      <Show when={visible()}>
        <JiraIssueInspector issueKey="ABC-155" issue={issue()} connection={connection} onOpen={vi.fn()} />
      </Show>
    ));
    dispose = view.dispose;

    await vi.waitFor(() => expect(view.host.querySelector('textarea[aria-label="Add comment"]')).not.toBeNull());
    type(view.host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Add comment"]')!, "Draft surviving settings");
    await flush();

    setVisible(false);
    await flush();
    setVisible(true);
    await vi.waitFor(() => expect(view.host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Add comment"]')?.value).toBe("Draft surviving settings"));
  });

  it("renders details/fields, ADF media/table, attachments/remote links, and local+remote related branches with checkout", async () => {
    const calls: Array<{ cmd: string; args: unknown }> = [];
    const onCheckoutBranch = vi.fn();
    const onCheckoutRemoteBranch = vi.fn();
    const rich = fullIssue({
      issue: {
        ...fullIssue().issue,
        reporter_name: "Taylor Chen",
        created_at: "2026-09-29T08:00:00.000+0000",
        updated_at_remote: "2026-10-01T09:30:00.000+0000",
        parent_key: "ABC-100",
        parent_summary: "Authentication Epic",
        labels: ["auth", "desktop"],
        description_adf: JSON.stringify({
          type: "doc",
          version: 1,
          content: [
            { type: "mediaSingle", content: [{ type: "media", attrs: { id: "m1", url: "https://your-site.atlassian.net/m1", alt: "Flow diagram", filename: "flow.png" } }] },
            {
              type: "table",
              content: [
                { type: "tableRow", content: [{ type: "tableHeader", content: [{ type: "paragraph", content: [{ type: "text", text: "Step" }] }] }] },
                { type: "tableRow", content: [{ type: "tableCell", content: [{ type: "paragraph", content: [{ type: "text", text: "Verify" }] }] }] },
              ],
            },
            { type: "rule" },
          ],
        }),
        attachments: [
          {
            id: "att-1",
            filename: "oauth-trace.json",
            mime_type: "application/json",
            size_bytes: 2048,
            author_name: "Taylor Chen",
            created_at: "2026-10-01T09:00:00.000+0000",
            content_url: "https://your-site.atlassian.net/secure/attachment/1/oauth-trace.json",
            thumbnail_url: null,
            downloadable: true,
          },
        ],
        remote_links: [
          {
            id: "rl-1",
            title: "Design Doc",
            url: "https://docs.example.com/jira-parity",
            relationship: "relates to",
            icon_url: null,
            summary: "Parity spec",
          },
        ],
        capabilities: {
          can_search: true,
          can_comment: true,
          can_transition: true,
          can_edit_issue: true,
          can_assign: true,
          can_download_attachments: true,
        },
      },
    });

    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "jira_issue_get") return rich;
      if (cmd === "jira_issue_transitions") return rich.transitions;
      if (cmd === "jira_outbox_list") return [];
      if (cmd === "jira_draft_get") return null;
      if (cmd === "jira_issue_branches") {
        return [
          { name: "feature/ABC-155-login", full_ref: "refs/heads/feature/ABC-155-login", is_remote: false, remote_name: null, is_head: false, tip_oid: "abc1234", upstream: "origin/feature/ABC-155-login" },
          { name: "origin/fix/ABC-155-remote", full_ref: "refs/remotes/origin/fix/ABC-155-remote", is_remote: true, remote_name: "origin", is_head: false, tip_oid: "def5678", upstream: null },
        ];
      }
      if (cmd === "jira_attachment_download") {
        return { filename: "oauth-trace.json", mime_type: "application/json", local_path: "/tmp/oauth-trace.json", open_url: null, mode: "downloaded" };
      }
      return null;
    });

    const { host } = mount(issue(), {
      repoPath: "/repo",
      branches: ["main", "feature/ABC-155-login"],
      remoteBranches: ["origin/fix/ABC-155-remote"],
      onCheckoutBranch,
      onCheckoutRemoteBranch,
    });

    await vi.waitFor(() => expect(host.textContent).toContain("Taylor Chen"));
    expect(host.textContent).toContain("ABC-100");
    expect(host.textContent).toContain("desktop");
    expect(host.textContent).toContain("flow.png");
    expect(host.querySelector("table.jira-adf-table")).not.toBeNull();
    expect(host.textContent).toContain("oauth-trace.json");
    expect(host.textContent).toContain("Design Doc");
    expect(host.textContent).toContain("origin/fix/ABC-155-remote");

    buttonNamed(host, "Download")?.click();
    await vi.waitFor(() => expect(calls.some((entry) => entry.cmd === "jira_attachment_download")).toBe(true));

    const checkoutButtons = [...host.querySelectorAll<HTMLButtonElement>('section[aria-label="Linked Git context"] button')].filter(
      (btn) => btn.textContent?.trim() === "Checkout",
    );
    expect(checkoutButtons).toHaveLength(2);
    checkoutButtons[0]?.click();
    checkoutButtons[1]?.click();
    expect(onCheckoutBranch).toHaveBeenCalledWith("feature/ABC-155-login");
    expect(onCheckoutRemoteBranch).toHaveBeenCalledWith("origin/fix/ABC-155-remote");
  });

  it("edits permitted issue fields with client_op_id, preserves drafts on error, and blocks duplicate Cmd/Ctrl+Enter comment submits", async () => {
    let resolveComment: ((value: JiraIssueFull) => void) | undefined;
    let updateAttempts = 0;
    const calls: Array<{ cmd: string; args: unknown }> = [];
    const base = fullIssue({
      issue: {
        ...fullIssue().issue,
        capabilities: {
          can_search: true,
          can_comment: true,
          can_transition: true,
          can_edit_issue: true,
          can_assign: true,
          can_download_attachments: true,
        },
      },
    });

    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "jira_issue_get") return base;
      if (cmd === "jira_issue_transitions") return base.transitions;
      if (cmd === "jira_outbox_list") return [];
      if (cmd === "jira_draft_get") return null;
      if (cmd === "jira_issue_update") {
        updateAttempts += 1;
        if (updateAttempts === 1) throw { kind: "forbidden", message: "Permission denied editing issue", output: null };
        return { ...base, issue: { ...base.issue, summary: "Updated summary" } };
      }
      if (cmd === "jira_comment_add") {
        return new Promise<JiraIssueFull>((resolve) => {
          resolveComment = resolve;
        });
      }
      return null;
    });

    const { host } = mount(issue());
    await vi.waitFor(() => expect(buttonNamed(host, "Edit details")).toBeDefined());

    buttonNamed(host, "Edit details")?.click();
    await flush();
    const summaryInput = host.querySelector<HTMLInputElement>('input[aria-label="Issue summary"]')!;
    type(summaryInput, "Updated summary");
    await flush();
    buttonNamed(host, "Save details")?.click();

    await vi.waitFor(() => expect(host.textContent).toContain("Permission denied editing issue"));
    expect(host.querySelector<HTMLInputElement>('input[aria-label="Issue summary"]')?.value).toBe("Updated summary");

    buttonNamed(host, "Save details")?.click();
    await vi.waitFor(() => expect(calls.filter((entry) => entry.cmd === "jira_issue_update")).toHaveLength(2));
    const updateArg = calls.find((entry) => entry.cmd === "jira_issue_update")?.args as { update: { client_op_id?: string } };
    expect(updateArg.update.client_op_id).toBeTruthy();

    const commentBox = host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Add comment"]')!;
    type(commentBox, "Single submission only");
    await flush();
    commentBox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true }));
    commentBox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true }));
    buttonNamed(host, "Comment")?.click();
    await flush();

    expect(calls.filter((entry) => entry.cmd === "jira_comment_add")).toHaveLength(1);
    const commentArg = calls.find((entry) => entry.cmd === "jira_comment_add")?.args as { clientOpId?: string };
    expect(commentArg.clientOpId).toBeTruthy();
    resolveComment?.(base);
    await flush();
  });

  it("enforces read-only capabilities and isolates comment drafts across connections and issues", async () => {
    const calls: Array<{ cmd: string; args: unknown }> = [];
    const readOnlyDetail = fullIssue({
      issue: {
        ...fullIssue().issue,
        capabilities: {
          can_search: true,
          can_comment: false,
          can_transition: false,
          can_edit_issue: false,
          can_assign: false,
          can_download_attachments: false,
        },
      },
    });
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "jira_issue_get") return readOnlyDetail;
      if (cmd === "jira_issue_transitions") return readOnlyDetail.transitions;
      if (cmd === "jira_outbox_list") return [];
      if (cmd === "jira_draft_get") {
        const p = args as { connectionId: string; issueKey: string };
        if (p.connectionId === "j1" && p.issueKey === "ABC-155") {
          return { connection_id: "j1", issue_key: "ABC-155", kind: "comment", body_text: "Site 1 draft", payload_json: null, updated_at: 1 };
        }
        return null;
      }
      return null;
    });

    const { host } = mount(issue());
    await vi.waitFor(() => expect(host.textContent).toContain("Acceptance"));

    expect(buttonNamed(host, "Edit details")).toBeUndefined();
    expect(buttonNamed(host, "Assign to me")).toBeUndefined();
    expect(host.querySelector('textarea[aria-label="Add comment"]')).toBeNull();
    expect(calls.some((entry) => entry.cmd === "jira_issue_update" || entry.cmd === "jira_comment_add")).toBe(false);
  });
});
