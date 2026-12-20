import { clearMocks } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChangeCounts } from "../ipc/bindings/ChangeCounts";
import type { RepoSnapshot } from "../ipc/bindings/RepoSnapshot";
import { NOTHING_TO_REDO, type RedoState, type UndoState } from "../state/activityModel";
import type { RepoActions } from "../state/repoActions";
import type { SyncState } from "../state/syncModel";
import { CommandBar } from "./CommandBar";
import { flush, mountWithApp } from "./testkit";

let dispose: (() => void) | undefined;

afterEach(async () => {
  dispose?.();
  dispose = undefined;
  await flush();
  document.body.innerHTML = "";
  clearMocks();
  Object.defineProperty(window, "innerWidth", { value: 1024, configurable: true });
});

const snapshot = (head: RepoSnapshot["head"]): RepoSnapshot =>
  ({ root: "/work/repo", head, upstream: null, remotes: ["origin"], worktrees: [{ path: "/work/repo", current: true }] }) as unknown as RepoSnapshot;

function mount(head: RepoSnapshot["head"]) {
  const calls: unknown[][] = [];
  const actions = { sync: () => ({ kind: "idle" }), openBranchPicker: (...args: unknown[]) => calls.push(args) } as unknown as RepoActions;
  const mounted = mountWithApp(() => (
    <CommandBar snapshot={snapshot(head)} actions={actions} undo={{ kind: "unavailable", reason: "" }} redo={{ kind: "unavailable", reason: NOTHING_TO_REDO }} onUndo={() => undefined} onRedo={() => undefined} onSearch={() => undefined} />
  ));
  dispose = mounted.dispose;
  return { ...mounted, calls };
}

describe("command bar breadcrumb", () => {
  it("opens the branch menu from the branch in the breadcrumb", () => {
    const { host, calls } = mount({ kind: "branch", name: "feature/x", sha: "a" });

    const crumb = host.querySelector<HTMLButtonElement>('button[aria-label="Branch menu: feature/x"]');
    crumb?.click();

    expect(crumb?.getAttribute("aria-haspopup")).toBe("menu");
    expect(calls).toHaveLength(1);
  });

  it("reads repository › branch in the main worktree, with no worktree segment (S79)", () => {
    const { host } = mount({ kind: "branch", name: "main", sha: "a" });

    expect(host.querySelector(".crumb")?.textContent?.replace(/\s+/g, "")).toBe("repo›main");
    expect(host.querySelector(".crumb-worktree")).toBeNull();
    expect(host.querySelector(".crumb")?.textContent).not.toContain("main worktree");
  });

  it("names a linked worktree by its glyph and folder, with its full path as the tooltip (S79)", () => {
    const linked = { ...snapshot({ kind: "branch", name: "feature/reasoning-budget", sha: "a" }), worktrees: [{ path: "/work/repo", current: false }, { path: "/work/.worktrees/reasoning-budget", current: true }] } as unknown as RepoSnapshot;
    const mounted = mountWithApp(() => (
      <CommandBar snapshot={linked} actions={{ sync: () => ({ kind: "idle" }) } as unknown as RepoActions} undo={{ kind: "unavailable", reason: "" }} redo={{ kind: "unavailable", reason: NOTHING_TO_REDO }} onUndo={() => undefined} onRedo={() => undefined} onSearch={() => undefined} />
    ));
    dispose = mounted.dispose;
    const worktree = mounted.host.querySelector(".crumb-worktree");

    expect(worktree?.textContent?.trim()).toBe("reasoning-budget");
    expect(worktree?.getAttribute("data-tip")).toBe("/work/.worktrees/reasoning-budget");
    expect(worktree?.querySelector("svg.icon")).not.toBeNull();
    expect(mounted.host.querySelector(".crumb")?.textContent?.replace(/\s+/g, "")).toBe("repo›reasoning-budget›feature/reasoning-budget");
  });

  it("has no branch menu before the first commit", () => {
    const { host } = mount({ kind: "unborn", branch: "main" });

    expect(host.querySelector<HTMLButtonElement>('button[aria-label="Branch menu: main"]')?.disabled).toBe(true);
  });
});

const clean: ChangeCounts = { modified: 0, added: 0, deleted: 0, renamed: 0, untracked: 0, conflicted: 0 };

