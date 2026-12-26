import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { createSignal, Show } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { JiraOutboxItem } from "../ipc/bindings/JiraOutboxItem";
import type { JiraTransition } from "../ipc/bindings/JiraTransition";
import type { RepoJiraBinding } from "../ipc/bindings/RepoJiraBinding";
import { JiraBoard, type JiraBoardProps } from "./JiraBoard";
import {
  jiraBoard1Fixture as board1,
  jiraBoard2Fixture as board2,
  jiraBoardConnectionFixture as connection,
  jiraBoardPullsFixture as pulls,
  jiraBoardSnapshotFixture as snapshot,
} from "./jiraBoardFixtures";
import { buttonNamed, choose, flush, mountWithApp, type } from "./testkit";

let dispose: (() => void) | undefined;

afterEach(async () => {
  dispose?.();
  dispose = undefined;
  clearMocks();
  await flush();
  document.body.innerHTML = "";
});

function mount(overrides: Partial<JiraBoardProps> = {}) {
  const callbacks = {
    onSelectIssue: overrides.onSelectIssue ?? vi.fn(),
    onCreateBranch: overrides.onCreateBranch ?? vi.fn(),
    onCheckoutBranch: overrides.onCheckoutBranch ?? vi.fn(),
    onSelectPull: overrides.onSelectPull ?? vi.fn(),
    onOpenInBrowser: overrides.onOpenInBrowser ?? vi.fn(),
    onOpenSettings: overrides.onOpenSettings ?? vi.fn(),
    onClose: overrides.onClose ?? vi.fn(),
  };
  const view = mountWithApp(() => (
    <JiraBoard
      repoPath="/repo"
      connections={[connection]}
      branches={["main", "feature/ABC-155-switcher"]}
      currentBranch="main"
      pulls={pulls}
      {...overrides}
      {...callbacks}
    />
  ));
  dispose = view.dispose;
  return { ...view, ...callbacks };
}

