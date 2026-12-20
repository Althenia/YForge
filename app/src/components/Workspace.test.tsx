import type { GraphRow } from "../ipc/bindings/GraphRow";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { EditorView } from "@codemirror/view";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AppInfo } from "../ipc/bindings/AppInfo";
import type { RepoSnapshot } from "../ipc/bindings/RepoSnapshot";
import { createSignal, Show } from "solid-js";
import { requestFileHistory } from "../state/fileHistoryRequest";
import { forgetEditors } from "../state/fileOps";
import type { RepoActions } from "../state/repoActions";
import { defaultSettings } from "../state/settingsModel";
import { Toasts } from "./Toasts";
import { Workspace } from "./Workspace";
import { buttonNamed, choose, flush, mountWithApp, stubLayout, type } from "./testkit";

let dispose: (() => void) | undefined;
let restoreLayout: (() => void) | undefined;

class ResizeObserverStub {
  observe = () => undefined;
  unobserve = () => undefined;
  disconnect = () => undefined;
}

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", ResizeObserverStub);
  restoreLayout = stubLayout();
  mockWindows("main");
  Element.prototype.scrollIntoView = () => undefined;
  Object.defineProperty(Range.prototype, "getClientRects", { configurable: true, value: () => ({ length: 0, item: () => null }) });
  Object.defineProperty(Range.prototype, "getBoundingClientRect", { configurable: true, value: () => new DOMRect() });
});

afterEach(async () => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  restoreLayout?.();
  dispose?.();
  dispose = undefined;
  await flush();
  document.body.innerHTML = "";
  clearMocks();
  delete (Range.prototype as unknown as Record<string, unknown>).getClientRects;
  delete (Range.prototype as unknown as Record<string, unknown>).getBoundingClientRect;
});

const geometry = { row: 28, pitch: 22, gutter: 4, node: 22, mergeNode: 12, line: 2, arc: 11, refColumn: 200, refColumnMin: 32, refColumnMax: 300, authorColumn: 130, dateColumn: 130, shaColumn: 100, graphColumn: 56, messageColumnMin: 50, hitMin: 24, laneColors: 10 };
const info: AppInfo = { app_version: "0.1.0", git_version: "2.50.0" };
const counts = { modified: 0, added: 0, deleted: 0, renamed: 0, untracked: 0, conflicted: 0 };

const snapshot: RepoSnapshot = {
  root: "/r",
  main_root: "/r",
  head: { kind: "branch", name: "main", sha: "a".repeat(40) },
  upstream: null,
  counts,
  files: [],
  operation: null,
  operation_detail: null,
  last_fetch: null,
  worktrees: [{ path: "/r", head: null, branch: "main", bare: false, locked: false, prunable: false, current: true }],
  branches: ["main", "web-model-sort"],
  remote_branches: [],
  remotes: [],
  tags: [],
  stashes: [],
};

type Call = { cmd: string; args: Record<string, unknown> };

async function mountWorkspace(respond: (call: Call) => unknown = () => undefined, shape: RepoSnapshot = snapshot, onSettled?: () => void) {
  const calls: Call[] = [];
  mockIPC(
    (cmd, args) => {
      const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
      calls.push(call);
      const custom = respond(call);
      if (custom !== undefined) return custom;
      if (cmd === "settings_load") return defaultSettings;
      if (cmd === "repo_aliases_list") return [];
      if (cmd === "session_load") return { tabs: ["/r"], active: 0, groups: [] };
      if (cmd === "launch_path") return "/nowhere";
      if (cmd === "repo_open") return shape;
      if (cmd === "repo_graph") return { rows: [], carried: [], total: 0 };
      if (cmd === "recents_list" || cmd === "activity_list" || cmd === "remotes_list" || cmd === "switch_stashes") return [];
      if (cmd === "platform_repo_match") return null;
      return null;
    },
    { shouldMockEvents: true },
  );
  const mounted = mountWithApp(() => (
    <>
      <Workspace view={{ status: "ready", path: "/r", snapshot: shape, info }} geometry={geometry} onSettled={onSettled} />
      <Toasts onUndo={() => undefined} />
    </>
  ));
  dispose = mounted.dispose;
  await mounted.app.boot();
  await flush(60);
  return { ...mounted, calls };
}

describe("minimum inspector presentation (S65)", () => {
  it("starts closed, opens the selected Changes inspector, and closes without losing the selection", async () => {
    vi.stubGlobal("innerWidth", 960);
    const { host } = await mountWorkspace();
    const main = host.querySelector(".main")!;
    expect(main.classList.contains("inspector-open")).toBe(false);
    expect(host.querySelector('[aria-label="Show inspector"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('.chips button:has([data-icon="changes"])')?.click();
    expect(main.classList.contains("inspector-open")).toBe(true);
    const inspector = host.querySelector(".inspector");
    host.querySelector<HTMLButtonElement>('[aria-label="Close inspector"]')?.click();
    expect(main.classList.contains("inspector-open")).toBe(false);
    expect(host.querySelector(".inspector")).toBe(inspector);
    host.querySelector<HTMLButtonElement>('[aria-label="Show inspector"]')?.click();
    expect(main.classList.contains("inspector-open")).toBe(true);
    const escape = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    host.querySelector('.inspector')?.dispatchEvent(escape);
    expect(escape.defaultPrevented).toBe(true);
    expect(main.classList.contains("inspector-open")).toBe(false);
    expect(document.activeElement).toBe(host.querySelector('[aria-label="Show inspector"]'));
  });
});

describe("settling for a tab switch (S72)", () => {
  it("reports an unborn repository as settled at once, with no graph to wait for", async () => {
    const onSettled = vi.fn();
    const unborn: RepoSnapshot = { ...snapshot, head: { kind: "unborn", branch: "main" }, branches: [] };
    await mountWorkspace(() => undefined, unborn, onSettled);
    expect(onSettled).toHaveBeenCalled();
  });

  it("holds a repository with history until its graph has rows or its skeleton appears", async () => {
    let finish!: (page: unknown) => void;
    const first = new Promise((resolve) => { finish = resolve; });
    const onSettled = vi.fn();
    await mountWorkspace((call) => (call.cmd === "repo_graph" ? first : undefined), snapshot, onSettled);
    expect(onSettled).not.toHaveBeenCalled();

    await flush(150);
    expect(onSettled).toHaveBeenCalled();
    finish({ rows: [], carried: [], total: 0 });
    await flush(20);
  });
});

describe("Escape in the workspace", () => {
  it("is consumed even when there is nothing to close, so the system never acts on it", async () => {
    await mountWorkspace();
    const event = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });

    document.dispatchEvent(event);

    expect(event.defaultPrevented).toBe(true);
  });
});

