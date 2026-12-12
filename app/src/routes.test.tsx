import { QueryClientProvider } from "@tanstack/solid-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/solid-router";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { render } from "solid-js/web";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flush, stubLayout } from "./components/testkit";
import type { GraphPage } from "./ipc/bindings/GraphPage";
import type { ProfileList } from "./ipc/bindings/ProfileList";
import type { RepoSnapshot } from "./ipc/bindings/RepoSnapshot";
import { createAppRouter, viewOf } from "./routes";
import { AppContext, createAppState } from "./state/app";
import { repoKeys } from "./state/queryKeys";
import { defaultSettings } from "./state/settingsModel";

class ResizeObserverStub {
  observe = () => undefined;
  unobserve = () => undefined;
  disconnect = () => undefined;
}

let dispose: (() => void) | undefined;
let restoreLayout: (() => void) | undefined;

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", ResizeObserverStub);
  mockWindows("main");
  window.matchMedia = (() => ({ matches: true, addEventListener: () => undefined, removeEventListener: () => undefined })) as unknown as typeof window.matchMedia;
  Element.prototype.scrollIntoView = () => undefined;
const tokens = { "--controls-row-graph": 28, "--controls-graph-lane-pitch": 22, "--controls-graph-gutter": 4, "--controls-graph-node": 22, "--controls-graph-merge-node": 12, "--controls-graph-line": 2, "--controls-graph-arc-radius": 11, "--layout-graph-ref-column": 200, "--layout-graph-ref-column-min": 32, "--layout-graph-ref-column-max": 300, "--layout-graph-author-column": 130, "--layout-graph-date-column": 130, "--layout-graph-sha-column": 100, "--layout-graph-column": 56 };
  for (const [name, value] of Object.entries(tokens)) document.documentElement.style.setProperty(name, `${value}px`);
  document.documentElement.style.setProperty("--layout-graph-message-column-min", "50px");
  document.documentElement.style.setProperty("--controls-hit-min", "24px");
});

afterEach(async () => {
  dispose?.();
  dispose = undefined;
  restoreLayout?.();
  restoreLayout = undefined;
  vi.unstubAllGlobals();
  await flush();
  document.body.innerHTML = "";
  clearMocks();
});

const snapshotAt = (root: string): RepoSnapshot => ({
  root,
  main_root: root,
  head: { kind: "branch", name: "main", sha: "a".repeat(40) },
  upstream: null,
  counts: { modified: 0, added: 0, deleted: 0, renamed: 0, untracked: 0, conflicted: 0 },
  files: [],
  operation: null,
  operation_detail: null,
  last_fetch: null,
  worktrees: [],
  branches: ["main"],
  remote_branches: [],
  remotes: [],
  tags: [],
  stashes: [],
});

type Call = { cmd: string; args: Record<string, unknown> };

const graphAt = (path: string, offset = 0, limit = 200, dirty = false): GraphPage => ({
  total: 600,
  carried: [],
  rows: Array.from({ length: Math.max(0, Math.min(limit, 600 - offset)) }, (_, index) => {
    const position = offset + index;
    const changes = dirty && position === 0;
    return {
      sha: changes ? null : `${path === "/a" ? "a" : "b"}${position.toString(16).padStart(39, "0")}`,
      parents: [],
      summary: `${path} ${changes ? "changes" : `commit ${position}`}`,
      body: "",
      author: null,
      time: null,
      refs: position === (dirty ? 1 : 0) ? [{ kind: "local_branch", name: "main", is_head: true }] : [],
      kind: changes ? "changes" : "commit",
      column: 0,
      edges: [],
    };
  }),
});

async function mountApp(
  session: { tabs: string[]; active: number },
  repoOpen?: (path: string) => RepoSnapshot | Promise<RepoSnapshot>,
  repoGraph?: (path: string, offset: number, limit: number) => GraphPage | Promise<GraphPage>,
  handlers: Record<string, (args: Record<string, unknown>) => unknown> = {},
) {
  const calls: Call[] = [];
  mockIPC(
    (cmd, args) => {
      calls.push({ cmd, args: (args ?? {}) as Record<string, unknown> });
      const handler = handlers[cmd];
      if (handler !== undefined) return handler((args ?? {}) as Record<string, unknown>);
      switch (cmd) {
        case "settings_load":
          return defaultSettings;
        case "repo_aliases_list":
          return [];
        case "session_load":
          return { ...session, groups: [] };
        case "launch_path":
          return "/nowhere";
        case "repo_open": {
          const path = (args as { path: string }).path;
          if (!session.tabs.includes(path)) throw { kind: "not_a_repository", message: "no", output: null };
          return repoOpen?.(path) ?? snapshotAt(path);
        }
        case "app_info":
          return { app_version: "0.1.0", git_version: "2.50.0" };
        case "repo_graph": {
          const { path, offset, limit } = args as { path: string; offset: number; limit: number };
          return repoGraph?.(path, offset, limit) ?? { rows: [], carried: [], total: 0 };
        }
        case "activity_list":
        case "recents_list":
        case "remotes_list":
        case "switch_stashes":
        case "recent_statuses":
          return [];
        case "plugin:path|resolve_directory":
          return "/Users/yui";
        default:
          return null;
      }
    },
    { shouldMockEvents: true },
  );
  const router = createAppRouter(createMemoryHistory({ initialEntries: ["/"] }));
  const host = document.createElement("div");
  document.body.append(host);
  let app!: ReturnType<typeof createAppState>;
  dispose = render(() => {
    app = createAppState(router);
    return (
      <QueryClientProvider client={app.queryClient}>
        <AppContext.Provider value={app}>
          <RouterProvider router={router} />
        </AppContext.Provider>
      </QueryClientProvider>
    );
  }, host);
  await vi.waitFor(() => expect(app.ready()).toBe(true));
  await flush(60);
  const watched = () => calls.filter((call) => call.cmd === "repo_watch").map((call) => call.args.path);
  const workspaces = () => host.querySelectorAll(".commandbar").length;
  return { app, router, host, calls, watched, workspaces };
}