describe("Jira board center view", () => {
  it("shows empty state with settings and close actions when no enabled site is connected", () => {
    const { host, onOpenSettings, onClose } = mount({ connections: [{ ...connection, enabled: false }] });

    expect(host.textContent).toContain("No Jira site connected");
    buttonNamed(host, "Open Jira settings")?.click();
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
    buttonNamed(host, "Back to graph")?.click();
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("loads repo binding, boards, sprints, filters cards, and triggers Git branch and PR actions", async () => {
    const binding: RepoJiraBinding = {
      repo_path: "/repo",
      connection_id: "j1",
      project_keys: ["ABC"],
      default_board_id: 7,
      branch_template: "{key}-{slug}",
      auto_transition_on_branch: null,
      updated_at: 1,
    };
    const calls: Array<{ cmd: string; args: unknown }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "jira_repo_binding_get") return binding;
      if (cmd === "jira_boards_list") return [board1, board2];
      if (cmd === "jira_board_snapshot") return snapshot();
      return null;
    });

    const { host, onSelectIssue, onCreateBranch, onCheckoutBranch, onSelectPull, onOpenInBrowser } = mount();

    await vi.waitFor(() => expect(host.querySelectorAll(".jira-card").length).toBe(2));
    expect([...host.querySelectorAll(".jira-column-head h3")].map((el) => el.textContent)).toEqual(["To Do", "In Progress", "Done"]);

    const card155 = host.querySelector('[data-issue-key="ABC-155"]') as HTMLElement;
    const card101 = host.querySelector('[data-issue-key="ABC-101"]') as HTMLElement;

    buttonNamed(card155, "Checkout")?.click();
    expect(onCheckoutBranch).toHaveBeenCalledWith("feature/ABC-155-switcher");

    card155.querySelector<HTMLButtonElement>(".jira-pr-pill")?.click();
    expect(onSelectPull).toHaveBeenCalledWith(42);

    buttonNamed(card101, "Create branch")?.click();
    expect(onCreateBranch).toHaveBeenCalledWith(expect.objectContaining({ key: "ABC-101" }));

    card155.click();
    expect(onSelectIssue).toHaveBeenCalledWith("ABC-155", "j1");

    card155.querySelector<HTMLButtonElement>('button[aria-label="Open ABC-155 in browser"]')?.click();
    expect(onOpenInBrowser).toHaveBeenCalledWith(expect.objectContaining({ key: "ABC-155" }));

    buttonNamed(host, "Assigned to me")?.click();
    await flush();
    expect([...host.querySelectorAll(".jira-card")].map((el) => el.getAttribute("data-issue-key"))).toEqual(["ABC-155"]);

    buttonNamed(host, "Assigned to me")?.click();
    buttonNamed(host, "Linked to repo")?.click();
    await flush();
    expect([...host.querySelectorAll(".jira-card")].map((el) => el.getAttribute("data-issue-key"))).toEqual(["ABC-155"]);

    buttonNamed(host, "Linked to repo")?.click();
    const search = host.querySelector<HTMLInputElement>('input[aria-label="Filter board issues"]');
    type(search, "cleanup");
    await flush();
    expect([...host.querySelectorAll(".jira-card")].map((el) => el.getAttribute("data-issue-key"))).toEqual(["ABC-101"]);

    type(search, "");
    await choose(host, "Sprint", "Backlog");
    await flush();
    expect([...host.querySelectorAll(".jira-card")].map((el) => el.getAttribute("data-issue-key"))).toEqual(["ABC-101"]);

    await choose(host, "Board", "Platform Kanban");
    await vi.waitFor(() =>
      expect(calls.some((entry) => entry.cmd === "jira_board_snapshot" && (entry.args as { boardId: number }).boardId === 9)).toBe(true),
    );
  });

  it("supports keyboard column transitions, Sync now, and outbox flush/retry banner", async () => {
    const outbox: JiraOutboxItem[] = [
      {
        id: "ob-fail",
        connection_id: "j1",
        issue_key: "ABC-155",
        op: "transition",
        payload_json: "{}",
        status: "failed",
        attempts: 1,
        next_retry_at: 0,
        last_error: "403 Forbidden",
        created_at: 1,
        updated_at: 2,
      },
      {
        id: "ob-pend",
        connection_id: "j1",
        issue_key: "ABC-101",
        op: "add_comment",
        payload_json: "{}",
        status: "pending",
        attempts: 0,
        next_retry_at: 0,
        last_error: null,
        created_at: 1,
        updated_at: 2,
      },
    ];
    const transitions: JiraTransition[] = [
      { id: "t-done", name: "Complete", to_status_id: "5", to_status_name: "Done", to_status_category: "done", has_required_fields: false },
    ];
    const calls: Array<{ cmd: string; args: unknown }> = [];

    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "jira_repo_binding_get") return null;
      if (cmd === "jira_boards_list") return [board1];
      if (cmd === "jira_board_snapshot") return snapshot({ pending_outbox: outbox });
      if (cmd === "jira_board_sync") return snapshot({ pending_outbox: outbox });
      if (cmd === "jira_issue_transitions") return transitions;
      if (cmd === "jira_issue_transition") return { issue: snapshot().issues[1], comments: [], transitions, pending_outbox: [] };
      if (cmd === "jira_outbox_flush") return [];
      if (cmd === "jira_outbox_retry") return [];
      return null;
    });

    const { host } = mount();
    await vi.waitFor(() => expect(host.querySelectorAll(".jira-card").length).toBe(2));

    expect(host.textContent).toContain("1 pending");
    expect(host.textContent).toContain("1 failed");
    expect(host.textContent).toContain("403 Forbidden");

    const card155 = host.querySelector('[data-issue-key="ABC-155"]') as HTMLElement;
    card155.dispatchEvent(new KeyboardEvent("keydown", { key: "]", bubbles: true }));
    await vi.waitFor(() => expect(calls.some((entry) => entry.cmd === "jira_issue_transition")).toBe(true));

    buttonNamed(host, "Sync now")?.click();
    await vi.waitFor(() => expect(calls.some((entry) => entry.cmd === "jira_board_sync")).toBe(true));

    buttonNamed(host, "Flush queue")?.click();
    await vi.waitFor(() => expect(calls.some((entry) => entry.cmd === "jira_outbox_flush")).toBe(true));
    await vi.waitFor(() => expect(buttonNamed(host, "Retry failed")?.disabled).toBe(false));

    buttonNamed(host, "Retry failed")?.click();
    await vi.waitFor(() => expect(calls.some((entry) => entry.cmd === "jira_outbox_retry")).toBe(true));
  });

  it("shows an empty-filter state with Clear filters and supports arrow-key navigation across cards", async () => {
    mockIPC((cmd) => {
      if (cmd === "jira_repo_binding_get") return null;
      if (cmd === "jira_boards_list") return [board1, board2];
      if (cmd === "jira_board_snapshot") return snapshot();
      return null;
    });

    const onSelectIssue = vi.fn();
    const { host } = mount({ onSelectIssue });
    await vi.waitFor(() => expect(host.textContent).toContain("ABC-155"));

    const card155 = host.querySelector('[data-issue-key="ABC-155"]') as HTMLElement;
    card155.focus();
    card155.dispatchEvent(new KeyboardEvent("keydown", { key: " ", bubbles: true }));
    expect(onSelectIssue).toHaveBeenCalledWith("ABC-155", "j1");

    const search = host.querySelector<HTMLInputElement>('input[aria-label="Filter board issues"]')!;
    type(search, "no-such-ticket");
    await flush();
    expect(host.textContent).toContain("No issues match the current filters");

    buttonNamed(host, "Clear filters")?.click();
    await flush();
    expect(search.value).toBe("");
    expect(host.textContent).toContain("ABC-155");
  });

  it("shows Retry and Open Jira settings when loading the board snapshot fails", async () => {
    let attempts = 0;
    mockIPC((cmd) => {
      if (cmd === "jira_repo_binding_get") return null;
      if (cmd === "jira_boards_list") return [board1];
      if (cmd === "jira_board_snapshot") {
        attempts += 1;
        if (attempts === 1) throw { kind: "network", message: "Offline: could not reach Jira", output: null };
        return snapshot();
      }
      return null;
    });

    const onOpenSettings = vi.fn();
    const { host } = mount({ onOpenSettings });
    await vi.waitFor(() => expect(host.textContent).toContain("Offline: could not reach Jira"));

    buttonNamed(host, "Open Jira settings")?.click();
    expect(onOpenSettings).toHaveBeenCalledTimes(1);

    expect(attempts).toBe(1);
    buttonNamed(host, "Retry")?.click();
    await vi.waitFor(() => expect(host.textContent).toContain("ABC-155"));
    expect(attempts).toBe(2);
  });

  it("preserves board filters when unmounted and remounted within the same QueryClient", async () => {
    mockIPC((cmd) => {
      if (cmd === "jira_repo_binding_get") return null;
      if (cmd === "jira_boards_list") return [board1, board2];
      if (cmd === "jira_board_snapshot") return snapshot();
      return null;
    });

    const [visible, setVisible] = createSignal(true);
    const view = mountWithApp(() => (
      <Show when={visible()}>
        <JiraBoard
          repoPath="/repo"
          connections={[connection]}
          branches={["main", "feature/ABC-155-switcher"]}
          currentBranch="main"
          pulls={pulls}
          onSelectIssue={vi.fn()}
          onCreateBranch={vi.fn()}
          onCheckoutBranch={vi.fn()}
          onSelectPull={vi.fn()}
          onOpenInBrowser={vi.fn()}
          onOpenSettings={vi.fn()}
          onClose={vi.fn()}
        />
      </Show>
    ));
    dispose = view.dispose;

    await vi.waitFor(() => expect(view.host.textContent).toContain("ABC-155"));
    const search = view.host.querySelector<HTMLInputElement>('input[aria-label="Filter board issues"]')!;
    type(search, "ABC-155");
    await flush();
    expect(search.value).toBe("ABC-155");

    setVisible(false);
    await flush();
    setVisible(true);
    await vi.waitFor(() => expect(view.host.textContent).toContain("ABC-155"));
    expect(view.host.querySelector<HTMLInputElement>('input[aria-label="Filter board issues"]')?.value).toBe("ABC-155");
  });

  it("supports cross-project Jira search via jira_issues_search and selects matching remote issues", async () => {
    const calls: Array<{ cmd: string; args: unknown }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "jira_repo_binding_get") return null;
      if (cmd === "jira_boards_list") return [board1];
      if (cmd === "jira_board_snapshot") return snapshot();
      if (cmd === "jira_issues_search") {
        return {
          issues: [
            {
              key: "OPS-99",
              summary: "Rotate staging webhook secret",
              status: "To Do",
              status_category: "todo",
              issue_type: "Task",
              project: "OPS",
              assignee: "Sam Lee",
              updated_at: "2026-10-01T09:30:00.000+0000",
              web_url: "https://your-site.atlassian.net/browse/OPS-99",
              connection_id: "j1",
            },
          ],
          total: 1,
          capped: false,
        };
      }
      return null;
    });

    const onSelectIssue = vi.fn();
    const { host } = mount({
      remoteBranches: ["origin/feature/ABC-155-remote"],
      onSelectIssue,
    });
    await vi.waitFor(() => expect(host.textContent).toContain("ABC-155"));
    expect(host.textContent).toContain("origin/feature/ABC-155-remote");

    const search = host.querySelector<HTMLInputElement>('input[aria-label="Filter board issues"]')!;
    type(search, "OPS-99");
    await flush();
    buttonNamed(host, "Search Jira")?.click();

    await vi.waitFor(() => expect(calls.some((entry) => entry.cmd === "jira_issues_search")).toBe(true));
    await vi.waitFor(() => expect(host.textContent).toContain("OPS-99"));
    const resultBtn = host.querySelector<HTMLButtonElement>('[data-search-issue-key="OPS-99"]');
    expect(resultBtn).not.toBeNull();
    resultBtn?.click();
    expect(onSelectIssue).toHaveBeenCalledWith("OPS-99", "j1");
  });
});