const tracked = (overrides: Partial<RepoSnapshot> = {}): RepoSnapshot =>
  ({
    root: "/work/repo",
    head: { kind: "branch", name: "main", sha: "a" },
    upstream: { name: "origin/main", ahead_behind: { ahead: 1, behind: 0 } },
    remotes: ["origin"],
    counts: clean,
    operation: null,
    worktrees: [{ path: "/work/repo", current: true }],
    ...overrides,
  }) as unknown as RepoSnapshot;

function mountActions(shape: RepoSnapshot, sync: SyncState = { kind: "idle" }, width = 1600) {
  Object.defineProperty(window, "innerWidth", { value: width, configurable: true });
  window.dispatchEvent(new Event("resize"));
  const calls: string[] = [];
  const actions = {
    sync: () => sync,
    fetchAll: () => calls.push("fetch"),
    pullDefault: () => calls.push("pull"),
    push: () => calls.push("push"),
    publish: () => calls.push("publish"),
    openFetchMenu: () => calls.push("fetch-menu"),
    openPullMenu: () => calls.push("pull-menu"),
    openPushTo: () => calls.push("push-to"),
    openPushMenu: () => calls.push("push-menu"),
    openStashForm: () => calls.push("stash"),
    openBranchPicker: () => calls.push("branch-picker"),
    openCreateBranch: () => calls.push("branch"),
  } as unknown as RepoActions;
  const mounted = mountWithApp(() => (
    <CommandBar snapshot={shape} actions={actions} undo={{ kind: "unavailable", reason: "Nothing to undo" }} redo={{ kind: "unavailable", reason: NOTHING_TO_REDO }} onUndo={() => undefined} onRedo={() => undefined} onSearch={() => undefined} />
  ));
  dispose = mounted.dispose;
  const button = (label: string) =>
    [...mounted.host.querySelectorAll<HTMLButtonElement>(".commandbar button.btn")].find((entry) => {
      const text = (entry.textContent ?? "").replace(/\s+/g, "");
      return text === label || text.startsWith(`${label}↓`) || text.startsWith(`${label}↑`);
    });
  return { ...mounted, calls, button };
}