describe("routes", () => {
  it("updates the open Changes list after external edits and index changes without user input", async () => {
    restoreLayout = stubLayout();
    let current = snapshotAt("/a");
    const { host } = await mountApp({ tabs: ["/a"], active: 0 }, () => current);
    expect(host.querySelector(".changes .clean-state")).toBeTruthy();

    // The external edit arrives without a watcher notification.
    current = {
      ...current,
      counts: { ...current.counts, modified: 1 },
      files: [{ path: "work.txt", area: "unstaged", status: "modified", original_path: null }],
    };
    await vi.waitFor(() => expect(host.querySelector('[data-row="unstaged:work.txt"]')).toBeTruthy(), { timeout: 8_000 });

    current = { ...current, files: [{ ...current.files[0]!, area: "staged" }] };
    await emit("repo-changed", { path: "/a" });
    await vi.waitFor(() => expect(host.querySelector('[data-row="staged:work.txt"]')).toBeTruthy());
    expect(host.querySelector('[data-row="unstaged:work.txt"]')).toBeNull();
  }, 12_000);

  it("offers a confirmed reset when the remote counterpart of the checked-out branch is activated", async () => {
    restoreLayout = stubLayout();
    const before = "a".repeat(40);
    const remote = "b".repeat(40);
    let head = before;
    const snapshot = () => ({
      ...snapshotAt("/a"),
      head: { kind: "branch" as const, name: "main", sha: head },
      remotes: ["origin"],
      remote_branches: ["origin/main"],
      counts: { ...snapshotAt("/a").counts, modified: 1 },
      files: [{ path: "src/work.ts", area: "unstaged" as const, status: "modified" as const, original_path: null }],
    });
    const graph = (): GraphPage => ({
      total: 3,
      carried: [],
      rows: [
        { ...graphAt("/a", 0, 1, true).rows[0]!, refs: [] },
        { ...graphAt("/a", 1, 1).rows[0]!, sha: remote, summary: "Remote main tip", refs: [{ kind: "remote_branch", name: "origin/main", is_head: false }, ...(head === remote ? [{ kind: "local_branch" as const, name: "main", is_head: true }] : [])] },
        { ...graphAt("/a", 2, 1).rows[0]!, sha: before, summary: "Local main tip", refs: head === before ? [{ kind: "local_branch", name: "main", is_head: true }] : [] },
      ],
    });
    const { host, calls, app } = await mountApp({ tabs: ["/a"], active: 0 }, snapshot, graph, {
      integration_preview: () => ({ incoming: { count: 1, commits: [] }, outgoing: { count: 1, commits: [] }, fast_forward: false }),
      checkout: () => ({ auto_stash: "none" }),
      reset: (args) => { expect(args).toEqual({ path: "/a", target: remote, mode: "hard" }); head = remote; return null; },
    });
    const activate = async () => {
      const label = host.querySelector<HTMLElement>('#graph-row-1 .refcell > [data-ref-label]');
      expect(label?.title).toBe("origin/main");
      label?.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, clientX: 20, clientY: 30 }));
      await flush();
      const modes = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')];
      expect(modes.map((item) => item.querySelector(".label-text")?.textContent)).toEqual(["Soft", "Mixed", "Hard"]);
      modes.find((item) => item.querySelector(".label-text")?.textContent === "Hard")?.click();
      await flush();
    };

    await activate();
    expect(document.querySelector('[role="alertdialog"]')?.textContent).toContain("Hard reset main to origin/main?");
    expect(calls.some((call) => call.cmd === "reset" || call.cmd === "checkout")).toBe(false);
    [...document.querySelectorAll<HTMLButtonElement>('[role="alertdialog"] button')].find((button) => button.textContent === "Cancel")?.click();
    await flush();
    expect(head).toBe(before);
    expect(calls.some((call) => call.cmd === "reset")).toBe(false);

    await activate();
    const dialog = document.querySelector('[role="alertdialog"]');
    const confirm = dialog?.querySelector<HTMLButtonElement>('button.danger');
    expect(confirm?.disabled).toBe(false);
    confirm?.click();
    await vi.waitFor(() => expect(app.paletteContext().snapshot?.head).toEqual({ kind: "branch", name: "main", sha: remote }));
    await vi.waitFor(() => expect(host.querySelector('#graph-row-1 .refcell > .label.active')?.textContent).toContain("main"));
    expect(calls.filter((call) => call.cmd === "reset")).toHaveLength(1);
    expect(calls.some((call) => call.cmd === "checkout")).toBe(false);
  });

  it("renders the warm target graph without an uncached profile read suspending a dirty repository tab", async () => {
    restoreLayout = stubLayout();
    const profiles: ProfileList = { active: "default", profiles: [{ id: "default", name: "Default", author_name: "Synthetic", author_email: "author@example.test" }] };
    let holdProfiles = false;
    let finishProfiles!: (value: ProfileList) => void;
    const pendingProfiles = new Promise<ProfileList>((resolve) => { finishProfiles = resolve; });
    const { app, host, calls } = await mountApp(
      { tabs: ["/a", "/b"], active: 0 },
      (path) => ({ ...snapshotAt(path), counts: { ...snapshotAt(path).counts, modified: 1 }, files: [{ path: "src/work.ts", area: "unstaged", status: "modified", original_path: null }] }),
      (path, offset, limit) => graphAt(path, offset, limit, true),
      { profiles_list: () => holdProfiles ? pendingProfiles : profiles },
    );
    try {
      app.activate(1);
      await vi.waitFor(() => expect(host.querySelector(".grow .sum")?.textContent).toBe("/b changes"));
      app.activate(0);
      await vi.waitFor(() => expect(host.querySelector(".grow .sum")?.textContent).toBe("/a changes"));
      expect(app.profileList()?.active).toBe("default");
      const profileReads = calls.filter((call) => call.cmd === "profiles_list").length;
      const graphReads = calls.filter((call) => call.cmd === "repo_graph" && call.args.path === "/b" && call.args.offset === 0).length;
      holdProfiles = true;

      app.activate(1);
      await flush(40);

      expect(app.activePath()).toBe("/b");
      expect(host.querySelector('.grow[role="option"] .sum')?.textContent).toBe("/b changes");
      expect(host.textContent).not.toContain("/a changes");
      expect(calls.filter((call) => call.cmd === "profiles_list")).toHaveLength(profileReads);
      expect(calls.filter((call) => call.cmd === "repo_graph" && call.args.path === "/b" && call.args.offset === 0)).toHaveLength(graphReads + 1);
    } finally {
      finishProfiles(profiles);
      await flush();
    }
  });

  it("fetches the target viewport requested during a failed cached-tab graph refresh", async () => {
    restoreLayout = stubLayout();
    let holdGraphRefresh = false;
    let failRefresh!: (failure: unknown) => void;
    const graphRefresh = new Promise<GraphPage>((_resolve, reject) => { failRefresh = reject; });
    const { app, host, calls } = await mountApp({ tabs: ["/a", "/b"], active: 0 }, undefined, (path, offset, limit) => {
      if (holdGraphRefresh && path === "/a" && offset === 0) return graphRefresh;
      return graphAt(path, offset, limit);
    });
    try {
      expect(host.querySelector(".grow .sum")?.textContent).toBe("/a commit 0");
      app.activate(1);
      await vi.waitFor(() => expect(host.querySelector(".grow .sum")?.textContent).toBe("/b commit 0"));
      const aReads = calls.filter((call) => call.cmd === "repo_graph" && call.args.path === "/a" && call.args.offset === 0).length;
      holdGraphRefresh = true;

      app.activate(0);
      await vi.waitFor(() => expect(calls.filter((call) => call.cmd === "repo_graph" && call.args.path === "/a" && call.args.offset === 0)).toHaveLength(aReads + 1));
      expect(host.querySelector(".grow .sum")?.textContent).toBe("/a commit 0");
      const scroller = host.querySelector<HTMLElement>(".gscroll") as HTMLElement;
      scroller.scrollTop = 400 * 28;
      scroller.dispatchEvent(new Event("scroll"));
      await flush();
      holdGraphRefresh = false;
      failRefresh({ kind: "git_failed", message: "Synthetic refresh refusal", output: null });

      await vi.waitFor(() => expect(host.querySelector("#graph-row-400 .sum")?.textContent).toBe("/a commit 400"));
      expect(app.activePath()).toBe("/a");
      expect(calls.filter((call) => call.cmd === "repo_graph" && call.args.path === "/a" && call.args.offset === 400)).toHaveLength(1);
      expect(host.textContent).not.toContain("/b commit");
    } finally {
      failRefresh({ kind: "git_failed", message: "Synthetic refresh refusal", output: null });
      await flush();
    }
  });

  it("updates the mounted composer from the shared profile source after a profile refresh", async () => {
    restoreLayout = stubLayout();
    let profiles: ProfileList = { active: "default", profiles: [{ id: "default", name: "Default", author_name: "Synthetic", author_email: "author@example.test" }] };
    const { app, host, calls } = await mountApp(
      { tabs: ["/a"], active: 0 },
      (path) => ({ ...snapshotAt(path), counts: { ...snapshotAt(path).counts, modified: 1 }, files: [{ path: "src/work.ts", area: "unstaged", status: "modified", original_path: null }] }),
      (path, offset, limit) => graphAt(path, offset, limit, true),
      { profiles_list: () => profiles },
    );
    expect(host.querySelector(".composer-identity")?.textContent).toBe("Committing as Synthetic author@example.test");
    const reads = calls.filter((call) => call.cmd === "profiles_list").length;
    profiles = { active: "default", profiles: [{ ...profiles.profiles[0]!, author_name: "Updated author" }] };

    await app.loadProfiles();
    await flush();

    expect(host.querySelector(".composer-identity")?.textContent).toBe("Committing as Updated author author@example.test");
    expect(calls.filter((call) => call.cmd === "profiles_list")).toHaveLength(reads + 1);
  });

  it("shows the Launchpad for a new tab and a repository on the repo route, addressed by tab id (S41)", async () => {
    const { router, host, workspaces } = await mountApp({ tabs: ["/a"], active: 0 });

    expect(router.state.location.pathname).toBe("/repo");
    expect(router.state.location.search).toEqual({ tab: "/a" });
    expect(workspaces()).toBe(1);

    await router.navigate({ to: "/launcher" });
    await flush(40);
    expect(host.querySelector(".launchpad")).not.toBeNull();
    expect(host.querySelector(".launcher")).toBeNull();
    expect(workspaces()).toBe(0);
  });

  it("opens the Launchpad from the app, keeps the active tab addressed, and the tab bar button returns to it", async () => {
    const { app, router, host } = await mountApp({ tabs: ["/a"], active: 0 });

    app.openLaunchpad();
    await flush(80);

    expect(router.state.location.pathname).toBe("/launchpad");
    expect(router.state.location.search).toEqual({ tab: "/a" });
    expect(host.querySelector(".launchpad")).not.toBeNull();
    expect(app.launchpadOpen()).toBe(true);
    const button = host.querySelector<HTMLButtonElement>('.tabbar button[aria-label="Launchpad"]') as HTMLButtonElement;
    expect(button.getAttribute("aria-current")).toBe("page");

    button.click();
    await flush(80);

    expect(router.state.location.pathname).toBe("/repo");
    expect(app.launchpadOpen()).toBe(false);
  });

  it("lands a window with no repository and a new tab on the Launchpad (S41)", async () => {
    const { app, router, host } = await mountApp({ tabs: [], active: 0 });
    await flush(60);
    expect(host.querySelector(".launchpad")).not.toBeNull();

    app.openLauncher();
    await flush(80);

    expect(router.state.location.pathname).toBe("/launcher");
    expect(host.querySelector(".launchpad")).not.toBeNull();
  });

  it("keeps only the active tab's workspace mounted and watches the active repository", async () => {
    const { app, watched, workspaces, router } = await mountApp({ tabs: ["/a", "/b"], active: 0 });
    expect(watched()).toEqual(["/a"]);

    app.activate(1);
    await flush(60);

    expect(router.state.location.search).toEqual({ tab: "/b" });
    expect(workspaces()).toBe(1);
    expect(watched()).toEqual(["/a", "/b"]);
    expect(app.activePath()).toBe("/b");
  });

  it("returns to an earlier tab without the loading screen and refreshes its state in the background (S8)", async () => {
    const { app, host, calls } = await mountApp({ tabs: ["/a", "/b"], active: 0 });
    app.activate(1);
    await flush(60);
    const opensBefore = calls.filter((call) => call.cmd === "repo_open" && call.args.path === "/a").length;
    const flashed: string[] = [];
    new MutationObserver(() => {
      if (host.textContent?.includes("Opening repository")) flashed.push("loading");
    }).observe(host, { childList: true, subtree: true, characterData: true });

    app.activate(0);
    await flush(60);

    expect(flashed).toEqual([]);
    expect(host.querySelectorAll(".commandbar").length).toBe(1);
    expect(calls.filter((call) => call.cmd === "repo_open" && call.args.path === "/a").length).toBe(opensBefore + 1);
  });

  it("keeps the cached target repository visible while its tab refresh is pending", async () => {
    let finishRefresh!: (snapshot: RepoSnapshot) => void;
    let bOpens = 0;
    const refresh = new Promise<RepoSnapshot>((resolve) => {
      finishRefresh = resolve;
    });
    const { app, host, calls } = await mountApp({ tabs: ["/a", "/b"], active: 0 }, (path) => {
      if (path === "/b" && ++bOpens > 1) return refresh;
      const snapshot = snapshotAt(path);
      return { ...snapshot, head: { ...snapshot.head, name: path === "/a" ? "source-a" : "main" } };
    });
    const cached = { ...snapshotAt("/b"), head: { kind: "branch" as const, name: "cached-b", sha: "b".repeat(40) } };
    app.queryClient.setQueryData(repoKeys.snapshot("/b"), cached);
    await app.queryClient.invalidateQueries({ queryKey: repoKeys.snapshot("/b"), refetchType: "none" });

    app.activate(1);
    await flush(60);

    expect(calls.some((call) => call.cmd === "repo_open" && call.args.path === "/b")).toBe(true);
    expect(app.activePath()).toBe("/b");
    expect(host.textContent).toContain("cached-b");
    expect(host.textContent).not.toContain("source-a");
    expect(host.textContent).not.toContain("Opening repository");

    finishRefresh(snapshotAt("/b"));
    await flush(60);
    expect(host.textContent).toContain("main");
  });

  it("keeps the focused control focused while the repository refreshes", async () => {
    const { app, host } = await mountApp({ tabs: ["/a"], active: 0 });
    const field = host.querySelector<HTMLInputElement>('input[aria-label="Filter sidebar"]');
    expect(field).not.toBeNull();
    field?.focus();
    expect(document.activeElement).toBe(field);
    const detached: Node[] = [];
    new MutationObserver((records) => records.forEach((record) => detached.push(...record.removedNodes))).observe(host, { childList: true, subtree: true });

    await app.queryClient.invalidateQueries({ queryKey: ["repo", "/a"] });
    await flush(60);

    expect(detached.filter((node) => node instanceof HTMLElement && node.classList.contains("app"))).toEqual([]);
    expect(document.activeElement).toBe(field);
  });

  it("replaces a cached workspace with the not-a-repository state when its refresh is refused and recovers on return", async () => {
    let missing = false;
    const { app, host, workspaces } = await mountApp({ tabs: ["/a", "/b"], active: 0 }, (path) => {
      if (path === "/a" && missing) throw { kind: "not_a_repository", message: "Repository was moved", output: null };
      return snapshotAt(path);
    });
    missing = true;
    await app.queryClient.invalidateQueries({ queryKey: repoKeys.snapshot("/a") });
    await flush();

    expect(host.textContent).toContain("This folder is not a Git repository");
    expect(host.textContent).toContain("Nothing was changed");
    expect(workspaces()).toBe(0);
    expect(app.paletteContext().snapshot).toBeUndefined();

    app.activate(1);
    await flush(60);
    expect(workspaces()).toBe(1);
    missing = false;
    app.activate(0);
    await flush(60);
    expect(workspaces()).toBe(1);
    expect(host.textContent).not.toContain("This folder is not a Git repository");
    expect(app.paletteContext().snapshot?.root).toBe("/a");
  });

  it("keeps a cached workspace and reports the cause when an ordinary refresh fails", async () => {
    let failing = false;
    const { app, host, workspaces } = await mountApp({ tabs: ["/a"], active: 0 }, (path) => {
      if (failing) throw { kind: "git_failed", message: "git status could not read the index", output: null };
      return snapshotAt(path);
    });
    failing = true;
    await app.queryClient.invalidateQueries({ queryKey: repoKeys.snapshot("/a") });
    await flush();

    expect([...host.querySelectorAll('.toast[role="alert"] .toast-title')].map((title) => title.textContent)).toContain("Open repository failed: See Activity for details");
    expect(workspaces()).toBe(1);
    expect(app.paletteContext().snapshot?.root).toBe("/a");
  });

  it("settles rapid tab, settings, and Launchpad transitions on the last repository without a blank outlet", async () => {
    const { app, host, workspaces } = await mountApp({ tabs: ["/a", "/b"], active: 0 });
    for (let index = 0; index < 3; index += 1) {
      app.activate(1);
      app.openSettings("general");
      app.openLaunchpad();
      app.activate(0);
    }
    await flush(80);

    expect(app.activePath()).toBe("/a");
    expect(workspaces()).toBe(1);
    expect(host.querySelector(".tabbar")).not.toBeNull();
    expect(app.paletteContext().snapshot?.root).toBe("/a");
  });

  it("keeps an invalid launch or open notice visible on repository, settings, and Launchpad routes", async () => {
    const { app, host, router } = await mountApp({ tabs: ["/a"], active: 0 });
    expect(host.querySelector('.toast[role="alert"] .toast-title')?.textContent).toBe("Open repository failed: not a Git repository");

    expect(await app.openRepository("/missing")).toBe(false);
    expect(app.activePath()).toBe("/a");
    expect(router.state.location.pathname).toBe("/repo");
    expect(host.querySelector('.toast[role="alert"] .toast-title')?.textContent).toBe("Open repository failed: not a Git repository");

    app.openSettings("general");
    await flush(60);
    expect(host.querySelector('.toast[role="alert"] .toast-title')?.textContent).toBe("Open repository failed: not a Git repository");
    app.openLaunchpad();
    await flush(60);
    expect(host.querySelector('.toast[role="alert"] .toast-title')?.textContent).toBe("Open repository failed: not a Git repository");

    app.setNotice(undefined);
    expect(await app.openRepository("/a")).toBe(true);
    await flush(60);
    expect(host.querySelector(".commandbar")).not.toBeNull();
    expect(app.activePath()).toBe("/a");
    expect(app.notice()).toBeUndefined();
  });

  it("switches between a repository with no commits and committed history without mistaking either for an invalid folder", async () => {
    const { app, host, workspaces } = await mountApp({ tabs: ["/a", "/empty"], active: 0 }, (path) => {
      const snapshot = snapshotAt(path);
      return path === "/empty" ? { ...snapshot, head: { kind: "unborn", branch: "main" }, branches: [] } : snapshot;
    });

    app.activate(1);
    await flush(60);
    expect(workspaces()).toBe(1);
    expect(host.textContent).toContain("This repository has no commits yet");
    expect(host.textContent).not.toContain("This folder is not a Git repository");
    expect(app.paletteContext().snapshot?.head.kind).toBe("unborn");

    app.activate(0);
    await flush(60);
    expect(workspaces()).toBe(1);
    expect(host.textContent).not.toContain("This repository has no commits yet");
    app.activate(1);
    await flush(60);
    expect(workspaces()).toBe(1);
    expect(host.textContent).toContain("This repository has no commits yet");
  });

  it("opens settings over the active tab through the router and closes back to that tab", async () => {
    const { app, host, router, workspaces } = await mountApp({ tabs: ["/a", "/b"], active: 1 });

    app.openSettings("repository");
    await flush(60);

    expect(router.state.location.pathname).toBe("/settings/repository");
    expect(router.state.location.search).toEqual({ tab: "/b" });
    expect(app.screen()).toEqual({ kind: "settings", section: "repository" });
    expect(app.activePath()).toBe("/b");
    expect(host.querySelector("main.settings")).not.toBeNull();
    expect(workspaces()).toBe(0);

    app.closeSettings();
    await flush(60);

    expect(router.state.location.pathname).toBe("/repo");
    expect(app.screen()).toEqual({ kind: "workspace" });
    expect(workspaces()).toBe(1);
  });

  it("maps a location to a view", async () => {
    const router = createAppRouter(createMemoryHistory({ initialEntries: ["/settings/git?tab=%2Fa"] }));
    await router.load();
    expect(viewOf(router.matchRoutes(router.state.location))).toEqual({ kind: "settings", section: "git", tab: "/a" });
    await router.navigate({ to: "/launcher" });
    expect(viewOf(router.matchRoutes(router.state.location))).toEqual({ kind: "launcher" });
    await router.navigate({ to: "/repo", search: { tab: "/a b" } });
    expect(viewOf(router.matchRoutes(router.state.location))).toEqual({ kind: "repo", tab: "/a b" });
  });
});