describe("automatic fetch", () => {
  it("pauses visibly when a timed fetch fails, stops fetching, and resumes after a successful fetch from the chip", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
    try {
      let failing = true;
      const { host, calls } = await mountWorkspace(
        (call) => {
          if (call.cmd === "settings_load") return { ...defaultSettings, auto_fetch_minutes: 5 };
          if (call.cmd === "fetch" && failing) throw { kind: "internal", message: "git fetch failed", output: null };
          return undefined;
        },
        { ...snapshot, remotes: ["origin"] },
      );
      const fetches = () => calls.filter((call) => call.cmd === "fetch");
      const chip = () => [...host.querySelectorAll<HTMLButtonElement>(".chips button")].find((entry) => /Fetch now/.test(entry.getAttribute("aria-label") ?? ""));

      vi.advanceTimersByTime(5 * 60 * 1000);
      await flush(60);

      expect(fetches().map((call) => call.args.interactive)).toEqual([false]);
      expect(chip()?.textContent).toContain("Auto-fetch paused: Auto-fetch failed: See Activity for details");

      vi.advanceTimersByTime(5 * 60 * 1000);
      await flush(60);
      expect(fetches()).toHaveLength(1);

      failing = false;
      chip()?.click();
      await flush(60);
      expect(fetches()).toHaveLength(2);
      expect(host.textContent).not.toContain("Auto-fetch paused");

      vi.advanceTimersByTime(5 * 60 * 1000);
      await flush(60);
      expect(fetches()).toHaveLength(3);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("checking out a branch that a worktree owns", () => {
  const held: RepoSnapshot = {
    ...snapshot,
    worktrees: [...snapshot.worktrees, { path: "/w/web-model-sort", head: null, branch: "web-model-sort", bare: false, locked: false, prunable: false, current: false }],
  };

  it("checks it out in this worktree on double-click, opening no other tab and raising no notice (S79)", async () => {
    const { host, calls } = await mountWorkspace((call) => (call.cmd === "checkout" ? { auto_stash: "none" } : undefined), held);

    host.querySelector<HTMLElement>('[data-nav="branch:web-model-sort"]')?.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    await flush(40);

    expect(calls.filter((call) => call.cmd === "checkout").map((call) => call.args.target)).toEqual([{ kind: "local_branch", name: "web-model-sort" }]);
    expect(calls.filter((call) => call.cmd === "repo_open").map((call) => call.args.path)).not.toContain("/w/web-model-sort");
    expect(host.querySelector(".strip-notice")).toBeNull();
    expect(host.querySelector('.toast[role="alert"]')).toBeNull();
  });
});

describe("a failed operation", () => {
  it("is shown in the top-right toast stack, never inside the workspace grid (S48)", async () => {
    const { host } = await mountWorkspace((call) => {
      if (call.cmd === "checkout") throw { kind: "git_failed", message: "Checkout failed", output: "error: pathspec did not match" };
      return undefined;
    });

    host.querySelector<HTMLElement>('[data-nav="branch:web-model-sort"]')?.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    await flush(40);

    expect(host.querySelector('.toasts .toast[role="alert"] .toast-title')?.textContent).toBe("Checkout failed: the selected path did not match");
    expect(host.querySelector('.app > .toast, .app .toast[role="alert"]')).toBeNull();
  });
});

describe("Jira issue inspector", () => {
  const found = { key: "ABC-155", summary: "Show the account switcher", status: "Done", status_category: "done", issue_type: "Story", project: "ABC", assignee: "Sam Lee", updated_at: "2026-10-01T09:30:00.000+0000", web_url: "https://your-site.atlassian.net/browse/ABC-155", connection_id: "j1" };

  it("opens when an issue row in the sidebar is activated and opens the issue in the browser", async () => {
    const { host, calls } = await mountWorkspace((call) => {
      if (call.cmd === "jira_connections_list") return [{ id: "j1", kind: "cloud", site: "https://your-site.atlassian.net", host: "your-site.atlassian.net", email: "a@b.c", display_name: "Sam Lee", projects: [{ key: "ABC", name: "Accounts" }], created_at: 1 }];
      if (call.cmd === "jira_my_issues") return { issues: [found], total: 1, capped: false };
      return undefined;
    });
    host.querySelector<HTMLElement>('[data-nav="issue:ABC-155"]')?.click();
    await flush(60);

    const panel = host.querySelector('aside[aria-label="Issue"]') as HTMLElement;
    expect(panel.querySelector("h2")?.textContent).toBe("Issue ABC-155");
    expect(panel.textContent).toContain("your-site.atlassian.net · Accounts");
    expect(panel.querySelector(".chip")?.classList.contains("chip-success")).toBe(true);
    expect(host.querySelector('[data-nav="issue:ABC-155"]')?.getAttribute("aria-current")).toBe("true");
    buttonNamed(panel, "Open in browser")?.click();
    await flush();
    expect(calls.filter((call) => call.cmd === "open_url").map((call) => call.args)).toEqual([{ url: "https://your-site.atlassian.net/browse/ABC-155" }]);
  });
});

describe("file history", () => {
  const history = [{ sha: "c".repeat(40), short: "ccccccc", summary: "Tune retries", author: "Yui Lin", email: "yui@example.com", time: 1_700_000_000, path: "src/util.js", status: "modified" }];

  it("edits the selected historical revision without sending a working file save and reopens the draft", async () => {
    const { host, calls } = await mountWorkspace(({ cmd }) => {
      if (cmd === "file_history") return history;
      if (cmd === "file_at_revision") return { kind: "text", text: "archived", eol: "\n", size: 8 };
      return undefined;
    });
    requestFileHistory({ file: "src/util.js", view: "file" });
    await flush(50);
    buttonNamed(host, "Edit draft")?.click();
    await flush(30);
    const view = () => EditorView.findFromDOM(host.querySelector<HTMLElement>(".cm-editor")!);
    expect(host.querySelector(".feditor")).not.toBeNull();
    expect(view()?.state.doc.toString()).toBe("archived");
    view()?.dispatch({ changes: { from: 0, insert: "my " } });
    buttonNamed(host, "Save")?.click();
    buttonNamed(host, "Keep draft")!.click();
    await flush();
    expect(host.querySelector(".feditor")).toBeNull();
    buttonNamed(host, "Edit draft")!.click();
    await flush(30);
    expect(view()?.state.doc.toString()).toBe("my archived");
    expect(calls.some(({ cmd }) => cmd === "file_save" || cmd === "file_editable")).toBe(false);
    expect(calls.find(({ cmd }) => cmd === "file_at_revision")?.args.rev).toBe(history[0]!.sha);
  });

  it("opens in the center from a request, covering the graph, and Escape closes it back to the graph", async () => {
    const { host, calls } = await mountWorkspace((call) => {
      if (call.cmd === "file_history") return history;
      if (call.cmd === "commit_file_diff") return { path: "src/util.js", original_path: null, binary: false, old_size: null, new_size: null, hunks: [] };
      if (call.cmd === "commit_details") return null;
      return undefined;
    });

    requestFileHistory({ file: "src/util.js", view: "diff" });
    await flush(80);

    const view = host.querySelector('.center section[aria-label="File history"]');
    expect(view).not.toBeNull();
    expect(calls.find((call) => call.cmd === "file_history")?.args).toEqual({ path: "/r", file: "src/util.js", revision: null });
    expect(host.querySelector(".center .graph")?.classList.contains("covered")).toBe(true);

    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await flush(40);

    expect(host.querySelector('section[aria-label="File history"]')).toBeNull();
    expect(host.querySelector(".center .graph")?.classList.contains("covered")).toBe(false);
  });
});

describe("find in the front view (S80)", () => {
  const history = [{ sha: "c".repeat(40), short: "ccccccc", summary: "Tune retries", author: "Yui Lin", email: "yui@example.com", time: 1_700_000_000, path: "src/util.js", status: "modified" }];

  it("finds in the view covering the graph instead of searching commits, and Escape closes only the find", async () => {
    const { host } = await mountWorkspace((call) => {
      if (call.cmd === "file_history") return history;
      if (call.cmd === "commit_file_diff") return { path: "src/util.js", original_path: null, binary: false, old_size: null, new_size: null, hunks: [] };
      if (call.cmd === "commit_details") return null;
      return undefined;
    });

    host.querySelector<HTMLButtonElement>('.commandbar button[aria-label="Search commits"]')?.click();
    await flush(20);
    expect(host.querySelector('[role="search"][aria-label="Search commits"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('[role="search"] button[aria-label="Close search"]')?.click();
    await flush(20);

    requestFileHistory({ file: "src/util.js", view: "diff" });
    await flush(80);
    host.querySelector<HTMLButtonElement>('.commandbar button[aria-label="Find in file history"]')?.click();
    await flush(20);

    const bar = host.querySelector<HTMLElement>('[role="search"][aria-label="Find in file history"]');
    expect(bar).not.toBeNull();
    expect(host.querySelector('[role="search"][aria-label="Search commits"]')).toBeNull();
    const input = bar!.querySelector<HTMLInputElement>("input")!;
    expect(document.activeElement).toBe(input);
    input.value = "tune retries";
    input.dispatchEvent(new InputEvent("input", { bubbles: true }));
    await flush(20);
    expect(bar!.querySelector('[role="status"]')?.textContent).toBe("1 of 1");

    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await flush(40);
    expect(host.querySelector('[role="search"]')).toBeNull();
    expect(host.querySelector('.center section[aria-label="File history"]')).not.toBeNull();
  });
});

describe("revealing HEAD while a view covers the graph", () => {
  it("closes the covering view so the graph shows HEAD", async () => {
    const { host } = await mountWorkspace((call) => {
      if (call.cmd === "file_history") return [];
      return undefined;
    });
    requestFileHistory({ file: "src/util.js", view: "diff" });
    await flush(80);
    expect(host.querySelector(".center .graph")?.classList.contains("covered")).toBe(true);

    host.querySelector<HTMLButtonElement>('button[aria-label^="Reveal HEAD in the graph"]')?.click();
    await flush(40);

    expect(host.querySelector('section[aria-label="File history"]')).toBeNull();
    expect(host.querySelector(".center .graph")?.classList.contains("covered")).toBe(false);
  });
});

describe("AI sheet", () => {
  const changed: RepoSnapshot = {
    ...snapshot,
    counts: { ...counts, modified: 1 },
    files: [{ path: "src/app.ts", original_path: null, area: "unstaged", status: "modified" }],
  };
  const features = (["explain_changes"] as const).map((feature) => ({ feature, config: { feature, provider_id: "p1", model_id: "m", prompt_template: "{context}" }, enabled: true, available: true, default_prompt_template: "{context}" }));
  const respond = (call: Call) => {
    if (call.cmd === "ai_feature_config_list") return features;
    if (call.cmd === "ai_explain_changes") return { items: [{ path: "src/app.ts", text: "Wires the app." }], excluded: [], truncated: [] };
    return undefined;
  };

  it("opens over the graph in the center beside the inspector and Escape closes only the sheet", async () => {
    const { host, calls } = await mountWorkspace(respond, changed);

    host.querySelector<HTMLButtonElement>('.inspector button[aria-label="Explain the working-tree changes"]')?.click();
    await flush(60);

    const sheet = host.querySelector(".ai-sheet");
    expect(sheet?.closest(".center")).not.toBeNull();
    expect(sheet?.closest(".inspector")).toBeNull();
    expect(sheet?.querySelector(".ai-items .ref")?.textContent).toBe("src/app.ts");
    expect(host.querySelector(".graph.covered")).toBeNull();
    expect(calls.filter((call) => call.cmd === "ai_explain_changes")).toHaveLength(1);

    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await flush();

    expect(host.querySelector(".ai-sheet")).toBeNull();
    expect(host.querySelector(".inspector")).not.toBeNull();
  });

  it("is cancelled and closed by Escape while the request is running", async () => {
    const { host, calls } = await mountWorkspace((call) => (call.cmd === "ai_explain_changes" ? new Promise(() => undefined) : respond(call)), changed);

    host.querySelector<HTMLButtonElement>('.inspector button[aria-label="Explain the working-tree changes"]')?.click();
    await flush(60);
    expect(host.querySelector(".ai-sheet")?.getAttribute("aria-busy")).toBe("true");

    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await flush();

    expect(host.querySelector(".ai-sheet")).toBeNull();
    expect(calls.find((call) => call.cmd === "operation_cancel")?.args.id).toBe(calls.find((call) => call.cmd === "ai_explain_changes")?.args.id);
  });
});

describe("file operations in the center", () => {
  type Bridge = { actions: RepoActions };

  async function mountCapturing(respond: (call: Call) => unknown, initial: RepoSnapshot = snapshot) {
    const calls: Call[] = [];
    mockIPC(
      (cmd, args) => {
        const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
        calls.push(call);
        const custom = respond(call);
        if (custom !== undefined) return custom;
        if (cmd === "settings_load") return defaultSettings;
        if (cmd === "repo_aliases_list") return [];
        if (cmd === "session_load") return { tabs: ["/r"], active: 0, groups: [] };
        if (cmd === "launch_path") return "/nowhere";
        if (cmd === "repo_open") return snapshot;
        if (cmd === "repo_graph") return { rows: [], carried: [], total: 0 };
        if (cmd === "recents_list" || cmd === "activity_list" || cmd === "remotes_list" || cmd === "switch_stashes") return [];
        return null;
      },
      { shouldMockEvents: true },
    );
    let bridge: Bridge | undefined;
    const [visible, setVisible] = createSignal(true);
    const mounted = mountWithApp((app) => {
      const set = app.setBridge;
      app.setBridge = ((next: Bridge | undefined) => {
        bridge = next;
        return set(next as never);
      }) as typeof app.setBridge;
      return (
        <>
          <Show when={visible()}>
            <Workspace view={{ status: "ready", path: "/r", snapshot: initial, info }} geometry={geometry} />
          </Show>
          <Toasts onUndo={() => undefined} />
        </>
      );
    });
    dispose = mounted.dispose;
    await mounted.app.boot();
    await flush(60);
    const actions = () => {
      if (bridge === undefined) throw new Error("the workspace did not publish its actions");
      return bridge.actions;
    };
    return { ...mounted, calls, actions, setVisible };
  }

  it("retains the repository composer draft across a tab round trip", async () => {
    const initial: RepoSnapshot = { ...snapshot, files: [{ path: "a.txt", area: "staged", original_path: null, status: "added" }], counts: { ...counts, added: 1 } };
    const { host, setVisible } = await mountCapturing(({ cmd }) => cmd === "repo_open" ? initial : undefined, initial);
    const input = () => host.querySelector<HTMLInputElement>('input[aria-label="Summary"]');
    type(input(), "Draft for this repository");
    setVisible(false);
    await flush();
    setVisible(true);
    await flush(40);
    expect(input()?.value).toBe("Draft for this repository");
  });

  const editable = { text: "one\ntwo\n", eol: "\n", size: 8 };
  const editorOf = (host: ParentNode) => EditorView.findFromDOM(host.querySelector<HTMLElement>(".cm-editor") as HTMLElement) as EditorView;

  afterEach(() => forgetEditors(["/r"]));

  it("keeps the open file and its unsaved edits when the repository view mounts again", async () => {
    const { host, actions, setVisible } = await mountCapturing((call) => (call.cmd === "file_editable" ? editable : undefined));
    actions().editFile("a.txt");
    await flush(60);
    editorOf(host).dispatch({ changes: { from: 0, to: editorOf(host).state.doc.length, insert: "one\nTWO\n" } });
    await flush();

    setVisible(false);
    await flush(40);
    expect(host.querySelector('section[aria-label="Edit file"]')).toBeNull();
    setVisible(true);
    await flush(60);

    expect(host.querySelector('.center section[aria-label="Edit file"]')).not.toBeNull();
    expect(editorOf(host).state.doc.toString()).toBe("one\nTWO\n");
    expect(host.querySelector('section[aria-label="Edit file"] .chip[role="status"]')?.textContent?.trim()).toBe("Unsaved changes");
  });

  it("asks with the editor's discard copy before closing the repository tab over unsaved edits", async () => {
    const { host, actions, app } = await mountCapturing((call) => (call.cmd === "file_editable" ? editable : undefined));
    await app.openRepository("/r");
    const repoOpen = () => app.tabs().tabs.some((tab) => tab.kind === "repo" && tab.path === "/r");
    actions().editFile("a.txt");
    await flush(60);
    editorOf(host).dispatch({ changes: { from: 0, to: 0, insert: "zero\n" } });
    await flush();

    app.closeActiveTab();
    expect(repoOpen()).toBe(true);
    expect(app.closePrompt()?.title).toBe("Discard unsaved edits to a.txt?");
    app.cancelClose();
    expect(app.closePrompt()).toBeUndefined();
    expect(repoOpen()).toBe(true);

    app.closeActiveTab();
    app.confirmClose();
    await flush();

    expect(app.closePrompt()).toBeUndefined();
    expect(repoOpen()).toBe(false);
    expect(actions().files.editing()).toBeUndefined();
  });

  it("closes the repository tab without asking when the editor holds no unsaved edits", async () => {
    const { actions, app } = await mountCapturing((call) => (call.cmd === "file_editable" ? editable : undefined));
    await app.openRepository("/r");
    actions().editFile("a.txt");
    await flush(60);

    app.closeActiveTab();

    expect(app.closePrompt()).toBeUndefined();
    expect(app.tabs().tabs.some((tab) => tab.kind === "repo")).toBe(false);
  });

  it("opens the editor over the graph, saves with the line ending, refreshes, and closes back to the graph", async () => {
    const { host, calls, actions } = await mountCapturing((call) => (call.cmd === "file_editable" ? editable : undefined));

    actions().editFile("a.txt");
    await flush(60);

    expect(host.querySelector('.center section[aria-label="Edit file"]')).not.toBeNull();
    expect(host.querySelector(".center .graph")?.classList.contains("covered")).toBe(true);
    const editor = EditorView.findFromDOM(host.querySelector<HTMLElement>(".cm-editor") as HTMLElement) as EditorView;
    expect(editor.state.doc.toString()).toBe("one\ntwo\n");
    editor.dispatch({ changes: { from: 0, to: editor.state.doc.length, insert: "one\nTWO\n" } });
    await flush();
    const before = calls.filter((call) => call.cmd === "repo_open").length;
    buttonNamed(host, "Save")?.click();
    await flush(60);

    expect(calls.find((call) => call.cmd === "file_save")?.args).toEqual({ path: "/r", file: "a.txt", text: "one\nTWO\n", eol: "\n" });
    expect(calls.filter((call) => call.cmd === "repo_open").length).toBeGreaterThan(before);
    buttonNamed(host, "Close")?.click();
    await flush(40);

    expect(host.querySelector('section[aria-label="Edit file"]')).toBeNull();
    expect(host.querySelector(".center .graph")?.classList.contains("covered")).toBe(false);
  });

  it("shows a refused edit as a notice and opens no editor", async () => {
    const { host, actions } = await mountCapturing((call) => {
      if (call.cmd === "file_editable") throw { kind: "invalid_request", message: "Invalid request: big.txt is 2.0 MiB, over the 1 MiB limit of the editor", output: null };
      return undefined;
    });

    actions().editFile("big.txt");
    await flush(60);

    expect(host.querySelector('section[aria-label="Edit file"]')).toBeNull();
    expect(host.textContent).toContain("big.txt is 2.0 MiB, over the 1 MiB limit of the editor");
  });

  it("views a working-tree file in the existing file view", async () => {
    const { host, calls, actions } = await mountCapturing((call) => (call.cmd === "file_at_revision" ? { kind: "text", text: "one\n", eol: "\n", size: 4 } : undefined));

    actions().viewFile("a.txt");
    await flush(60);

    expect(host.querySelector('.center section[aria-label="File"]')).not.toBeNull();
    expect(calls.find((call) => call.cmd === "file_at_revision")?.args).toEqual({ path: "/r", file: "a.txt", rev: ":worktree" });
  });

  it("opens the create dialog, creates the path, and refuses an existing one with its reason", async () => {
    let exists = true;
    const { host, calls, actions } = await mountCapturing((call) => {
      if (call.cmd !== "file_create") return undefined;
      if (exists) throw { kind: "invalid_request", message: "Invalid request: a.txt already exists", output: null };
      return null;
    });

    actions().createFile();
    await flush();
    const path = host.querySelector<HTMLInputElement>('input[aria-label="Path"]');
    path!.value = "a.txt";
    path!.dispatchEvent(new InputEvent("input", { bubbles: true }));
    await flush();
    buttonNamed(host, "Create")?.click();
    await flush(40);
    expect(host.querySelector('[role="dialog"] [role="alert"]')?.textContent).toBe("Invalid request: a.txt already exists");

    exists = false;
    path!.value = "new/b.txt";
    path!.dispatchEvent(new InputEvent("input", { bubbles: true }));
    await flush();
    buttonNamed(host, "Create")?.click();
    await flush(40);

    expect(calls.filter((call) => call.cmd === "file_create").map((call) => call.args.file)).toEqual(["a.txt", "new/b.txt"]);
    expect(host.querySelector('[role="dialog"]')).toBeNull();
  });

  it("picks a file, confirms the deletion with a text-labelled danger button, and deletes it", async () => {
    const { host, calls, actions } = await mountCapturing((call) => (call.cmd === "worktree_files" ? ["a.txt", "b.txt"] : undefined));

    actions().deleteFile();
    await flush(40);
    expect(host.querySelector('[role="dialog"] h3')?.textContent).toBe("Delete file");
    const { choose } = await import("./testkit");
    await choose(host, "File", "b.txt");
    buttonNamed(host, "Continue")?.click();
    await flush(40);

    const confirm = host.querySelector('[role="alertdialog"]');
    expect(confirm?.querySelector("h3")?.textContent).toBe("Delete b.txt?");
    expect(calls.some((call) => call.cmd === "file_delete")).toBe(false);
    const danger = buttonNamed(confirm as HTMLElement, "Delete file");
    expect(danger?.classList.contains("danger")).toBe(true);
    danger?.click();
    await flush(40);

    expect(calls.find((call) => call.cmd === "file_delete")?.args).toEqual({ path: "/r", file: "b.txt" });
  });
});

describe("incoming markers (S74)", () => {
  it("marks the commits a fetch brought in on their graph rows, and drops a marker once its row is selected", async () => {
    const one = "1".repeat(40);
    const two = "2".repeat(40);
    const head = "a".repeat(40);
    const row = (sha: string, summary: string, parent: string | undefined): GraphRow => ({ sha, parents: parent === undefined ? [] : [parent], summary, body: "", author: null, time: 1_700_000_000, refs: [], kind: "commit", column: 0, edges: [] });
    const rows = [row(one, "Remote one", two), row(two, "Remote two", head), row(head, "Local", undefined)];
    const tracked = { ...snapshot, remotes: ["origin"], upstream: { name: "origin/main", ahead_behind: { ahead: 0, behind: 2 } } };
    const { host } = await mountWorkspace((call) => {
      if (call.cmd === "repo_graph") return { rows, carried: [], total: rows.length };
      if (call.cmd === "incoming_commits") return [one, two];
      return undefined;
    }, tracked);
    const marker = (index: number) => host.querySelector(`#graph-row-${index} .incoming-marker`);
    expect(marker(0)).toBeNull();

    [...host.querySelectorAll<HTMLButtonElement>(".chips button")].find((entry) => /Fetch now/.test(entry.getAttribute("aria-label") ?? ""))?.click();
    await flush(80);
    expect(marker(0)?.textContent).toBe("incoming");
    expect(marker(1)?.textContent).toBe("incoming");
    expect(marker(2)).toBeNull();

    host.querySelector<HTMLElement>("#graph-row-0 .msg")?.click();
    await flush(40);
    expect(marker(0)).toBeNull();
    expect(marker(1)?.textContent).toBe("incoming");
  });
});

describe("conflict prediction (S76)", () => {
  const base = "4d9e2f7".padEnd(40, "0");
  const diverged: RepoSnapshot = { ...snapshot, head: { kind: "branch", name: "feature", sha: "a".repeat(40) }, upstream: { name: "origin/feature", ahead_behind: { ahead: 1, behind: 1 } }, branches: ["feature", "main"], remote_branches: ["origin/feature"], remotes: ["origin"] };
  const graphRow: GraphRow = { sha: "a".repeat(40), parents: [], summary: "Local work", body: "", author: null, time: 1_700_000_000, refs: [{ kind: "local_branch", name: "feature", is_head: true }], kind: "commit", column: 0, edges: [] };
  const respond = (call: Call) => {
    if (call.cmd === "repo_graph") return { rows: [graphRow], carried: [], total: 1 };
    if (call.cmd === "merge_prediction") return { merge_base: base, conflicted_files: ["app/src/styles/app.css"] };
    if (call.cmd === "revision_file_diff") return { path: "app/src/styles/app.css", original_path: null, binary: false, old_size: null, new_size: null, hunks: [] };
    if (call.cmd === "integration_preview") return { incoming: { count: 1, commits: [] }, outgoing: { count: 1, commits: [] }, fast_forward: false };
    return undefined;
  };
  const popover = () => document.querySelector<HTMLElement>('[role="dialog"][aria-label="Predicted conflict"]') as HTMLElement;

  it("marks the checked-out branch's label and row, and its strip chip offers each file's diff and a confirmed rebase", async () => {
    const { host, calls } = await mountWorkspace(respond, diverged);

    await vi.waitFor(() => expect(host.querySelector("#graph-row-0 .label .conflict-mark svg")?.getAttribute("data-icon")).toBe("warning"));
    expect(calls.find((call) => call.cmd === "merge_prediction")?.args).toMatchObject({ path: "/r", ours: "feature", theirs: "origin/feature" });
    expect(host.querySelector("#graph-row-0 .label")?.getAttribute("title")).toContain("conflict with origin/feature");
    expect(host.querySelector("#graph-row-0")?.getAttribute("aria-label")).toContain("conflict");
    const branch = host.querySelector('[data-nav="branch:feature"]');
    expect(branch?.querySelector(".conflict-mark svg")?.getAttribute("data-icon")).toBe("warning");
    expect(branch?.querySelector(".conflict-mark")?.getAttribute("aria-label")).toBe("Conflicted");
    expect(branch?.getAttribute("aria-label")).toContain("conflict with origin/feature");

    const chip = host.querySelector<HTMLButtonElement>(".chips .conflict-chip");
    expect(chip?.querySelector(".st-conflicted svg")?.getAttribute("data-icon")).toBe("warning");
    expect(chip?.querySelector(".st-conflicted")?.getAttribute("aria-label")).toBe("Conflicted");
    expect(chip?.textContent).toContain("Conflicts with origin/feature · 1 file");
    chip?.click();
    await flush();
    expect(popover().textContent).toContain("4d9e2f7");
    expect(buttonNamed(popover(), "Compose pull request anyway")).toBeDefined();

    buttonNamed(popover(), "app/src/styles/app.css")?.click();
    await flush(40);
    expect(calls.find((call) => call.cmd === "revision_file_diff")?.args).toEqual({ path: "/r", base, head: "origin/feature", file: "app/src/styles/app.css" });

    chip?.click();
    await flush();
    buttonNamed(popover(), "Rebase feature onto origin/feature…")?.click();
    await flush(40);
    expect(document.querySelector('[role="alertdialog"]')).not.toBeNull();
    expect(calls.some((call) => call.cmd === "rebase")).toBe(false);
  });

  it("predicts nothing and marks nothing while the branch and its upstream have not diverged", async () => {
    const { host, calls } = await mountWorkspace(respond, { ...diverged, upstream: { name: "origin/feature", ahead_behind: { ahead: 1, behind: 0 } } });

    expect(calls.some((call) => call.cmd === "merge_prediction")).toBe(false);
    expect(host.querySelector(".conflict-mark, .conflict-chip")).toBeNull();
  });
});

describe("remote branch selection and deletion", () => {
  it("confirms the visible selection across remotes and retains a rejected branch", async () => {
    vi.stubGlobal("innerWidth", 1440);
    let current = {
      ...snapshot,
      remotes: ["origin", "upstream"],
      remote_branches: ["origin/a", "origin/folder/hidden", "origin/z", "upstream/a", "upstream/z"],
    };
    const deleted: string[] = [];
    const { host } = await mountWorkspace(({ cmd, args }) => {
      if (cmd === "repo_open") return current;
      if (cmd !== "delete_remote_branch") return undefined;
      const ref = `${args.remote}/${args.name}`;
      deleted.push(ref);
      if (ref === "upstream/a") throw { kind: "push_rejected", message: "protected branch", output: null };
      current = { ...current, remote_branches: current.remote_branches.filter((branch) => branch !== ref) };
      return null;
    }, current);
    const row = (id: string) => host.querySelector<HTMLElement>(`[data-nav="${id}"]`)!;
    const click = (id: string, modifiers: MouseEventInit = {}) =>
      row(id).dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, ...modifiers }));
    const rightClick = (id: string) =>
      row(id).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2 }));
    const selected = () => [...host.querySelectorAll('[data-nav][aria-pressed="true"]')].map((entry) => entry.getAttribute("data-nav"));
    const menuItem = (label: string) => [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')]
      .find((entry) => entry.textContent?.includes(label));

    click("folder:origin:folder");
    expect(row("remote:origin/folder/hidden")).toBeNull();
    click("remote:origin/a");
    click("remote:upstream/a", { shiftKey: true });
    expect(selected()).toEqual(["remote:origin/a", "remote:origin/z", "remote:upstream/a"]);
    click("remote:origin/z", { metaKey: true });
    click("remote:upstream/z", { ctrlKey: true });
    expect(selected()).toEqual(["remote:origin/a", "remote:upstream/a", "remote:upstream/z"]);
    click("remote:origin/a");
    expect(selected()).toEqual(["remote:origin/a"]);
    click("remote:upstream/a", { metaKey: true });

    rightClick("remote:origin/a");
    menuItem("Delete 2 remote branches")!.click();
    const dialog = host.querySelector('[role="alertdialog"]')!;
    expect([...dialog.querySelectorAll("li")].map((entry) => entry.textContent)).toEqual(["origin/a", "upstream/a"]);
    expect(deleted).toEqual([]);
    buttonNamed(dialog, "Cancel")!.click();
    expect(deleted).toEqual([]);
    expect(selected()).toEqual(["remote:origin/a", "remote:upstream/a"]);

    rightClick("remote:origin/a");
    menuItem("Delete 2 remote branches")!.click();
    buttonNamed(host, "Delete remote branches")!.click();

    await vi.waitFor(() => expect(host.querySelector(".toast-title")?.textContent).toContain("Deleted 1 of 2 remote branches"));
    expect(deleted).toEqual(["origin/a", "upstream/a"]);
    expect(selected()).toEqual(["remote:upstream/a"]);
    expect(row("remote:origin/a")).toBeNull();
    rightClick("remote:upstream/a");
    expect(menuItem("Delete upstream/a")).toBeDefined();
  });
});

describe("moving local tags from the commit graph", () => {
  it("offers one confirmation from visible and overflow tags, with commits as the only destinations", async () => {
    const from = "a".repeat(40);
    const to = "b".repeat(40);
    const stash = "c".repeat(40);
    const annotatedOid = "d".repeat(40);
    const ref = { name: "visible", kind: "tag", is_head: false, tag_oid: from } as const;
    const annotation = { ...ref, name: "overflow", tag_oid: annotatedOid };
    const row = (sha: string | null, kind: GraphRow["kind"], refs: GraphRow["refs"] = []): GraphRow => ({
      sha, kind, refs, parents: [], summary: kind, body: "", author: null, time: null, column: 0, edges: [],
    });
    const rows = [row(null, "changes"), row(from, "commit", [ref, annotation]), row(to, "merge"), row(stash, "stash")];
    let hit: Element | null = null;
    const previous = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => hit });

    try {
      const { host, calls } = await mountWorkspace(({ cmd }) => {
        if (cmd === "repo_graph") return { rows, carried: [], total: rows.length };
        if (cmd === "move_tag") return null;
        return undefined;
      });
      const moves = () => calls.filter(({ cmd }) => cmd === "move_tag");
      const dialog = () => host.querySelector('[role="alertdialog"]');
      const query = (selector: string) => host.querySelector<HTMLElement>(selector)!;
      const drag = (source: HTMLElement, destination: HTMLElement, hover?: () => void) => {
        hit = destination;
        source.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: 5 }));
        window.dispatchEvent(new PointerEvent("pointermove", { clientX: 50 }));
        hover?.();
        window.dispatchEvent(new PointerEvent("pointerup", { clientX: 50 }));
      };

      const label = '#graph-row-1 .refcell > .label.tag';
      await vi.waitFor(() => expect(query(label)).not.toBeNull());
      const visible = query(label);
      for (const target of ["#graph-row-0", "#graph-row-1", "#graph-row-3"]) {
        drag(visible, query(target));
        expect(dialog()).toBeNull();
      }
      expect(moves()).toEqual([]);

      const target = query("#graph-row-2");
      drag(visible, target, () => expect(target.classList.contains("drop-target")).toBe(true));
      expect(target.classList.contains("drop-target")).toBe(false);
      expect(dialog()?.textContent).toContain("Move tag visible?");
      expect(dialog()?.textContent).toContain(`From ${from}`);
      expect(dialog()?.textContent).toContain(`To ${to}`);
      await flush();
      buttonNamed(dialog()!, "Cancel")!.click();
      expect(dialog()).toBeNull();
      expect(moves()).toEqual([]);

      query("#graph-row-1 button.more").click();
      const overflow = query(".ref-overflow .label.tag");
      expect(overflow.textContent).toContain("overflow");
      drag(overflow, target);
      expect(host.querySelector(".ref-overflow")).toBeNull();
      expect(dialog()?.textContent).toContain("Move tag overflow?");
      expect(moves()).toEqual([]);
      await flush();
      buttonNamed(dialog()!, "Move tag")!.click();
      await vi.waitFor(() => expect(moves()).toEqual([
        { cmd: "move_tag", args: { path: "/r", name: "overflow", expectedOid: annotatedOid, from, to } },
      ]));
    } finally {
      if (previous === undefined) Reflect.deleteProperty(document, "elementFromPoint");
      else Object.defineProperty(document, "elementFromPoint", previous);
    }
  });
});