describe("fetch, pull, and push", () => {
  it("keeps all command-bar actions named at 960–1440 while truncating long breadcrumb parts, and labels actions when wide", () => {
    const long = tracked({
      root: `/work/${"repository".repeat(9)}`,
      head: { kind: "branch", name: `feature/${"overflow".repeat(12)}`, sha: "a" },
      worktrees: [
        { ...tracked().worktrees[0]!, path: "/work/main", current: false },
        { ...tracked().worktrees[0]!, path: `/work/${"worktree".repeat(12)}`, current: true },
      ],
    });
    for (const width of [960, 1280, 1440]) {
      const current = mountActions(long, { kind: "idle" }, width);
      expect(current.host.querySelector('.crumb-repo[data-tip]')?.textContent).toContain("repository");
      expect(current.host.querySelector('.crumb-worktree[data-tip]')?.textContent).toContain("worktree");
      expect(current.host.querySelector('.branch-name')?.textContent).toContain("overflow");
      for (const name of ["Fetch", "Pull, 0 behind", "Push, 1 ahead", "Branch", "Stash", "Undo", "Redo"]) {
        expect(current.host.querySelector(`.commandbar button[aria-label="${name}"]`), `${width}: ${name}`).not.toBeNull();
      }
      expect(current.host.querySelectorAll(".commandbar button.btn.icon-only").length).toBeGreaterThanOrEqual(7);
      current.dispose();
    }
    const wide = mountActions(long, { kind: "idle" }, 1600);
    expect(wide.button("Fetch")?.textContent).toContain("Fetch");
  });
  it("keeps Fetch, Pull, and Push as separate controls, with the pull mode only in the caret", () => {
    const { host, button, calls } = mountActions(tracked());

    expect(host.textContent).not.toContain("Sync");
    expect(button("Fetch")?.textContent?.replace(/\s+/g, "")).toBe("Fetch");
    expect(button("Pull")?.textContent?.replace(/\s+/g, "")).toBe("Pull↓0");
    expect(button("Pull")?.classList.contains("primary")).toBe(true);
    expect(button("Push")?.textContent?.replace(/\s+/g, "")).toBe("Push↑1");
    expect(button("Pull")?.textContent).not.toMatch(/fast-forward|rebase|merge/i);

    button("Fetch")?.click();
    host.querySelector<HTMLButtonElement>('button[aria-label="Fetch menu"]')?.click();
    button("Pull")?.click();
    host.querySelector<HTMLButtonElement>('button[aria-label="Pull menu"]')?.click();
    button("Push")?.click();
    expect(host.querySelector('[role="group"][aria-label="Push"] button[aria-haspopup="menu"]')).not.toBeNull();
    host.querySelector<HTMLButtonElement>('[role="group"][aria-label="Push"] button[aria-label="Push menu"]')?.click();

    expect(calls).toEqual(["fetch", "fetch-menu", "pull", "pull-menu", "push", "push-menu"]);
    expect(host.querySelector('[role="group"][aria-label="Fetch"] button[aria-haspopup="menu"]')).not.toBeNull();
    expect(host.querySelector('[role="group"][aria-label="Pull"] button[aria-haspopup="menu"]')).not.toBeNull();
    expect(button("Push")?.getAttribute("aria-haspopup")).toBeNull();
  });

  it("disables Stash when there is nothing to stash, and disables Fetch, Pull, Push, and Stash while a sync is running", () => {
    const cleanBar = mountActions(tracked());

    expect(cleanBar.button("Stash")?.disabled).toBe(true);
    expect(cleanBar.button("Stash")?.getAttribute("data-tip")).toBe("Nothing to stash");
    dispose?.();

    const dirty = mountActions(tracked({ counts: { ...clean, modified: 1 } }), { kind: "running", id: "op", label: "Pulling", phase: undefined, percent: null, cancellable: true });

    expect(dirty.button("Stash")?.disabled).toBe(true);
    expect(dirty.button("Stash")?.getAttribute("data-tip")).toBe("A sync is running");
    expect(dirty.button("Fetch")?.disabled).toBe(true);
    expect(dirty.button("Pull")?.disabled).toBe(true);
    expect(dirty.button("Push")?.disabled).toBe(true);
    expect(dirty.host.querySelector<HTMLButtonElement>('button[aria-label="Fetch menu"]')?.disabled).toBe(true);
    expect(dirty.host.querySelector<HTMLButtonElement>('button[aria-label="Pull menu"]')?.disabled).toBe(true);
    expect(dirty.host.querySelector<HTMLButtonElement>('[role="group"][aria-label="Push"] button[aria-label="Push menu"]')?.disabled).toBe(true);
  });

  it("enables Push when the branch has diverged and routes it through the ordinary Push action", () => {
    const { button, host, calls } = mountActions(tracked({ upstream: { name: "origin/main", ahead_behind: { ahead: 2, behind: 1 } }, counts: { ...clean, modified: 1 } }));

    expect(button("Push")?.disabled).toBe(false);
    button("Push")?.click();
    expect(calls).toEqual(["push"]);
    expect(host.querySelector<HTMLButtonElement>('[role="group"][aria-label="Push"] button[aria-label="Push menu"]')?.disabled).toBe(false);
    expect(button("Pull")?.disabled).toBe(false);
    expect(button("Fetch")?.disabled).toBe(false);
    expect(button("Stash")?.disabled).toBe(false);
    expect(host.textContent).not.toContain("Force push");
  });

  it("disables Pull when the branch has no upstream and offers Publish with its own target picker instead of Push", () => {
    const { button, calls, host } = mountActions(tracked({ upstream: null }));

    expect(button("Publish")).toBeDefined();
    expect(button("Pull")?.disabled).toBe(true);
    expect(button("Pull")?.getAttribute("data-tip")).toBe("No upstream branch to pull from");
    expect(button("Push")).toBeUndefined();

    host.querySelector<HTMLButtonElement>('[role="group"][aria-label="Publish"] button[aria-label="Push to…"]')?.click();
    expect(calls).toEqual(["push-to"]);
    button("Publish")?.click();
    expect(calls).toEqual(["push-to", "publish"]);
  });
});

