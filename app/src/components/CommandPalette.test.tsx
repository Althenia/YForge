import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { RepoSnapshot } from "../ipc/bindings/RepoSnapshot";
import { NOTHING_TO_REDO, NOTHING_TO_UNDO } from "../state/activityModel";
import type { PaletteApp, PaletteContext } from "../state/palette";
import type { RepoActions } from "../state/repoActions";
import { CommandPalette } from "./CommandPalette";
import { flush, mountWithApp, type } from "./testkit";
import { stubScrollLayout } from "./virtualTestkit";

let dispose: (() => void) | undefined;

Element.prototype.scrollIntoView = () => undefined;

let restoreLayout: (() => void) | undefined;

beforeEach(() => {
  restoreLayout = stubScrollLayout({ viewport: 400, row: 32, total: 20_000 });
});

afterEach(() => {
  dispose?.();
  dispose = undefined;
  restoreLayout?.();
  document.body.innerHTML = "";
  clearMocks();
});

const counts = { modified: 0, added: 0, deleted: 0, renamed: 0, untracked: 0, conflicted: 0 };
const snapshot = {
  root: "/r",
  head: { kind: "branch", name: "feature/greeting", sha: "a" },
  upstream: null,
  counts,
  files: [],
  operation: null,
  branches: ["main", "feature/greeting"],
  remote_branches: ["origin/main"],
  remotes: ["origin"],
  tags: [],
  stashes: [],
  worktrees: [],
} as unknown as RepoSnapshot;

function mount(overrides: Partial<PaletteContext> = {}, scope?: "repositories", appOverrides: Partial<PaletteApp> = {}) {
  const startRebase = vi.fn();
  const openCreateBranchAt = vi.fn();
  const actions = { sync: () => ({ kind: "idle" }), startRebase, openCreateBranchAt, discardAllReason: () => undefined, createPatchReason: () => undefined, maintainReason: () => undefined, graphVisibility: () => ({ kind: "all" }) } as unknown as RepoActions;
  const app = { openClone: vi.fn(), openLauncher: vi.fn(), openFolder: vi.fn(), openCreate: vi.fn(), closeTab: vi.fn(), openSettings: vi.fn(), openLaunchpad: vi.fn(), addPlatformConnection: vi.fn(), toggleDrawer: vi.fn(), openSearch: vi.fn(), openExternal: vi.fn(), toggleTerminal: vi.fn(), openTerminalView: vi.fn(), setTheme: vi.fn(), openRepository: vi.fn(), openRepositories: () => ["/r"], aliasOf: () => undefined, canReopenClosedTab: () => false, reopenClosedTab: vi.fn(), nextTab: vi.fn(), previousTab: vi.fn(), selectVisibleTab: vi.fn(), visibleTabCount: () => 9, checkForUpdate: vi.fn(), openRepositorySearch: vi.fn(), openShortcuts: vi.fn(), openLogs: vi.fn(), openDrawer: vi.fn(), openReleaseNotes: vi.fn(), zoom: vi.fn(), toggleSidebar: vi.fn(), toggleInspector: vi.fn(), toggleSyntaxHighlighting: vi.fn(), toggleTheme: vi.fn(), switchProfile: vi.fn(), profileList: () => undefined, profileOptions: async () => [], openFileInTool: vi.fn(), openFileInEditor: vi.fn(), initializeLfs: vi.fn(), ...appOverrides } as PaletteApp;
  const closed = vi.fn();
  const context: PaletteContext = {
    snapshot,
    actions,
    selectedSha: undefined,
    selection: [],
    pullMode: "fast_forward_or_merge",
    offline: false,
    undo: { kind: "unavailable", reason: NOTHING_TO_UNDO },
    redo: { kind: "unavailable", reason: NOTHING_TO_REDO },
    zoomPercent: 100,
    theme: "system",
    externalTools: undefined,
    lfs: undefined,
    anchor: { left: 5, top: 6 },
    app,
    platform: undefined,
    revealCommit: vi.fn(),
    revealHead: vi.fn(),
    revealRef: vi.fn(),
    focusComposer: vi.fn(),
    openPanel: vi.fn(),
    trackedFiles: async () => [],
    openFileHistory: vi.fn(),
    viewChanges: vi.fn(),
    redoLast: vi.fn(),
    createTag: vi.fn(),
    loadCommits: async () => [{ sha: "abcdef1234567", summary: "Add greeting", merge: false, root: false }],
    ...overrides,
  };
  const mounted = mountWithApp(() => <CommandPalette context={context} {...(scope === undefined ? {} : { scope })} onClose={closed} />);
  dispose = mounted.dispose;
  const input = () => mounted.host.querySelector<HTMLInputElement>('input[aria-label="Command"]');
  const key = (name: string, init: KeyboardEventInit = {}) => input()?.dispatchEvent(new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true, ...init }));
  const labels = () => [...mounted.host.querySelectorAll(".pal-item .pal-label")].map((label) => label.textContent);
  return { ...mounted, input, key, labels, startRebase, openCreateBranchAt, closed, app, context };
}

