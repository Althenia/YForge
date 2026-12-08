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
import { buttonNamed, flush, mountWithApp, stubLayout } from "./testkit";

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

  async function mountCapturing(respond: (call: Call) => unknown) {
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
            <Workspace view={{ status: "ready", path: "/r", snapshot, info }} geometry={geometry} />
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
    expect(host.querySelector("h3")?.textContent).toBe("Delete file");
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
});