describe("moving a tag and re-tagging the remote", () => {
  it("force-pushes the moved tag to origin when the confirmation keeps its option on, and only moves it locally when turned off", async () => {
    const from = "a".repeat(40);
    const to = "b".repeat(40);
    const ref = { name: "v1", kind: "tag", is_head: false, tag_oid: from } as const;
    const row = (sha: string, refs: GraphRow["refs"] = []): GraphRow => ({
      sha, kind: "commit", refs, parents: [], summary: sha.slice(0, 1), body: "", author: null, time: null, column: 0, edges: [],
    });
    const rows = [row(from, [ref]), row(to)];
    let hit: Element | null = null;
    const previous = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => hit });
    try {
      const { host, calls } = await mountWorkspace(({ cmd }) => {
        if (cmd === "repo_graph") return { rows, carried: [], total: rows.length };
        if (cmd === "move_tag" || cmd === "force_push_tag") return null;
        return undefined;
      }, { ...snapshot, remotes: ["upstream", "origin"] });
      const tagCalls = () => calls.filter(({ cmd }) => cmd === "move_tag" || cmd === "force_push_tag").map(({ cmd, args }) => [cmd, args.remote ?? null]);
      const dialog = () => host.querySelector('[role="alertdialog"]');
      const moveTo = () => {
        const label = host.querySelector<HTMLElement>("#graph-row-0 .refcell > .label.tag")!;
        hit = host.querySelector("#graph-row-1");
        label.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: 5 }));
        window.dispatchEvent(new PointerEvent("pointermove", { clientX: 50 }));
        window.dispatchEvent(new PointerEvent("pointerup", { clientX: 50 }));
      };
      await vi.waitFor(() => expect(host.querySelector("#graph-row-0 .refcell > .label.tag")).not.toBeNull());

      moveTo();
      const option = dialog()!.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
      expect(option.closest("label")?.textContent).toContain("Also force-push v1 to origin");
      expect(option.checked).toBe(true);
      await flush();
      buttonNamed(dialog()!, "Move tag")!.click();
      await vi.waitFor(() => expect(tagCalls()).toEqual([["move_tag", null], ["force_push_tag", "origin"]]));

      moveTo();
      dialog()!.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click();
      await flush();
      buttonNamed(dialog()!, "Move tag")!.click();
      await vi.waitFor(() => expect(tagCalls()).toEqual([["move_tag", null], ["force_push_tag", "origin"], ["move_tag", null]]));
      await flush(40);
      expect(tagCalls()).toHaveLength(3);
    } finally {
      if (previous === undefined) Reflect.deleteProperty(document, "elementFromPoint");
      else Object.defineProperty(document, "elementFromPoint", previous);
    }
  });
});