describe("undo and redo controls (S61)", () => {
  function mountHistory(undo: UndoState, redo: RedoState) {
    Object.defineProperty(window, "innerWidth", { value: 1600, configurable: true });
    window.dispatchEvent(new Event("resize"));
    const onUndo = vi.fn();
    const onRedo = vi.fn();
    const actions = { sync: () => ({ kind: "idle" }) } as unknown as RepoActions;
    const mounted = mountWithApp(() => <CommandBar snapshot={tracked()} actions={actions} undo={undo} redo={redo} onUndo={onUndo} onRedo={onRedo} onSearch={() => undefined} />);
    dispose = mounted.dispose;
    const redoButton = () => [...mounted.host.querySelectorAll<HTMLButtonElement>(".commandbar button.btn")].find((entry) => (entry.textContent ?? "").trim() === "Redo");
    const undoButton = () => [...mounted.host.querySelectorAll<HTMLButtonElement>(".commandbar button.btn")].find((entry) => (entry.textContent ?? "").trim() === "Undo");
    return { ...mounted, onUndo, onRedo, redoButton, undoButton };
  }

  it("shows Redo beside Undo, aria-disabled with Nothing to redo, and does not act on a click", () => {
    const { redoButton, undoButton, onRedo } = mountHistory({ kind: "unavailable", reason: "Nothing to undo" }, { kind: "unavailable", reason: NOTHING_TO_REDO });

    expect(redoButton()?.getAttribute("aria-disabled")).toBe("true");
    expect(redoButton()?.getAttribute("data-tip")).toBe("Nothing to redo");
    expect(redoButton()?.disabled).toBe(false);
    expect(undoButton()?.nextElementSibling).toBe(redoButton());
    redoButton()?.click();
    expect(onRedo).not.toHaveBeenCalled();
  });

  it("keeps the reason in the tooltip, not a title, when Redo is only an icon", () => {
    const { redoButton } = mountHistory({ kind: "unavailable", reason: "Nothing to undo" }, { kind: "unavailable", reason: NOTHING_TO_REDO });
    Object.defineProperty(window, "innerWidth", { value: 900, configurable: true });
    window.dispatchEvent(new Event("resize"));

    const icon = [...document.querySelectorAll<HTMLButtonElement>(".commandbar button.btn.icon-only")].find((entry) => entry.getAttribute("aria-label") === "Redo");
    expect(icon?.getAttribute("aria-disabled")).toBe("true");
    expect(icon?.dataset.tip).toBe("Nothing to redo");
    expect(icon?.hasAttribute("title")).toBe(false);
    expect(icon?.getAttribute("aria-description")).toBe("Nothing to redo");
    expect(redoButton()).toBeUndefined();
  });

  it("names Undo and Redo by what they revert, without repeating the verb", () => {
    const { redoButton, undoButton } = mountHistory(
      {
        kind: "available",
        entry: {
          id: 1,
          repo: "/r",
          operation: "Discard",
          summary: "Discarded 2 files",
          started_at: 0,
          duration_ms: 10,
          ok: true,
          local: true,
          toast: true,
          error: null,
          commands: [],
          undo: { kind: "available", scope: "Undo discard: restores 2 files" },
        },
        scope: "Undo discard: restores 2 files",
      },
      { kind: "available", scope: "Redo: puts 2 files back" },
    );

    expect(undoButton()?.getAttribute("aria-label")).toBe("Undo discard: restores 2 files");
    expect(redoButton()?.getAttribute("aria-label")).toBe("Redo: puts 2 files back");
  });

  it("runs Redo when there is something to redo and says what it redoes", () => {
    const { redoButton, onRedo } = mountHistory({ kind: "unavailable", reason: "" }, { kind: "available", scope: "Redo: moves main forward to abc1234" });

    expect(redoButton()?.getAttribute("aria-disabled")).toBeNull();
    expect(redoButton()?.getAttribute("data-tip")).toBe("Redo: moves main forward to abc1234");
    redoButton()?.click();
    expect(onRedo).toHaveBeenCalledOnce();
  });
});

describe("v4 toolbar layout", () => {
  it("omits the command palette trigger moved to TabBar while keeping view search and actions", () => {
    const onSearch = vi.fn();
    const actions = { sync: () => ({ kind: "idle" }) } as unknown as RepoActions;
    const mounted = mountWithApp(() => (
      <CommandBar
        snapshot={tracked()}
        actions={actions}
        undo={{ kind: "unavailable", reason: "" }}
        redo={{ kind: "unavailable", reason: NOTHING_TO_REDO }}
        onUndo={() => undefined}
        onRedo={() => undefined}
        onSearch={onSearch}
        searchLabel="Find in history"
      />
    ));
    dispose = mounted.dispose;

    expect(mounted.host.querySelector('button[aria-label="Open the command palette"]')).toBeNull();
    expect(mounted.host.querySelector(".cmd")).toBeNull();
    const search = mounted.host.querySelector<HTMLButtonElement>('button[aria-label="Find in history"]');
    expect(search).not.toBeNull();
    search?.click();
    expect(onSearch).toHaveBeenCalledOnce();
  });
});