describe("repository tab continuity (S72)", () => {
  const named = (path: string, name: string): RepoSnapshot => {
    const snapshot = snapshotAt(path);
    return { ...snapshot, head: { kind: "branch", name, sha: "a".repeat(40) } };
  };
  const deferred = () => {
    const waiting = new Map<string, (snapshot: RepoSnapshot) => void>();
    const booted = new Set<string>();
    const open = (path: string): RepoSnapshot | Promise<RepoSnapshot> => {
      if (!booted.has(path)) {
        booted.add(path);
        return named(path, "boot");
      }
      return new Promise<RepoSnapshot>((resolve) => waiting.set(path, resolve));
    };
    const finish = (path: string, name: string) => waiting.get(path)?.(named(path, name));
    return { open, finish };
  };
  const held = () => document.querySelector<HTMLElement>("[data-swap-held]");
  const selectedTab = (host: HTMLElement) => host.querySelector('.tab-main[aria-selected="true"]')?.getAttribute("data-tip");

  it("holds the previous repository on screen, inert, while an uncached tab opens, with no live previous workspace", async () => {
    const pending = deferred();
    const { app, host, workspaces } = await mountApp({ tabs: ["/a", "/b"], active: 0 }, (path) => (path === "/a" ? named(path, "source-a") : pending.open(path)));
    await vi.waitFor(() => expect(host.textContent).toContain("source-a"));

    app.activate(1);
    await flush(60);
    expect(app.activePath()).toBe("/b");
    expect(held()?.textContent).toContain("source-a");
    expect(held()?.getAttribute("aria-hidden")).toBe("true");
    expect(held()?.inert).toBe(true);
    expect(workspaces()).toBe(0);
    expect(selectedTab(host)).toBe("/b");
    expect(host.textContent).not.toContain("Opening repository");
    expect(host.querySelector("[data-indicator]")).toBeNull();

    await flush(150);
    expect(host.querySelector("[data-indicator]")?.getAttribute("role")).toBe("status");

    pending.finish("/b", "target-b");
    await flush(60);
    expect(held()).toBeNull();
    expect(host.textContent).toContain("target-b");
    expect(workspaces()).toBe(1);
  });

  it("ends on the last tab chosen and never shows a superseded tab", async () => {
    const pending = deferred();
    const { app, host } = await mountApp({ tabs: ["/a", "/b", "/c"], active: 0 }, (path) => (path === "/a" ? named(path, "source-a") : pending.open(path)));
    await vi.waitFor(() => expect(host.textContent).toContain("source-a"));

    app.activate(1);
    await flush(20);
    app.activate(2);
    await flush(20);
    pending.finish("/b", "target-b");
    await flush(60);
    expect(held()?.textContent).toContain("source-a");
    expect(document.body.textContent).not.toContain("target-b");
    expect(selectedTab(host)).toBe("/c");

    pending.finish("/c", "target-c");
    await flush(60);
    expect(host.textContent).toContain("target-c");
    expect(held()).toBeNull();
  });

  it("opens a first repository with static skeleton rows after 150ms instead of a loading message", async () => {
    const pending = deferred();
    const { host } = await mountApp({ tabs: ["/a"], active: 0 }, (path) => pending.open(path));
    expect(host.querySelector(".tabbar")).not.toBeNull();
    expect(host.textContent).not.toContain("Opening repository");

    await flush(150);
    expect(host.querySelectorAll(".workspace-skeleton .skeleton").length).toBeGreaterThan(0);
    expect(host.querySelector("[data-indicator]")?.getAttribute("role")).toBe("status");

    pending.finish("/a", "source-a");
    await flush(60);
    expect(host.textContent).toContain("source-a");
    expect(host.querySelector(".workspace-skeleton")).toBeNull();
  });

  it("brings the target in through view-swap: the previous view fades out above the live target", async () => {
    window.matchMedia = ((query: string) => ({ matches: query !== "(prefers-reduced-motion: reduce)", addEventListener: () => undefined, removeEventListener: () => undefined })) as unknown as typeof window.matchMedia;
    const animate = vi.fn(() => ({ finished: new Promise(() => undefined), cancel: () => undefined }));
    HTMLElement.prototype.animate = animate as unknown as typeof HTMLElement.prototype.animate;
    document.documentElement.style.setProperty("--motion-quick", "120ms");
    try {
      const { app, host, workspaces } = await mountApp({ tabs: ["/a", "/b"], active: 0 }, (path) => named(path, path === "/a" ? "source-a" : "target-b"));
      await vi.waitFor(() => expect(host.textContent).toContain("source-a"));

      app.activate(1);
      await vi.waitFor(() => expect(host.textContent).toContain("target-b"));
      const outgoing = held();
      expect(outgoing?.textContent).toContain("source-a");
      expect(animate.mock.contexts).toContain(outgoing);
      expect(workspaces()).toBe(1);
    } finally {
      delete (HTMLElement.prototype as { animate?: unknown }).animate;
      document.documentElement.style.removeProperty("--motion-quick");
    }
  });
});