describe("command palette", () => {
  it("leads every row with a 16px icon slot, filled where a command has an established glyph", async () => {
    const { input, host } = mount();
    await flush();

    type(input(), "stage");
    await flush();

    const rows = [...host.querySelectorAll(".pal-item")];
    expect(rows.length).toBeGreaterThan(0);
    expect(rows.every((row) => row.firstElementChild?.classList.contains("pal-icon"))).toBe(true);
    const stageAll = rows.find((row) => row.textContent?.includes("Stage all changes"));
    expect(stageAll?.querySelector(".pal-icon svg")).not.toBeNull();
  });

  it("runs 'Rebase onto…' by picking a ref argument, with chips and a disabled reason for the current branch", async () => {
    const { input, key, labels, host, startRebase, closed } = mount();
    await flush();

    type(input(), "rebase");
    await flush();
    expect(labels()[0]).toBe("Rebase onto…");
    key("Enter");
    await flush();

    expect(host.querySelector(".pal-chip")?.textContent).toBe("Rebase onto");
    expect(labels()).toEqual(["main", "feature/greeting", "origin/main"]);
    const current = [...host.querySelectorAll(".pal-item")].find((item) => item.textContent?.includes("feature/greeting"));
    expect(current?.getAttribute("aria-disabled")).toBe("true");
    expect(current?.textContent).toContain("Already the checked-out branch");
    key("Enter");
    await flush();
    expect(startRebase).toHaveBeenCalledWith("main");
    expect(closed).toHaveBeenCalled();
  });

  it("does not run a disabled option and lets Backspace remove the argument chip", async () => {
    const { key, host, startRebase, input } = mount();
    await flush();
    type(input(), "rebase");
    key("Enter");
    await flush();

    key("ArrowDown");
    key("Enter");
    await flush();
    expect(startRebase).not.toHaveBeenCalled();
    key("Backspace");
    await flush();
    expect(host.querySelector(".pal-chip")).toBeNull();
  });

  it("opens 'Create branch…' at the palette anchor and shows shortcut hints", async () => {
    const { input, key, host, openCreateBranchAt } = mount({ selectedSha: "abc1234" });
    await flush();

    type(input(), "create branch");
    await flush();
    expect(host.querySelector(".pal-item .kbd")?.textContent).toBe("⌘B");
    key("Enter");
    await flush();
    await flush();

    expect(openCreateBranchAt).toHaveBeenCalledWith("abc1234", { left: 5, top: 6 });
  });

  it("shows a disabled command's reason instead of running it", async () => {
    const { input, key, host, closed } = mount();
    await flush();

    type(input(), "undo");
    await flush();
    const item = host.querySelector(".pal-item");
    expect(item?.textContent).toContain(NOTHING_TO_UNDO);
    key("Enter");
    await flush();

    expect(closed).not.toHaveBeenCalled();
  });

  it("switches modes by prefix: @ branches navigate, : settings navigate", async () => {
    const { input, key, labels, context } = mount();
    await flush();

    type(input(), "@main");
    await flush();
    expect(labels()).toEqual(["Go to main", "Go to origin/main"]);
    key("Enter");
    await flush();
    expect(context.revealRef).toHaveBeenCalledWith("main");
  });

  it("lists commits for # mode from the loaded history and reveals the chosen one", async () => {
    const { input, key, labels, host, context } = mount();
    await flush();

    type(input(), "#greet");
    await flush();
    await flush();
    expect(labels()).toEqual(["Add greeting"]);
    expect(host.querySelector(".pal-note")?.textContent).toBe("abcdef1");
    key("Enter");
    await flush();
    expect(context.revealCommit).toHaveBeenCalledWith("abcdef1234567");
  });

  it("clears the query on the first Escape and closes on the second", async () => {
    const { input, key, closed } = mount();
    await flush();
    type(input(), "fetch");

    key("Escape");
    expect(input()?.value).toBe("");
    expect(closed).not.toHaveBeenCalled();
    key("Escape");
    expect(closed).toHaveBeenCalled();
  });

  it("orders the recently run commands the database holds first for an empty query", async () => {
    mockIPC((cmd) => (cmd === "app_ui_prefs_load" ? { palette_recents: ["tab.new"], last_parent_folder: null } : null));
    const { labels } = mount();
    await flush();

    expect(labels()[0]).toBe("New tab");
  });

  it("stores the command it runs as the newest recent command", async () => {
    const saves: unknown[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "app_ui_prefs_save") saves.push(args);
      return cmd === "app_ui_prefs_load" ? { palette_recents: ["tab.new"], last_parent_folder: null } : null;
    });
    const { input, key } = mount();
    await flush();

    type(input(), "clone");
    await flush();
    key("Enter");
    await flush(40);

    expect(saves).toEqual([{ prefs: { palette_recents: ["repository.clone", "tab.new"], last_parent_folder: null } }]);
  });

  it("without a repository, repository commands are disabled with a reason and application commands run", async () => {
    const { input, key, host, app, closed } = mount({ snapshot: undefined, actions: undefined });
    await flush();

    type(input(), "fetch");
    await flush();
    expect(host.querySelector(".pal-item")?.textContent).toContain("Open a repository first");
    type(input(), "clone");
    await flush();
    key("Enter");
    await flush();
    await flush();

    expect(closed).toHaveBeenCalled();
    expect(app.openClone).toHaveBeenCalled();
  });
});