describe("Force Push with Lease", () => {
  it.each([0, 2])("offers the action in the Push menu when %i ahead and one behind", async (ahead) => {
    const lease = { remote: "origin", branch: "main", remote_ref: "refs/heads/shared", expected_sha: "b".repeat(40), local_sha: "a".repeat(40) };
    const tracked: RepoSnapshot = {
      ...snapshot,
      remotes: ["origin"],
      upstream: { name: "origin/shared", ahead_behind: { ahead, behind: 1 } },
    };
    const { host, calls } = await mountWorkspace(({ cmd }) => {
      if (cmd === "push_plan") return { lease, upstream: "origin/shared", replaced: { count: 1, commits: [{ sha: lease.expected_sha, summary: "Remote-only change" }] } };
    }, tracked);
    const open = async () => {
      host.querySelector<HTMLButtonElement>('button[aria-label="Push menu"]')!.click();
      await flush();
      const items = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')];
      expect(items.some((item) => item.textContent?.includes("Push to…"))).toBe(true);
      items.find((item) => item.textContent?.includes("Force Push with Lease…"))!.click();
      await flush();
      return document.querySelector<HTMLElement>('[role="alertdialog"]')!;
    };
    const dialog = await open();
    expect(dialog.textContent).toContain("origin · refs/heads/shared");
    expect(dialog.textContent).toContain(lease.local_sha);
    expect(dialog.textContent).toContain(lease.expected_sha);
    expect(dialog.textContent).toContain("Remote-only change");
    expect(document.activeElement).toBe(buttonNamed(dialog, "Cancel"));
    buttonNamed(dialog, "Cancel")!.click();
    expect(calls.some(({ cmd }) => cmd === "push_force")).toBe(false);

    const confirmed = await open();
    buttonNamed(confirmed, "Force Push with Lease")!.click();
    await flush();
    expect(calls.filter(({ cmd }) => cmd === "push_force")).toMatchObject([{ args: { lease } }]);
    expect(calls.some(({ cmd }) => cmd === "push")).toBe(false);
  });

  it("opens Pull-to-update recovery on normal Push non-fast-forward rejection and routes Review force-push… to Force Push with Lease only when capability is verified", async () => {
    const localSha = "1".repeat(64);
    const expectedSha = "2".repeat(64);
    const lease = {
      remote: "origin",
      branch: "feature/topic",
      remote_ref: "refs/heads/feature/topic",
      expected_sha: expectedSha,
      local_sha: localSha,
    };
    const tracked: RepoSnapshot = {
      ...snapshot,
      head: { kind: "branch", name: "feature/topic", sha: localSha },
      remotes: ["origin"],
      upstream: { name: "origin/feature/topic", ahead_behind: { ahead: 1, behind: 1 } },
    };
    const { host, calls } = await mountWorkspace(({ cmd }) => {
      if (cmd === "push") throw { kind: "push_rejected", message: "The remote rejected the push", output: "! [rejected] feature/topic -> feature/topic (non-fast-forward)" };
      if (cmd === "fetch") return null;
      if (cmd === "push_plan") {
        return {
          lease,
          upstream: "origin/feature/topic",
          replaced: { count: 1, commits: [{ sha: expectedSha, summary: "Remote SHA-256 commit" }] },
          capability: "verified",
          protection: "unprotected",
        };
      }
      return undefined;
    }, tracked);

    host.querySelector<HTMLButtonElement>('button[aria-label="Push, 1 ahead"]')!.click();
    await vi.waitFor(() => {
      const dialog = document.querySelector<HTMLElement>('[role="alertdialog"]');
      expect(dialog?.textContent).toContain("Remote has newer commits");
    });

    const recovery = document.querySelector<HTMLElement>('[role="alertdialog"]')!;
    expect(document.activeElement).toBe(buttonNamed(recovery, "Pull to update"));
    expect(calls.some(({ cmd }) => cmd === "push_force")).toBe(false);

    buttonNamed(recovery, "Review force-push…")!.click();
    await flush();

    const forceDialog = document.querySelector<HTMLElement>('[role="alertdialog"]')!;
    expect(forceDialog.textContent).toContain("Force Push with Lease");
    expect(forceDialog.textContent).toContain(localSha);
    expect(forceDialog.textContent).toContain(expectedSha);
    expect(document.activeElement).toBe(buttonNamed(forceDialog, "Cancel"));
    expect(calls.some(({ cmd }) => cmd === "push_force")).toBe(false);
  });

  it("withholds Review force-push… in the rendered Workspace dialog when capability is unknown on SHA-256 or default-branch targets", async () => {
    const localSha = "1".repeat(64);
    const expectedSha = "2".repeat(64);
    const tracked: RepoSnapshot = {
      ...snapshot,
      head: { kind: "branch", name: "main", sha: localSha },
      remotes: ["origin"],
      upstream: { name: "origin/main", ahead_behind: { ahead: 1, behind: 1 } },
    };
    const { host, calls } = await mountWorkspace(({ cmd }) => {
      if (cmd === "push") throw { kind: "push_rejected", message: "The remote rejected the push", output: "! [rejected] main -> main (non-fast-forward)" };
      if (cmd === "fetch") return null;
      if (cmd === "push_plan") {
        return {
          lease: { remote: "origin", branch: "main", remote_ref: "refs/heads/main", expected_sha: expectedSha, local_sha: localSha },
          upstream: "origin/main",
          replaced: { count: 1, commits: [{ sha: expectedSha, summary: "Remote SHA-256 main commit" }] },
          capability: "unknown",
          protection: "default_branch",
        };
      }
      return undefined;
    }, tracked);

    host.querySelector<HTMLButtonElement>('button[aria-label="Push, 1 ahead"]')!.click();
    await vi.waitFor(() => {
      const dialog = document.querySelector<HTMLElement>('[role="alertdialog"]');
      expect(dialog?.textContent).toContain("Remote has newer commits");
    });

    const recovery = document.querySelector<HTMLElement>('[role="alertdialog"]')!;
    expect(buttonNamed(recovery, "Pull to update")).toBeDefined();
    expect(buttonNamed(recovery, "Cancel")).toBeDefined();
    expect(buttonNamed(recovery, "Review force-push…")).toBeUndefined();
    expect(document.activeElement).toBe(buttonNamed(recovery, "Pull to update"));
    expect(calls.some(({ cmd }) => cmd === "push_force")).toBe(false);
  });
});