describe("worktree count on the active tab", () => {
  const linked = (path: string): RepoSnapshot => ({
    ...snapshotAt(path),
    main_root: "/a",
    worktrees: [
      { path: "/a", head: "a".repeat(40), branch: "main", bare: false, locked: false, prunable: false, current: path === "/a" },
      { path: "/w", head: "b".repeat(40), branch: "feature", bare: false, locked: false, prunable: false, current: path === "/w" },
    ],
  });
  const count = (host: HTMLElement) => host.querySelector('.tab-main[aria-selected="true"] .tab-count')?.textContent?.replace(/\s+/g, " ").trim();

  it("keeps showing the repository's worktree count while a worktree tab it has not opened yet loads", async () => {
    const booted = new Set<string>();
    const { app, host } = await mountApp({ tabs: ["/a", "/w"], active: 0 }, (path) => {
      if (path === "/a" || !booted.has(path)) {
        booted.add(path);
        return linked(path);
      }
      return new Promise<RepoSnapshot>(() => undefined);
    });
    await vi.waitFor(() => expect(count(host)).toBe("2 worktrees"));

    app.activate(1);
    await flush(60);

    expect(app.activePath()).toBe("/w");
    expect(count(host)).toBe("2 worktrees");
  });

  it("opens a worktree from the snapshot it just read, with no second read and no loading frame", async () => {
    const { app, host, calls } = await mountApp({ tabs: ["/a", "/w"], active: 0 }, linked);
    await vi.waitFor(() => expect(count(host)).toBe("2 worktrees"));
    const reads = () => calls.filter((call) => call.cmd === "repo_open" && call.args.path === "/w").length;
    const before = reads();

    await app.openRepository("/w");
    await flush();

    expect(app.activePath()).toBe("/w");
    expect(reads()).toBe(before + 1);
    expect(host.querySelectorAll(".commandbar")).toHaveLength(1);
    expect(count(host)).toBe("2 worktrees");
  });
});