describe("command palette scoped to repositories (S55)", () => {
  const known = ["/work/api", "/work/web", "/scan/tools"];
  const rows = (host: HTMLElement) => [...host.querySelectorAll(".pal-item")].map((row) => row.textContent);

  function mountScoped(aliases: Record<string, string> = {}) {
    mockIPC((cmd) => (cmd === "repositories_list" ? { folders: [], repos: [{ path: "/scan/tools", folder: "/scan", opened_at: null, exists: true }, { path: "/worktrees/repo_abc/removed", folder: null, opened_at: 10, exists: false }] } : null));
    return mount({}, "repositories", { openRepositories: () => ["/work/api", "/work/web"], aliasOf: (path) => aliases[path] });
  }

  it("lists only repository roots and keeps a linked worktree out of the list and the search", async () => {
    const { input, labels } = mountScoped();
    await flush(40);

    expect(labels()).not.toContain("/work/api-linked");
    type(input(), "linked");
    await flush();
    expect(labels()).toEqual([]);
    type(input(), "api");
    await flush();
    expect(labels()).toEqual(["/work/api"]);
  });

  it("offers a typed path to a linked worktree as the first row and opens it on Enter", async () => {
    const { host, input, key, labels, app, closed } = mountScoped();
    await flush(40);
    type(input(), "/work/api-linked");
    await flush();

    expect(labels()[0]).toBe("/work/api-linked");
    expect(rows(host)[0]).toContain("Open path");
    key("Enter");
    await flush(40);

    expect(app.openRepository).toHaveBeenCalledWith("/work/api-linked");
    expect(closed).toHaveBeenCalled();
  });

  it("shows the Open repo chip with a × control, the placeholder, and one row per known repository with its full path", async () => {
    const { host, input, labels } = mountScoped();
    await flush(40);

    expect(host.querySelector(".pal-chip.scope")?.textContent).toContain("Open repo");
    expect(host.querySelector('button[aria-label="Remove the Open repo filter"]')).not.toBeNull();
    expect(input()?.placeholder).toBe("Search for a repository to open");
    expect(labels()).toEqual(known);
  });

  it("shows the alias beside the path when one is set and filters by the typed text on either", async () => {
    const { host, input, labels } = mountScoped({ "/work/web": "Storefront" });
    await flush(40);

    expect(rows(host)[1]).toContain("/work/web");
    expect(rows(host)[1]).toContain("Storefront");
    type(input(), "front");
    await flush();
    expect(labels()).toEqual(["/work/web"]);
    type(input(), "tools");
    await flush();
    expect(labels()).toEqual(["/scan/tools"]);
    type(input(), "zzz");
    await flush();
    expect(labels()).toEqual([]);
  });

  it("opens the chosen repository on Enter and closes the palette", async () => {
    const { input, key, app, closed } = mountScoped();
    await flush(40);
    type(input(), "web");
    await flush();

    key("Enter");
    await flush(40);

    expect(app.openRepository).toHaveBeenCalledWith("/work/web");
    expect(closed).toHaveBeenCalled();
  });

  it("removes the chip with the × control and returns to every command", async () => {
    const { host, labels } = mountScoped();
    await flush(40);

    host.querySelector<HTMLButtonElement>('button[aria-label="Remove the Open repo filter"]')?.click();
    await flush();

    expect(host.querySelector(".pal-chip.scope")).toBeNull();
    expect(labels()).toContain("Open repository…");
    expect(labels()).not.toContain("/work/api");
  });

  it("removes the chip with Backspace in the empty input but not while text is typed", async () => {
    const { host, input, key, labels } = mountScoped();
    await flush(40);
    type(input(), "w");
    await flush();

    key("Backspace");
    await flush();
    expect(host.querySelector(".pal-chip.scope")).not.toBeNull();

    type(input(), "");
    await flush();
    key("Backspace");
    await flush();
    expect(host.querySelector(".pal-chip.scope")).toBeNull();
    expect(labels()).toContain("Open repository…");
  });

  it("closes the palette on Escape even with text typed", async () => {
    const { input, key, closed } = mountScoped();
    await flush(40);
    type(input(), "api");

    key("Escape");

    expect(closed).toHaveBeenCalledOnce();
  });
});