describe("push-flow prompt cancellation", () => {
  const PULL_CMDS = new Set(["pull"]);
  const AUTOSTASH_CMDS = new Set([
    "pull_with_autostash",
    "stash_push",
    "stash_push_paths",
    "stash_apply",
    "stash_pop",
    "stash_drop",
    "drop_stashes",
    "stash_rename",
    "switch_stash_restore",
    "switch_stash_dismiss",
  ]);
  const PUSH_CMDS = new Set([
    "push",
    "push_to",
    "publish",
    "push_tag",
    "force_push_tag",
    "delete_remote_branch",
    "delete_remote_tag",
    "delete_tag_everywhere",
  ]);
  const FORCE_CMDS = new Set(["push_force"]);
  const RETRY_CMDS = new Set([
    "fetch",
    "push_plan",
    "operation_cancel",
    "operation_continue",
    "operation_skip",
    "operation_abort",
  ]);
  const READ_ONLY_BOOT_CMDS = new Set([
    "settings_load",
    "repo_aliases_list",
    "session_load",
    "launch_path",
    "repo_open",
    "repo_graph",
    "recents_list",
    "activity_list",
    "remotes_list",
    "switch_stashes",
    "platform_repo_match",
    "repo_ui_prefs_load",
    "app_ui_prefs_load",
    "external_tools_load",
    "profiles_list",
    "git_hosts_list",
    "jira_connections_list",
    "platform_connections_list",
    "hooks_list",
    "submodule_list",
    "worktree_list",
    "git_flow_config",
    "snapshots_list",
    "incoming_commits",
    "repo_settings_load",
    "ai_providers_list",
    "ai_feature_config_list",
    "ai_default_model",
    "ssh_keys_list",
    "menu_update",
    "merge_prediction",
    "external_tools_status",
    "optional_hooks",
    "repo_watch",
    "repo_unwatch",
    "lfs_status",
  ]);

  function countForbidden(slice: readonly Call[]) {
    let pull = 0;
    let autostash = 0;
    let push = 0;
    let force = 0;
    let retry = 0;
    let write = 0;
    for (const { cmd } of slice) {
      if (PULL_CMDS.has(cmd)) pull += 1;
      else if (AUTOSTASH_CMDS.has(cmd)) autostash += 1;
      else if (FORCE_CMDS.has(cmd)) force += 1;
      else if (PUSH_CMDS.has(cmd)) push += 1;
      else if (RETRY_CMDS.has(cmd)) retry += 1;
      else if (!READ_ONLY_BOOT_CMDS.has(cmd)) write += 1;
    }
    return { pull, autostash, push, force, retry, write, total: pull + autostash + push + force + retry + write };
  }

  type CancellationCase = {
    label: string;
    format: "SHA-1" | "SHA-256";
    prompt: "Remote has newer commits" | "Force Push with Lease";
    dismiss: "Cancel" | "Escape";
    branch: string;
    localSha: string;
    expectedSha: string;
    dirty: boolean;
    capability: "verified" | "unknown";
    protection: "default_branch" | "unprotected";
  };

  const cases: CancellationCase[] = [
    {
      label: "SHA-1 · Remote has newer commits · Cancel click",
      format: "SHA-1",
      prompt: "Remote has newer commits",
      dismiss: "Cancel",
      branch: "main",
      localSha: "a".repeat(40),
      expectedSha: "b".repeat(40),
      dirty: false,
      capability: "verified",
      protection: "default_branch",
    },
    {
      label: "SHA-1 · Remote has newer commits · Escape key",
      format: "SHA-1",
      prompt: "Remote has newer commits",
      dismiss: "Escape",
      branch: "main",
      localSha: "a".repeat(40),
      expectedSha: "b".repeat(40),
      dirty: false,
      capability: "verified",
      protection: "default_branch",
    },
    {
      label: "SHA-1 · Force Push with Lease · Cancel click",
      format: "SHA-1",
      prompt: "Force Push with Lease",
      dismiss: "Cancel",
      branch: "main",
      localSha: "a".repeat(40),
      expectedSha: "b".repeat(40),
      dirty: false,
      capability: "verified",
      protection: "default_branch",
    },
    {
      label: "SHA-1 · Force Push with Lease · Escape key",
      format: "SHA-1",
      prompt: "Force Push with Lease",
      dismiss: "Escape",
      branch: "main",
      localSha: "a".repeat(40),
      expectedSha: "b".repeat(40),
      dirty: false,
      capability: "verified",
      protection: "default_branch",
    },
    {
      label: "SHA-256 · Remote has newer commits (dirty, verified) · Cancel click",
      format: "SHA-256",
      prompt: "Remote has newer commits",
      dismiss: "Cancel",
      branch: "feature/sha256-cancel",
      localSha: "1".repeat(64),
      expectedSha: "2".repeat(64),
      dirty: true,
      capability: "verified",
      protection: "unprotected",
    },
    {
      label: "SHA-256 · Remote has newer commits (dirty, verified) · Escape key",
      format: "SHA-256",
      prompt: "Remote has newer commits",
      dismiss: "Escape",
      branch: "feature/sha256-cancel",
      localSha: "1".repeat(64),
      expectedSha: "2".repeat(64),
      dirty: true,
      capability: "verified",
      protection: "unprotected",
    },
    {
      label: "SHA-256 · Remote has newer commits (dirty, unknown capability) · Cancel click",
      format: "SHA-256",
      prompt: "Remote has newer commits",
      dismiss: "Cancel",
      branch: "main",
      localSha: "3".repeat(64),
      expectedSha: "4".repeat(64),
      dirty: true,
      capability: "unknown",
      protection: "default_branch",
    },
    {
      label: "SHA-256 · Remote has newer commits (dirty, unknown capability) · Escape key",
      format: "SHA-256",
      prompt: "Remote has newer commits",
      dismiss: "Escape",
      branch: "main",
      localSha: "3".repeat(64),
      expectedSha: "4".repeat(64),
      dirty: true,
      capability: "unknown",
      protection: "default_branch",
    },
    {
      label: "SHA-256 · Force Push with Lease · Cancel click",
      format: "SHA-256",
      prompt: "Force Push with Lease",
      dismiss: "Cancel",
      branch: "feature/sha256-cancel",
      localSha: "1".repeat(64),
      expectedSha: "2".repeat(64),
      dirty: true,
      capability: "verified",
      protection: "unprotected",
    },
    {
      label: "SHA-256 · Force Push with Lease · Escape key",
      format: "SHA-256",
      prompt: "Force Push with Lease",
      dismiss: "Escape",
      branch: "feature/sha256-cancel",
      localSha: "1".repeat(64),
      expectedSha: "2".repeat(64),
      dirty: true,
      capability: "verified",
      protection: "unprotected",
    },
  ];

  it.each(cases)("$label dismisses with zero subsequent pull, autostash, push, force, retry, or write calls", async (tc) => {
    const upstream = `origin/${tc.branch}`;
    const remoteRef = `refs/heads/${tc.branch}`;
    const shape: RepoSnapshot = {
      ...snapshot,
      head: { kind: "branch", name: tc.branch, sha: tc.localSha },
      remotes: ["origin"],
      upstream: { name: upstream, ahead_behind: { ahead: 1, behind: 1 } },
      counts: tc.dirty ? { ...counts, modified: 1 } : counts,
    };
    const plan = {
      lease: {
        remote: "origin",
        branch: tc.branch,
        remote_ref: remoteRef,
        expected_sha: tc.expectedSha,
        local_sha: tc.localSha,
      },
      upstream,
      replaced: { count: 1, commits: [{ sha: tc.expectedSha, summary: `Remote ${tc.format} commit` }] },
      capability: tc.capability,
      protection: tc.protection,
    };

    const calls: Call[] = [];
    const unexpectedCalls: Call[] = [];
    let promptOpen = false;
    let setupPushCalls = 0;
    let setupFetchCalls = 0;
    let setupPlanCalls = 0;

    mockIPC(
      (cmd, args) => {
        const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
        calls.push(call);

        if (promptOpen) {
          unexpectedCalls.push(call);
          throw new Error(`Forbidden or unexpected IPC call after prompt opened: ${cmd}`);
        }

        if (cmd === "push") {
          setupPushCalls += 1;
          if (setupPushCalls > 1) {
            unexpectedCalls.push(call);
            throw new Error(`Unexpected repeated push call #${setupPushCalls}`);
          }
          throw {
            kind: "push_rejected",
            message: "The remote rejected the push",
            output: `! [rejected] ${tc.branch} -> ${tc.branch} (non-fast-forward)`,
          };
        }
        if (cmd === "fetch") {
          setupFetchCalls += 1;
          if (setupFetchCalls > 1) {
            unexpectedCalls.push(call);
            throw new Error(`Unexpected repeated fetch call #${setupFetchCalls}`);
          }
          return null;
        }
        if (cmd === "push_plan") {
          setupPlanCalls += 1;
          if (setupPlanCalls > 1) {
            unexpectedCalls.push(call);
            throw new Error(`Unexpected repeated push_plan call #${setupPlanCalls}`);
          }
          return plan;
        }
        if (cmd === "settings_load") return defaultSettings;
        if (cmd === "repo_aliases_list") return [];
        if (cmd === "session_load") return { tabs: ["/r"], active: 0, groups: [] };
        if (cmd === "launch_path") return "/nowhere";
        if (cmd === "repo_open") return shape;
        if (cmd === "repo_graph") return { rows: [], carried: [], total: 0 };
        if (cmd === "recents_list" || cmd === "activity_list" || cmd === "remotes_list" || cmd === "switch_stashes") return [];
        if (cmd === "platform_repo_match") return null;
        if (READ_ONLY_BOOT_CMDS.has(cmd)) return null;

        unexpectedCalls.push(call);
        throw new Error(`Unexpected IPC command in strict fake IPC: ${cmd}`);
      },
      { shouldMockEvents: true },
    );

    const mounted = mountWithApp(() => (
      <>
        <Workspace view={{ status: "ready", path: "/r", snapshot: shape, info }} geometry={geometry} />
        <Toasts onUndo={() => undefined} />
      </>
    ));
    dispose = mounted.dispose;
    await mounted.app.boot();
    await flush(60);

    mounted.host.querySelector<HTMLButtonElement>('button[aria-label="Push, 1 ahead"]')!.click();
    await vi.waitFor(() => {
      const dialog = document.querySelector<HTMLElement>('[role="alertdialog"]');
      expect(dialog?.textContent).toContain("Remote has newer commits");
    });
    await flush(20);

    let activeDialog = document.querySelector<HTMLElement>('[role="alertdialog"]')!;
    if (tc.prompt === "Force Push with Lease") {
      buttonNamed(activeDialog, "Review force-push…")!.click();
      await vi.waitFor(() => {
        const dialog = document.querySelector<HTMLElement>('[role="alertdialog"]');
        expect(dialog?.textContent).toContain("Force Push with Lease");
      });
      await flush(20);
      activeDialog = document.querySelector<HTMLElement>('[role="alertdialog"]')!;
      expect(activeDialog.textContent).toContain(tc.localSha);
      expect(activeDialog.textContent).toContain(tc.expectedSha);
      expect(document.activeElement).toBe(buttonNamed(activeDialog, "Cancel"));
    } else {
      expect(document.activeElement).toBe(buttonNamed(activeDialog, "Pull to update"));
    }

    const callsAtOpen = calls.length;
    promptOpen = true;

    if (tc.dismiss === "Cancel") {
      buttonNamed(activeDialog, "Cancel")!.click();
    } else {
      expect(activeDialog.contains(document.activeElement)).toBe(true);
      const escape = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
      document.activeElement!.dispatchEvent(escape);
      expect(escape.defaultPrevented).toBe(true);
    }

    await flush(60);

    expect(document.querySelector('[role="alertdialog"]')).toBeNull();
    const callsAfterOpen = calls.slice(callsAtOpen);
    expect(unexpectedCalls).toEqual([]);
    expect(countForbidden(callsAfterOpen)).toEqual({
      pull: 0,
      autostash: 0,
      push: 0,
      force: 0,
      retry: 0,
      write: 0,
      total: 0,
    });
    expect(callsAfterOpen).toEqual([]);
    expect(setupPushCalls).toBe(1);
    expect(setupFetchCalls).toBe(1);
    expect(setupPlanCalls).toBe(1);
  });
});