describe("routed views never detach while their data loads (S72)", () => {
  const settleLater = <T,>(value: T, ms: number) => new Promise<T>((resolve) => setTimeout(() => resolve(value), ms));
  const pictureDelay = 40;
  const imageDelay = 30;
  const toolsDelay = 40;
  const body = ["Explains the change.", "", "```ts", "const value = 1;", "```"].join("\n");
  const people = (tag: string) => [
    { name: "Ada Lovelace", email: `ada-${tag}@example.test`, initials: "AL" },
    { name: "Grace Hopper", email: `grace-${tag}@example.test`, initials: "GH" },
  ];

  class DelayedImage {
    onload: (() => void) | null = null;
    onerror: (() => void) | null = null;
    referrerPolicy = "";
    decoding = "";
    set src(_address: string) {
      setTimeout(() => this.onload?.(), imageDelay);
    }
  }

  beforeEach(() => {
    vi.stubGlobal("Image", DelayedImage);
  });

  const richGraph = (path: string, tag: string): GraphPage => ({
    total: 30,
    carried: [],
    rows: Array.from({ length: 30 }, (_, position) => ({
      sha: `${path === "/a" ? "a" : "b"}${position.toString(16).padStart(39, "0")}`,
      parents: [],
      summary: `${path} commit ${position}`,
      body,
      author: people(tag)[position % 2]!,
      time: 1700000000 - position,
      refs: position === 0 ? [{ kind: "local_branch" as const, name: "main", is_head: true }] : [],
      kind: "commit" as const,
      column: 0,
      edges: [],
    })),
  });

  const loadingHandlers = (tag: string): Record<string, (args: Record<string, unknown>) => unknown> => ({
    avatar_url: (args) => settleLater(`https://avatars.example.test/${encodeURIComponent(String(args.email))}.png`, pictureDelay),
    external_tools_status: () => settleLater({ editor: null, diff: null, merge: null }, toolsDelay),
    commit_details: (args) => {
      const sha = String(args.sha);
      const position = Number.parseInt(sha.slice(1), 16);
      const person = people(tag)[position % 2]!;
      const signature = { name: person.name, email: person.email, time: 1700000000 - position };
      return settleLater(
        {
          sha,
          summary: `${String(args.path)} commit ${position}`,
          body,
          author: signature,
          committer: signature,
          parents: [],
          refs: [],
          files: [
            { path: "src/one.ts", original_path: null, status: "modified", additions: 3, deletions: 1 },
            { path: "src/two.ts", original_path: null, status: "modified", additions: 2, deletions: 0 },
          ],
        },
        10,
      );
    },
    commit_file_diff: (args) =>
      settleLater(
        {
          path: String(args.file),
          original_path: null,
          binary: false,
          old_size: 10,
          new_size: 12,
          hunks: [
            {
              old_start: 1,
              old_lines: 1,
              new_start: 1,
              new_lines: 2,
              heading: "",
              lines: [
                { kind: "context", old_number: 1, new_number: 1, text: "const a = 1;", no_newline: false },
                { kind: "added", old_number: null, new_number: 2, text: "const b = 2;", no_newline: false },
              ],
            },
          ],
        },
        10,
      ),
  });

  const watchRoutedView = (host: HTMLElement) => {
    const selector = ".app, .commandbar";
    const before = new Set<Element>(host.querySelectorAll(selector));
    const removed: Element[] = [];
    let absent = 0;
    const within = (node: Node): Element[] => (node instanceof Element ? [...(node.matches(selector) ? [node] : []), ...node.querySelectorAll(selector)] : []);
    const observer = new MutationObserver((records) => {
      for (const record of records) for (const node of record.removedNodes) removed.push(...within(node));
    });
    observer.observe(host, { childList: true, subtree: true });
    const sampler = setInterval(() => {
      if (host.querySelector(".app") === null) absent++;
    }, 1);
    return {
      removedAny: () => removed.map((element) => element.className),
      removedAfterStart: () => removed.filter((element) => !before.has(element)).map((element) => element.className),
      absentSamples: () => absent,
      stop: () => {
        observer.disconnect();
        clearInterval(sampler);
      },
    };
  };

  const selectCommit = async (host: HTMLElement, index: number) => {
    host.querySelector<HTMLElement>(`#graph-row-${index} .msg`)?.click();
    await flush(300);
  };
  const inspectorTitle = (host: HTMLElement) => host.querySelector('.inspector[aria-label="Commit"] .ihead h2')?.textContent;

  it("keeps the workspace attached through commit selection and diff open while pictures, Markdown and tool status load", async () => {
    restoreLayout = stubLayout();
    const tag = "selection";
    const { host, calls } = await mountApp({ tabs: ["/a"], active: 0 }, undefined, (path) => richGraph(path, tag), loadingHandlers(tag));
    const commandbar = host.querySelector(".commandbar");
    expect(commandbar).not.toBeNull();
    const watch = watchRoutedView(host);

    await selectCommit(host, 1);
    expect(inspectorTitle(host)).toBe("/a commit 1");
    await selectCommit(host, 2);
    expect(inspectorTitle(host)).toBe("/a commit 2");
    host.querySelector<HTMLElement>('.inspector[aria-label="Commit"] [data-row="src/one.ts"]')?.click();
    await flush(300);
    watch.stop();

    expect(host.querySelector(".dpanel")?.textContent).toContain("const b = 2;");
    expect(calls.some((call) => call.cmd === "avatar_url")).toBe(true);
    expect(calls.some((call) => call.cmd === "external_tools_status")).toBe(true);
    expect(watch.removedAny()).toEqual([]);
    expect(watch.absentSamples()).toBe(0);
    expect(host.querySelector(".commandbar")).toBe(commandbar);
    expect(commandbar?.isConnected).toBe(true);
  });

  it("keeps the new workspace attached when Settings, the Launchpad, or a tab switch hands back to a workspace whose tool status, pictures and Markdown still load", async () => {
    restoreLayout = stubLayout();
    const tag = "returns";
    const dirty = (path: string): RepoSnapshot => ({
      ...snapshotAt(path),
      counts: { ...snapshotAt(path).counts, modified: 1 },
      files: [{ path: "src/work.ts", area: "unstaged", status: "modified", original_path: null }],
    });
    const { app, host } = await mountApp({ tabs: ["/a", "/b"], active: 0 }, dirty, (path) => richGraph(path, tag), loadingHandlers(tag));
    await selectCommit(host, 1);
    expect(inspectorTitle(host)).toBe("/a commit 1");

    const returns: Array<[string, () => void, () => void]> = [
      ["settings", () => app.openSettings("repository"), () => app.closeSettings()],
      ["launchpad", () => app.openLaunchpad(), () => app.closeSettings()],
      ["tab switch", () => app.activate(1), () => app.activate(0)],
    ];
    for (const [name, leave, back] of returns) {
      leave();
      await flush(300);
      const watch = watchRoutedView(host);
      back();
      await flush(300);
      expect(host.querySelector(".commandbar"), `${name}: workspace is back`).not.toBeNull();
      expect(watch.removedAfterStart(), `${name}: returned workspace stays attached`).toEqual([]);
      if (name !== "tab switch") expect(watch.absentSamples(), `${name}: no frame without a routed view on return`).toBe(0);
      await selectCommit(host, 2);
      watch.stop();
      expect(inspectorTitle(host), `${name}: selected commit is shown`).toBe("/a commit 2");
      expect(watch.removedAfterStart(), `${name}: new workspace stays attached`).toEqual([]);
      if (name !== "tab switch") expect(watch.absentSamples(), `${name}: no frame without a routed view`).toBe(0);
    }
  });

  describe("repository tab whose graph is not cached", () => {
    const tabHold = () => document.querySelector<HTMLElement>("body > .app[data-swap-held]");

    it("holds the previous tab, inert, until the first graph page answers, then shows the rows", async () => {
      restoreLayout = stubLayout();
      let answer!: (page: GraphPage) => void;
      const firstPage = new Promise<GraphPage>((resolve) => { answer = resolve; });
      const { app, host } = await mountApp({ tabs: ["/a", "/b"], active: 0 }, undefined, (path, offset, limit) => (path === "/b" && offset === 0 ? firstPage : graphAt(path, offset, limit)));
      expect(host.querySelector(".grow .sum")?.textContent).toBe("/a commit 0");

      app.activate(1);
      await flush(60);

      expect(app.activePath()).toBe("/b");
      expect(tabHold()).not.toBeNull();
      expect(tabHold()?.textContent).toContain("/a commit 0");
      expect(tabHold()?.inert).toBe(true);
      expect(tabHold()?.getAttribute("aria-hidden")).toBe("true");
      expect(host.textContent).not.toContain("/b commit 0");

      answer(graphAt("/b", 0, 200));
      await flush(60);

      expect(tabHold()).toBeNull();
      expect(host.querySelector(".grow .sum")?.textContent).toBe("/b commit 0");
      expect(host.textContent).not.toContain("/a commit 0");
    });

    it("releases the hold after 150ms and shows the static skeleton rows when the first graph page does not answer", async () => {
      restoreLayout = stubLayout();
      const { app, host } = await mountApp({ tabs: ["/a", "/b"], active: 0 }, undefined, (path, offset, limit) => (path === "/b" && offset === 0 ? new Promise<GraphPage>(() => undefined) : graphAt(path, offset, limit)));

      app.activate(1);
      await flush(260);

      expect(app.activePath()).toBe("/b");
      expect(tabHold()).toBeNull();
      expect(host.querySelectorAll(".gscroll .graph-skeleton .skeleton").length).toBeGreaterThan(0);
      expect(host.textContent).not.toContain("/a commit 0");
    });
  });
});