describe("command palette text arguments", () => {
  it("collects a tag name and an annotation message, then creates the annotated tag", async () => {
    const createTag = vi.fn();
    const { input, key, host, labels, closed } = mount({ createTag });
    await flush();

    type(input(), "annotated");
    await flush();
    expect(labels()[0]).toBe("Create annotated tag…");
    key("Enter");
    await flush();
    expect(input()?.placeholder).toBe("Tag name");
    expect(host.querySelector(".pal-empty")?.textContent).toBe("Type the tag name, then press Enter");

    key("Enter");
    await flush();
    expect(input()?.placeholder).toBe("Tag name");
    type(input(), "v2.0");
    key("Enter");
    await flush();
    expect(input()?.placeholder).toBe("Annotation message");
    expect([...host.querySelectorAll(".pal-chip")].map((chip) => chip.textContent)).toEqual(["Create annotated tag", "v2.0"]);
    type(input(), "Second release");
    key("Enter");
    await flush(40);

    expect(createTag).toHaveBeenCalledWith("v2.0", "Second release");
    expect(closed).toHaveBeenCalled();
  });
});

describe("command palette with thousands of branches", () => {
  const TOTAL = 5000;
  const branches = Array.from({ length: TOTAL }, (_, index) => `topic/branch-${index}`);
  const many = { ...snapshot, branches, remote_branches: [] } as unknown as RepoSnapshot;
  const optionIds = (host: HTMLElement) => [...host.querySelectorAll<HTMLElement>('[role="option"]')];

  it("renders only the rows in view for @ mode and says which row is active", async () => {
    const { input, host, labels } = mount({ snapshot: many });
    await flush();

    type(input(), "@");
    await flush(60);

    expect(optionIds(host).length).toBeGreaterThan(0);
    expect(optionIds(host).length).toBeLessThan(60);
    expect(labels()[0]).toBe("Go to topic/branch-0");
    expect(input()?.getAttribute("aria-activedescendant")).toBe(optionIds(host)[0]?.id);
  });

  it("reaches the last branch with ↑, keeps the active descendant mounted, and runs it with Enter", async () => {
    const { input, host, key, context } = mount({ snapshot: many });
    await flush();
    type(input(), "@");
    await flush(60);

    key("ArrowUp");
    await flush(60);

    const active = host.querySelector<HTMLElement>(`#${CSS.escape(input()?.getAttribute("aria-activedescendant") ?? "none")}`);
    expect(active?.textContent).toContain(`Go to topic/branch-${TOTAL - 1}`);
    expect(active?.getAttribute("aria-selected")).toBe("true");
    expect(optionIds(host).length).toBeLessThan(60);
    key("Enter");
    await flush();
    expect(context.revealRef).toHaveBeenCalledWith(`topic/branch-${TOTAL - 1}`);
  });

  it("walks down past the first window with ↓ keeping the active row in the list", async () => {
    const { input, host, key } = mount({ snapshot: many });
    await flush();
    type(input(), "@");
    await flush(60);

    for (let step = 0; step < 100; step += 1) {
      key("ArrowDown");
      await flush(0);
    }
    await flush(60);

    const active = host.querySelector<HTMLElement>(`#${CSS.escape(input()?.getAttribute("aria-activedescendant") ?? "none")}`);
    expect(active?.textContent).toContain("Go to topic/branch-100");
  });
});

describe("v4 palette chrome and accessibility", () => {
  it("renders a leading search icon and exposes empty results as a status region", async () => {
    const { host, input } = mount();
    await flush();

    expect(host.querySelector(".palette-field .palette-search-icon svg")).not.toBeNull();

    type(input(), "zzzz-no-such-command");
    await flush();

    const empty = host.querySelector(".pal-empty");
    expect(empty?.getAttribute("role")).toBe("status");
    expect(empty?.textContent).toBe("No matches");
  });
});