describe("repository navigation", () => {
  it("keeps palette access above history and repository status and shortcuts together below it", async () => {
    const { host, app } = await mountWorkspace();
    expect(host.querySelector(".tabbar .tabbar-search")).not.toBeNull();
    expect(host.querySelector(".main > .commandbar")).not.toBeNull();
    expect(host.querySelector(".main + footer .chips")).not.toBeNull();
    host.querySelector<HTMLButtonElement>('footer button[aria-label="Keyboard shortcuts"]')!.click();
    expect(app.shortcutsOpen()).toBe(true);
  });

  it("restores Changes list scroll, keyboard focus and selection after inspecting a commit", async () => {
    vi.stubGlobal("innerWidth", 1440);
    const sha = "a".repeat(40);
    const row: GraphRow = { sha, parents: [], kind: "commit", author: null, refs: [], edges: [], summary: "Initial", body: "", time: 1000, column: 0 };
    const { host } = await mountWorkspace(({ cmd }) => cmd === "repo_graph" ? { rows: [row], carried: [], total: 1 } : undefined,
      { ...snapshot, files: [{ path: "a.txt", area: "staged", status: "added", original_path: null }] });
    const list = () => host.querySelector<HTMLElement>(".changes .ilist")!;
    const file = () => list().querySelector<HTMLElement>("[data-row]")!;
    file().focus();
    file().dispatchEvent(new MouseEvent("click", { bubbles: true, metaKey: true }));
    list().scrollTop = 48;
    host.querySelector<HTMLElement>("[data-tag-drop-sha]")!.click();
    await flush();
    expect(host.querySelector(".commit-inspector")).not.toBeNull();
    host.querySelector<HTMLButtonElement>('.workspace-link[aria-label="Changes"]')!.click();
    await flush();
    expect(list().scrollTop).toBe(48);
    expect(file().getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(file());
  });

  it("opens scoped contributors, keeps distinct same-name signatures and returns to history", async () => {
    vi.stubGlobal("innerWidth", 1440);
    const rows: GraphRow[] = ["one@local", "two@local"].map((email, i) => ({
      sha: (i ? "b" : "a").repeat(40), author: { name: "Jo", email, initials: "J" }, parents: [],
      summary: `Work ${i}`, body: "", kind: "commit", column: 0, edges: [], refs: [], time: 1000 + i * 86400,
    }));
    const { host } = await mountWorkspace(({ cmd }) => cmd === "repo_graph" ? { rows, carried: [], total: 2 } : undefined);
    const nav = host.querySelector('nav[aria-label="Workspace"]')!;
    expect(nav).not.toBeNull();
    buttonNamed(host.querySelector('nav[aria-label="Repository overview"]')!, "Contributors")!.click();
    await flush(20);
    const people = host.querySelector('.center [aria-label="Contributors"]')!;
    expect(people.textContent).toContain("2 contributors");
    expect(people.textContent).toContain("one@local");
    expect(people.textContent).toContain("two@local");
    await choose(people, "Commit day (UTC)", "1970-01-02");
    expect(people.textContent).not.toContain("one@local");
    expect(people.textContent).toContain("two@local");
    expect(people.textContent).toContain("1 contributor");
    buttonNamed(nav, "History")!.click();
    expect(host.contains(people)).toBe(false);
    expect(host.querySelector('.graph.covered')).toBeNull();
  });

  it("omits Inspect & edit shortcuts from the sidebar while keeping Contributors, Repository, and deduplicated Changes counts", async () => {
    vi.stubGlobal("innerWidth", 1440);
    const { host, calls } = await mountWorkspace(undefined, { ...snapshot, files: [
      { path: "src/a.ts", area: "staged", status: "modified", original_path: null },
      { path: "src/a.ts", area: "unstaged", status: "modified", original_path: null },
    ] });
    const sidebar = host.querySelector(".sidebar")!;
    const nav = host.querySelector('nav[aria-label="Workspace"]')!;
    expect(nav).not.toBeNull();
    expect(nav.querySelector('button[aria-label="Changes"]')!.textContent).toContain("1");
    expect(buttonNamed(sidebar, "Contributors")).toBeDefined();
    expect([...sidebar.querySelectorAll("h3")].map((heading) => heading.textContent?.trim())).toEqual(["Repository"]);
    for (const title of ["File history", "Blame", "Merge tool", "Recompose", "Squash", "Interactive rebase"]) {
      expect(buttonNamed(sidebar, title)).toBeUndefined();
    }
    expect(calls.some(({ cmd }) => cmd.includes("recompose") || cmd.includes("blame"))).toBe(false);
  });
});
