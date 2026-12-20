import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ActivityEntry } from "../ipc/bindings/ActivityEntry";
import type { RepoSnapshot } from "../ipc/bindings/RepoSnapshot";
import type { StashEntry } from "../ipc/bindings/StashEntry";
import { autoStashMessage, createRepoActions, restoreMessage } from "./repoActions";
import { testSession, testUiPrefs } from "../components/testkit";
import type { RepoUiPrefs } from "../ipc/bindings/RepoUiPrefs";
import { CURRENT_AND_UPSTREAM_HIDE_REASON } from "./refMenu";
import { defaultUiPrefs } from "./repoUiPrefs";
import type { CreatePrefill } from "./worktreeModel";

let offline = false;
const inspected: string[] = [];

afterEach(() => {
  clearMocks();
  offline = false;
  inspected.length = 0;
});

const counts = { modified: 0, added: 0, deleted: 0, renamed: 0, untracked: 0, conflicted: 0 };

const snapshot = (overrides: Partial<RepoSnapshot> = {}): RepoSnapshot =>
  ({
    root: "/r",
    main_root: "/r",
    head: { kind: "branch", name: "main", sha: "a".repeat(40) },
    upstream: { name: "origin/main", ahead_behind: { ahead: 0, behind: 0 } },
    counts,
    files: [],
    operation: null,
    operation_detail: null,
    last_fetch: null,
    branches: ["main", "feature"],
    remote_branches: ["origin/main", "origin/remote-only"],
    remotes: ["origin"],
    tags: ["v1"],
    stashes: [],
    worktrees: [],
    ...overrides,
  }) as RepoSnapshot;

type Call = { cmd: string; args: Record<string, unknown> };

function setup(handler: (call: Call) => unknown, initial: RepoSnapshot = snapshot(), selectedSha?: string, onSelectionGone: () => void = () => undefined, entries: ActivityEntry[] = []) {
  const calls: Call[] = [];
  mockIPC((cmd, args) => {
    const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
    calls.push(call);
    if (cmd === "repo_open") return initial;
    return handler(call);
  });
  const session = testSession("/r", initial);
  const actions = createRepoActions(session, { selectedSha: () => selectedSha, onSelectionGone, pullMode: () => "fast_forward_or_merge", offline: () => offline, inspectStash: (sha) => inspected.push(sha), undoEntry: (id) => entries.find((entry) => entry.id === id) });
  return { calls, session, actions, names: () => calls.map((call) => call.cmd) };
}

const noLoss = { count: 0, commits: [] };

const rejection = (kind: string, message: string, output: string | null = null) => ({ kind, message, output });

describe("checkout", () => {
  it("switches to a local branch and refreshes the snapshot", async () => {
    const { actions, calls } = setup(() => ({ auto_stash: "none" }));

    actions.checkout({ kind: "local_branch", name: "feature" });
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(calls[0]).toEqual({ cmd: "checkout", args: { path: "/r", target: { kind: "local_branch", name: "feature" }, stash: false } });
    expect(calls.some((call) => call.cmd === "repo_open")).toBe(true);
  });

  it("asks for confirmation before a detached checkout and states the consequence", async () => {
    const { actions, calls } = setup(() => ({ auto_stash: "none" }), snapshot({ counts: { ...counts, modified: 1 } }));

    actions.checkout({ kind: "tag", name: "v1" });

    expect(calls).toEqual([]);
    const dialog = actions.dialog();
    expect(dialog?.copy.title).toBe("Check out v1 as a detached HEAD?");
    expect(dialog?.copy.consequences.join(" ")).toMatch(/belong to no branch/);
    await dialog?.run(false);
    expect(calls[0]?.args).toMatchObject({ target: { kind: "tag", name: "v1" }, stash: false });
  });

  it("offers Stash and switch when local changes block the switch, then retries with stash", async () => {
    let attempt = 0;
    const { actions, calls, session } = setup((call) => {
      if (call.cmd !== "checkout") return null;
      attempt += 1;
      if (attempt === 1) throw rejection("local_changes", "Local changes would be overwritten", "error: overwritten");
      return { auto_stash: "stashed" };
    });

    actions.checkout({ kind: "local_branch", name: "feature" });
    await new Promise((resolve) => setTimeout(resolve, 0));

    const dialog = actions.dialog();
    expect(dialog?.copy.confirmLabel).toBe("Stash and switch");
    expect(session.notice()).toBeUndefined();
    await dialog?.run(false);
    const checkouts = calls.filter((call) => call.cmd === "checkout");
    expect(checkouts.map((call) => call.args.stash)).toEqual([false, true]);
    expect(checkouts.map((call) => call.args.leaveStashed)).toEqual([undefined, true]);
    expect(dialog?.copy.consequences.join(" ")).toMatch(/offered back when you return to main/);
    expect(session.notice()).toBe("Switched to feature; changes stashed for main");
  });

  it("checks out a remote-only branch as a tracking branch and prefers an existing local branch", async () => {
    const { actions, calls } = setup(() => ({ auto_stash: "none" }));

    actions.openRefMenu({ kind: "remote_branch", name: "origin/remote-only", startPoint: "abc1234" }, { left: 1, top: 2 });
    actions.menu()?.run("checkout");
    actions.openRefMenu({ kind: "remote_branch", name: "origin/feature", startPoint: "abc1234" }, { left: 1, top: 2 });
    actions.menu()?.run("checkout");
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(calls.filter((call) => call.cmd === "checkout").map((call) => call.args.target)).toEqual([
      { kind: "remote_branch", name: "origin/remote-only" },
      { kind: "local_branch", name: "feature" },
    ]);
  });

  it("keeps ordinary checkout paths when activating a ref other than the checked-out branch's remote counterpart", async () => {
    const { actions, calls } = setup((call) => (call.cmd === "integration_preview" ? previewOf(0, 0) : { auto_stash: "none" }));
    const anchor = { left: 10, top: 20 };
    actions.activateRef({ kind: "local_branch", name: "feature", remoteName: undefined, startPoint: "abc1234" }, anchor);
    actions.activateRef({ kind: "remote_branch", name: "origin/feature", startPoint: "abc1234" }, anchor);
    actions.activateRef({ kind: "remote_branch", name: "origin/remote-only", startPoint: "abc1234" }, anchor);
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(calls.filter((call) => call.cmd === "checkout").map((call) => call.args.target)).toEqual([
      { kind: "local_branch", name: "feature" },
      { kind: "remote_branch", name: "origin/remote-only" },
      { kind: "local_branch", name: "feature" },
    ]);
    expect(actions.menu()).toBeUndefined();
    expect(calls.some((call) => call.cmd === "reset")).toBe(false);
  });

  it("fast-forwards a remote counterpart before checking it out, but only fast-forwards it when current", async () => {
    for (const current of [false, true]) {
      const initial = snapshot({
        head: { kind: "branch", name: current ? "feature" : "main", sha: "a" },
        upstream: current ? { name: "origin/feature", ahead_behind: { ahead: 0, behind: 1 } } : null,
        branches: ["main", "feature"],
        remote_branches: ["origin/main", "origin/feature"],
      });
      const { actions, calls } = setup((call) => {
        if (call.cmd === "integration_preview") return { ...previewOf(2, 0), fast_forward: true };
        if (call.cmd === "checkout") return { auto_stash: "none" };
        return null;
      }, initial);

      actions.activateRef({ kind: "remote_branch", name: "origin/feature", startPoint: "remote" }, { left: 1, top: 2 });
      await settle();

      const mutations = calls.filter((call) => call.cmd === "fast_forward" || call.cmd === "checkout");
      expect(mutations.map((call) => call.cmd)).toEqual(current ? ["fast_forward"] : ["fast_forward", "checkout"]);
      expect(mutations[0]?.args).toEqual({ path: "/r", branch: "feature", target: "origin/feature" });
      if (!current) expect(mutations[1]?.args).toMatchObject({ target: { kind: "local_branch", name: "feature" } });
    }
  });

  it("opens reset modes for a current diverged remote and mutates nothing", async () => {
    const initial = snapshot({ upstream: { name: "origin/main", ahead_behind: { ahead: 1, behind: 1 } } });
    const { actions, calls } = setup((call) => (call.cmd === "integration_preview" ? previewOf(1, 1) : null), initial);

    actions.activateRef({ kind: "remote_branch", name: "origin/main", startPoint: "remote" }, { left: 1, top: 2 });
    await settle();

    expect(actions.menu()?.entries.filter((entry) => entry.kind === "item").map((entry) => entry.label.join(""))).toEqual(["Soft", "Mixed", "Hard"]);
    expect(calls.filter((call) => ["fast_forward", "checkout", "reset"].includes(call.cmd))).toEqual([]);
  });

  it("fast-forwards a local branch from its remote counterpart on activation, including the current branch", async () => {
    for (const current of [false, true]) {
      const initial = snapshot({
        head: { kind: "branch", name: current ? "feature" : "main", sha: "a" },
        upstream: current ? { name: "origin/feature", ahead_behind: { ahead: 0, behind: 1 } } : null,
      });
      const { actions, calls } = setup((call) => {
        if (call.cmd === "integration_preview") return previewOf(1, 0);
        if (call.cmd === "checkout") return { auto_stash: "none" };
        return null;
      }, initial);

      actions.activateRef({ kind: "local_branch", name: "feature", remoteName: "origin/feature", startPoint: "local" }, { left: 1, top: 2 });
      await settle();

      const mutations = calls.filter((call) => call.cmd === "fast_forward" || call.cmd === "checkout");
      expect(mutations.map((call) => call.cmd)).toEqual(current ? ["fast_forward"] : ["fast_forward", "checkout"]);
      expect(mutations[0]?.args).toEqual({ path: "/r", branch: "feature", target: "origin/feature" });
      if (!current) expect(mutations[1]?.args).toMatchObject({ target: { kind: "local_branch", name: "feature" } });
    }
  });

  it("uses the normal stash-and-switch confirmation after activation fast-forward", async () => {
    let checkoutCount = 0;
    const { actions, calls } = setup((call) => {
      if (call.cmd === "integration_preview") return previewOf(1, 0);
      if (call.cmd === "fast_forward") return null;
      if (call.cmd === "checkout") {
        checkoutCount += 1;
        if (checkoutCount === 1) throw rejection("local_changes", "Local changes would be overwritten");
        return { auto_stash: "stashed" };
      }
      return null;
    });

    actions.activateRef({ kind: "local_branch", name: "feature", remoteName: "origin/feature", startPoint: "local" }, { left: 1, top: 2 });
    await settle();

    expect(calls.filter((call) => call.cmd === "fast_forward" || call.cmd === "checkout").map((call) => call.cmd)).toEqual(["fast_forward", "checkout"]);
    expect(actions.dialog()?.copy.confirmLabel).toBe("Stash and switch");
    await actions.dialog()?.run(false);
    expect(calls.filter((call) => call.cmd === "checkout").map((call) => call.args.stash)).toEqual([false, true]);
    expect(calls.filter((call) => call.cmd === "fast_forward")).toHaveLength(1);
  });

  it("does nothing activating the current local branch when its upstream is not ahead", async () => {
    const { actions, calls } = setup(() => null, snapshot({ upstream: { name: "origin/main", ahead_behind: { ahead: 0, behind: 0 } } }));

    actions.activateRef({ kind: "local_branch", name: "main", remoteName: "origin/main", startPoint: "local" }, { left: 1, top: 2 });
    await settle();

    expect(calls.filter((call) => ["integration_preview", "fast_forward", "checkout"].includes(call.cmd))).toEqual([]);
  });

  it("reports a refused activation fast-forward and does not check out the branch", async () => {
    const { actions, calls, session } = setup((call) => {
      if (call.cmd === "integration_preview") return previewOf(1, 0);
      if (call.cmd === "fast_forward") throw rejection("local_changes", "Local changes would be overwritten");
      return { auto_stash: "none" };
    });

    actions.activateRef({ kind: "remote_branch", name: "origin/feature", startPoint: "remote" }, { left: 1, top: 2 });
    await settle();

    expect(calls.some((call) => call.cmd === "checkout")).toBe(false);
    expect(session.notice()).toContain("Fast forward failed");
  });

  it("reports a failed switch and its git output", async () => {
    const { actions, session } = setup(() => {
      throw rejection("git_failed", "git switch failed", "fatal: bad\nmore");
    });

    actions.checkout({ kind: "local_branch", name: "feature" });
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(session.notice()).toBe("Checkout failed: bad");
  });

  it("words each auto-stash outcome", () => {
    expect(autoStashMessage("none", "x")).toBeUndefined();
    expect(autoStashMessage("restored", "x")).toBe("Switched to x; stash restored");
    expect(autoStashMessage("conflicts", "x")).toBe("Switched to x; restoring the stash conflicted");
    expect(autoStashMessage("kept", "x")).toBe("Switched to x; stash kept in stash@{0}");
    expect(autoStashMessage("stashed", "x", "main")).toBe("Switched to x; changes stashed for main");
    expect(autoStashMessage("stashed", "x", undefined)).toBe("Switched to x; changes stashed in stash@{0}");
  });
});

describe("branch creation, rename, and deletion", () => {
  it("sends the selected commit's id to create_branch when the form is submitted", async () => {
    const sha = "0123456789abcdef0123456789abcdef01234567";
    const { actions, calls } = setup(() => null, snapshot(), sha);

    actions.openCreateBranch({ left: 5, top: 6 });
    expect(actions.popover()).toMatchObject({ kind: "create_branch", at: sha, atLabel: "0123456" });
    await actions.submitCreateBranch("topic", true);

    expect(calls[0]).toEqual({ cmd: "create_branch", args: { path: "/r", name: "topic", at: sha, checkout: true } });
    expect(actions.popover()).toBeUndefined();
  });

  it("sends a null start point, meaning HEAD, when no commit is selected", async () => {
    const { actions, calls } = setup(() => null);

    actions.openCreateBranch({ left: 5, top: 6 });
    await actions.submitCreateBranch("topic", false);

    expect(calls[0]).toEqual({ cmd: "create_branch", args: { path: "/r", name: "topic", at: null, checkout: false } });
  });

  it("creates at the commit of a commit row's context menu, not at the selection", async () => {
    const { actions, calls } = setup(() => null, snapshot(), "aaaaaaaaaaaa");

    actions.openCommitMenu("bbbbbbbbbbbbbbbb", false, { left: 1, top: 2 });
    actions.menu()?.run("create_branch");
    await actions.submitCreateBranch("topic", true);

    expect(calls[0]?.args).toMatchObject({ name: "topic", at: "bbbbbbbbbbbbbbbb" });
  });

  it("does nothing when submitted without an open create form", async () => {
    const { actions, calls } = setup(() => null);

    await actions.submitCreateBranch("topic", true);

    expect(calls).toEqual([]);
  });

  it("opens the create form from a ref label at that label's commit", () => {
    const { actions } = setup(() => null);

    actions.openRefMenu({ kind: "local_branch", name: "feature", remoteName: undefined, startPoint: "abc1234def" }, { left: 1, top: 2 });
    actions.menu()?.run("create_branch");

    expect(actions.popover()).toMatchObject({ kind: "create_branch", at: "abc1234def", atLabel: "abc1234" });
  });

  it("deletes a fully merged branch without a dialog", async () => {
    const { actions, calls, names } = setup((call) => (call.cmd === "branch_delete_preview" ? noLoss : null));

    actions.openRefMenu({ kind: "local_branch", name: "feature", remoteName: undefined, startPoint: "a" }, { left: 0, top: 0 });
    actions.menu()?.run("delete");
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(actions.dialog()).toBeUndefined();
    expect(names().slice(0, 2)).toEqual(["branch_delete_preview", "delete_branch"]);
    expect(calls[1]?.args).toMatchObject({ name: "feature", force: false });
  });

  it("confirms deleting an unmerged branch, naming the lost commits, and forces only after confirmation", async () => {
    const lost = { count: 1, commits: [{ sha: "aaaaaaa1234", summary: "Topic work" }] };
    const { actions, calls } = setup((call) => (call.cmd === "branch_delete_preview" ? lost : null));

    actions.openRefMenu({ kind: "local_branch", name: "feature", remoteName: undefined, startPoint: "a" }, { left: 0, top: 0 });
    actions.menu()?.run("delete");
    await new Promise((resolve) => setTimeout(resolve, 0));

    const dialog = actions.dialog();
    expect(dialog?.copy.names).toEqual(["aaaaaaa Topic work"]);
    expect(calls.some((call) => call.cmd === "delete_branch")).toBe(false);
    await dialog?.run(false);
    expect(calls.find((call) => call.cmd === "delete_branch")?.args).toMatchObject({ name: "feature", force: true });
  });

  it("opens the rename form for a local branch", () => {
    const { actions } = setup(() => null);

    actions.openRefMenu({ kind: "local_branch", name: "feature", remoteName: undefined, startPoint: "a" }, { left: 3, top: 4 });
    actions.menu()?.run("rename");

    expect(actions.popover()).toMatchObject({ kind: "rename_branch", name: "feature" });
  });
});

describe("sync", () => {
  it("fetches with a fresh operation id, tracks progress for that id only, and ends on its result chip", async () => {
    let release: () => void = () => {};
    const { actions, calls } = setup((call) => (call.cmd === "fetch" ? new Promise((resolve) => (release = () => resolve(null))) : null));

    const done = actions.fetchAll();
    const running = actions.sync();
    expect(running.kind).toBe("running");
    const id = running.kind === "running" ? running.id : "";
    actions.onProgress({ id: "someone-else", phase: "Receiving objects", percent: 99 });
    actions.onProgress({ id, phase: "Receiving objects", percent: 42 });
    expect(actions.sync()).toMatchObject({ kind: "running", label: "Fetching", phase: "Receiving objects", percent: 42 });
    release();
    await done;

    expect(actions.sync()).toMatchObject({ kind: "done", outcome: "No new commits on origin/main", next: undefined });
    expect(calls.find((call) => call.cmd === "fetch")?.args).toEqual({ path: "/r", id, prune: false });
  });

  it("updates submodules after a successful fetch only when the repository asks", async () => {
    const calls: Call[] = [];
    mockIPC((cmd, args) => {
      const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
      calls.push(call);
      if (cmd === "repo_open") return snapshot();
      return null;
    });
    const session = testSession("/r", snapshot());
    const base = { selectedSha: () => undefined, onSelectionGone: () => undefined, pullMode: () => "fast_forward_or_merge" as const, offline: () => false, inspectStash: () => undefined, undoEntry: () => undefined };
    await createRepoActions(session, base).fetchAll();
    expect(calls.some((call) => call.cmd === "submodule_update")).toBe(false);

    calls.length = 0;
    await createRepoActions(session, { ...base, submoduleUpdateOnFetch: () => true }).fetchAll();
    expect(calls.find((call) => call.cmd === "submodule_update")?.args).toEqual({ path: "/r", submodulePath: null });

    calls.length = 0;
    mockIPC((cmd, args) => {
      const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
      calls.push(call);
      if (cmd === "fetch") throw rejection("cancelled", "The operation was cancelled");
      if (cmd === "repo_open") return snapshot();
      return null;
    });
    await createRepoActions(testSession("/r", snapshot()), { ...base, submoduleUpdateOnFetch: () => true }).fetchAll();
    expect(calls.some((call) => call.cmd === "submodule_update")).toBe(false);
  });

  it("reports a cancelled operation and returns to idle", async () => {
    const { actions, session } = setup((call) => {
      if (call.cmd === "fetch") throw rejection("cancelled", "The operation was cancelled");
      return true;
    });

    await actions.fetchAll();

    expect(session.notice()).toBe("Fetch cancelled.");
    expect(actions.sync()).toEqual({ kind: "idle" });
  });

  it("sends operation_cancel with the running id", async () => {
    let release: () => void = () => {};
    const { actions, calls } = setup((call) => (call.cmd === "fetch" ? new Promise((resolve) => (release = () => resolve(null))) : true));

    const done = actions.fetchAll();
    const state = actions.sync();
    actions.cancelSync();
    await new Promise((resolve) => setTimeout(resolve, 0));
    release();
    await done;

    expect(calls.find((call) => call.cmd === "operation_cancel")?.args).toEqual({ id: state.kind === "running" ? state.id : "" });
  });

  it("shows 'auth failed for <remote>' with the next action and retries the same operation", async () => {
    let attempts = 0;
    const { actions, session } = setup((call) => {
      if (call.cmd !== "fetch") return null;
      attempts += 1;
      if (attempts === 1) throw rejection("auth_failed", "Authentication failed for origin", "fatal: could not read Username");
      return null;
    });

    await actions.fetchAll();

    expect(actions.sync()).toMatchObject({ kind: "failed", message: "auth failed for origin" });
    expect(session.notice()).toBeUndefined();
    await actions.retrySync();
    expect(attempts).toBe(2);
    expect(actions.sync()).toMatchObject({ kind: "done", outcome: "No new commits on origin/main" });
  });

  it("pulls with the chosen mode and reports a conflicting pull", async () => {
    const { actions, calls, session } = setup((call) => (call.cmd === "pull" ? "conflicts" : null));

    actions.openPullMenu({ left: 0, top: 0 });
    actions.menu()?.run("pull:rebase");
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(calls.find((call) => call.cmd === "pull")?.args).toMatchObject({ path: "/r", mode: "rebase" });
    expect(session.notice()).toBe("Pull stopped on conflicts");
  });

  it("says so in the result chip when a pull finds nothing new", async () => {
    const { actions, session } = setup((call) => (call.cmd === "pull" ? "up_to_date" : null));

    await actions.pull("fast_forward_or_merge");

    expect(actions.sync()).toMatchObject({ kind: "done", outcome: "main is up to date with origin/main", next: undefined });
    expect(session.notice()).toBeUndefined();
  });

  it.each([0, 2])("keeps ordinary Push safe when %i ahead and behind, rechecks, and offers Pull to update + conditional Review force-push…", async (ahead) => {
    const localSha = "a".repeat(40);
    const remoteSha = "b".repeat(40);
    const upstream = { name: "origin/main", ahead_behind: { ahead, behind: 1 } };
    const plan = {
      lease: { remote: "origin", branch: "main", remote_ref: "refs/heads/main", expected_sha: remoteSha, local_sha: localSha },
      upstream: "origin/main",
      replaced: { count: 1, commits: [{ sha: remoteSha, summary: "Remote change" }] },
      capability: "verified" as const,
      protection: "default_branch" as const,
    };
    const { actions, names, calls } = setup((call) => {
      if (call.cmd === "push") throw rejection("push_rejected", "The remote rejected the push", "! [rejected] main -> main (non-fast-forward)");
      if (call.cmd === "fetch") return null;
      if (call.cmd === "push_plan") return plan;
      if (call.cmd === "pull") return "merged";
      return null;
    }, snapshot({ head: { kind: "branch", name: "main", sha: localSha }, upstream }));

    await actions.push();

    expect(names()).toEqual(["push", "repo_open", "fetch", "repo_open", "push_plan"]);
    expect(calls.some((call) => call.cmd === "push_force")).toBe(false);
    const dialog = actions.dialog();
    expect(dialog?.copy.title).toBe("Remote has newer commits");
    expect(dialog?.copy.confirmLabel).toBe("Pull to update");
    expect(dialog?.copy.defaultFocus).toBe("confirm");
    expect(dialog?.copy.secondaryAction).toEqual({ label: "Review force-push…" });

    await dialog?.run(false);
    expect(calls.filter((call) => call.cmd === "pull")).toMatchObject([{ args: { path: "/r", mode: "fast_forward_or_merge" } }]);
    expect(calls.filter((call) => call.cmd === "push")).toHaveLength(1);
    expect(calls.some((call) => call.cmd === "push_force")).toBe(false);
  });

  it("Pull to update honors configured pull policy, auto-stashes dirty worktrees, surfaces conflicts, and never auto-pushes", async () => {
    const calls: Call[] = [];
    const dirty = snapshot({
      counts: { ...counts, modified: 1 },
      upstream: { name: "origin/main", ahead_behind: { ahead: 1, behind: 1 } },
    });
    mockIPC((cmd, args) => {
      const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
      calls.push(call);
      if (cmd === "repo_open") return dirty;
      if (cmd === "push") throw rejection("push_rejected", "The remote rejected the push", "! [rejected] main -> main (fetch first)");
      if (cmd === "fetch") return null;
      if (cmd === "push_plan") {
        return {
          lease: { remote: "origin", branch: "main", remote_ref: "refs/heads/main", expected_sha: "b".repeat(40), local_sha: "a".repeat(40) },
          upstream: "origin/main",
          replaced: { count: 1, commits: [{ sha: "b".repeat(40), summary: "Remote commit" }] },
          protection: "default_branch",
        };
      }
      if (cmd === "pull_with_autostash") {
        return { outcome: "conflicts", stash: { kind: "kept", reference: "stash@{0}", sha: "c".repeat(40), reason: "pull_conflicts" } };
      }
      return null;
    });
    const session = testSession("/r", dirty);
    const actions = createRepoActions(session, {
      selectedSha: () => undefined,
      onSelectionGone: () => undefined,
      pullMode: () => "rebase",
      offline: () => false,
      inspectStash: () => undefined,
      undoEntry: () => undefined,
    });

    await actions.push();
    const dialog = actions.dialog();
    expect(dialog?.copy.details).toContainEqual({ label: "Pull policy", value: "Rebase" });
    expect(dialog?.copy.details?.some((detail) => detail.label === "Uncommitted changes")).toBe(true);

    await dialog?.run(false);
    expect(calls.filter((call) => call.cmd === "pull_with_autostash")).toMatchObject([{ args: { path: "/r", mode: "rebase" } }]);
    expect(session.notice()).toBe("Pull stopped on conflicts");
    expect(calls.filter((call) => call.cmd === "push")).toHaveLength(1);
    expect(calls.some((call) => call.cmd === "push_force")).toBe(false);
  });

  it("opens a separate Force Push with Lease confirmation from Review force-push… only when capability is verified, including 64-char SHA-256 tips", async () => {
    const localSha = "1".repeat(64);
    const remoteSha = "2".repeat(64);
    const plan = {
      lease: { remote: "origin", branch: "feature/sha256", remote_ref: "refs/heads/feature/sha256", expected_sha: remoteSha, local_sha: localSha },
      upstream: "origin/feature/sha256",
      replaced: { count: 1, commits: [{ sha: remoteSha, summary: "Remote SHA-256 commit" }] },
      capability: "verified" as const,
      protection: "unprotected" as const,
    };
    const { actions, calls } = setup(
      (call) => {
        if (call.cmd === "push") throw rejection("push_rejected", "The remote rejected the push", "! [rejected] feature/sha256 -> feature/sha256 (non-fast-forward)");
        if (call.cmd === "fetch") return null;
        if (call.cmd === "push_plan") return plan;
        return null;
      },
      snapshot({
        head: { kind: "branch", name: "feature/sha256", sha: localSha },
        upstream: { name: "origin/feature/sha256", ahead_behind: { ahead: 1, behind: 1 } },
      }),
    );

    await actions.push();
    const recovery = actions.dialog();
    expect(recovery?.copy.title).toBe("Remote has newer commits");
    expect(calls.some((call) => call.cmd === "push_force")).toBe(false);

    await recovery?.secondary?.();
    const confirmDialog = actions.dialog();
    expect(confirmDialog?.copy.title).toBe("Force Push with Lease");
    expect(confirmDialog?.copy.neutral).toBeUndefined();
    expect(confirmDialog?.copy.details?.find((d) => d.label === "Local tip")?.value).toBe(localSha);
    expect(confirmDialog?.copy.details?.find((d) => d.label === "Expected remote tip")?.value).toBe(remoteSha);
    expect(calls.some((call) => call.cmd === "push_force")).toBe(false);

    await confirmDialog?.run(false);
    expect(calls.filter((call) => call.cmd === "push_force")).toMatchObject([{ args: { path: "/r", lease: plan.lease } }]);
  });

  it("withholds Review force-push… when capability is unknown, only a default-branch label is present, remote protection disallows force push, or status recheck fails", async () => {
    const unknownSha256 = setup(
      (call) => {
        if (call.cmd === "push") throw rejection("push_rejected", "The remote rejected the push", "! [rejected] feature/sha256 -> feature/sha256 (non-fast-forward)");
        if (call.cmd === "fetch") return null;
        if (call.cmd === "push_plan") {
          return {
            lease: { remote: "origin", branch: "feature/sha256", remote_ref: "refs/heads/feature/sha256", expected_sha: "2".repeat(64), local_sha: "1".repeat(64) },
            upstream: "origin/feature/sha256",
            replaced: { count: 1, commits: [{ sha: "2".repeat(64), summary: "Remote SHA-256" }] },
            capability: "unknown",
            protection: "unknown",
          };
        }
        return null;
      },
      snapshot({
        head: { kind: "branch", name: "feature/sha256", sha: "1".repeat(64) },
        upstream: { name: "origin/feature/sha256", ahead_behind: { ahead: 1, behind: 1 } },
      }),
    );
    await unknownSha256.actions.push();
    expect(unknownSha256.actions.dialog()?.copy.title).toBe("Remote has newer commits");
    expect(unknownSha256.actions.dialog()?.copy.confirmLabel).toBe("Pull to update");
    expect(unknownSha256.actions.dialog()?.copy.secondaryAction).toBeUndefined();
    expect(unknownSha256.actions.dialog()?.secondary).toBeUndefined();
    expect(unknownSha256.calls.some((call) => call.cmd === "push_force")).toBe(false);

    const unverifiedDefault = setup((call) => {
      if (call.cmd === "push") throw rejection("push_rejected", "The remote rejected the push", "! [rejected] main -> main (non-fast-forward)");
      if (call.cmd === "fetch") return null;
      if (call.cmd === "push_plan") {
        return {
          lease: { remote: "origin", branch: "main", remote_ref: "refs/heads/main", expected_sha: "b".repeat(40), local_sha: "a".repeat(40) },
          upstream: "origin/main",
          replaced: { count: 1, commits: [{ sha: "b".repeat(40), summary: "Remote" }] },
          capability: "unknown",
          protection: "default_branch",
        };
      }
      return null;
    });
    await unverifiedDefault.actions.push();
    expect(unverifiedDefault.actions.dialog()?.copy.title).toBe("Remote has newer commits");
    expect(unverifiedDefault.actions.dialog()?.copy.secondaryAction).toBeUndefined();
    expect(unverifiedDefault.actions.dialog()?.secondary).toBeUndefined();
    expect(unverifiedDefault.actions.dialog()?.copy.details?.some((d) => d.label === "Branch protection")).toBe(true);
    expect(unverifiedDefault.actions.dialog()?.copy.details?.some((d) => d.label === "Force push")).toBe(true);

    const disallowed = setup((call) => {
      if (call.cmd === "push") throw rejection("push_rejected", "The remote rejected the push", "! [rejected] main -> main (non-fast-forward)");
      if (call.cmd === "fetch") return null;
      if (call.cmd === "push_plan") {
        return {
          lease: { remote: "origin", branch: "main", remote_ref: "refs/heads/main", expected_sha: "b".repeat(40), local_sha: "a".repeat(40) },
          upstream: "origin/main",
          replaced: { count: 1, commits: [{ sha: "b".repeat(40), summary: "Remote" }] },
          capability: "disallowed",
          protection: "disallowed",
        };
      }
      return null;
    });
    await disallowed.actions.push();
    expect(disallowed.actions.dialog()?.copy.secondaryAction).toBeUndefined();
    expect(disallowed.actions.dialog()?.secondary).toBeUndefined();

    const fetchFailed = setup((call) => {
      if (call.cmd === "push") throw rejection("push_rejected", "The remote rejected the push", "! [rejected] main -> main (non-fast-forward)");
      if (call.cmd === "fetch") throw rejection("network", "Could not reach origin");
      return null;
    });
    await fetchFailed.actions.push();
    expect(fetchFailed.actions.dialog()?.copy.title).toBe("Remote has newer commits");
    expect(fetchFailed.actions.dialog()?.copy.secondaryAction).toBeUndefined();
    expect(fetchFailed.actions.dialog()?.secondary).toBeUndefined();
  });

  it.each([
    ["auth_failed", "Authentication failed for origin", "Permission denied"],
    ["network", "Could not resolve host", "fatal: unable to access"],
    ["git_failed", "mismatched algorithms", "fatal: mismatched algorithms: client sha1; server sha256"],
    ["push_rejected", "Protected branch", "! [remote rejected] main -> main (protected branch hook declined)"],
    ["push_rejected", "Remote rejected", "! [remote rejected] main -> main (non-fast-forward)"],
    ["push_rejected", "The remote rejected the push", null],
  ])("never offers force-push recovery on %s (%s)", async (kind, message, output) => {
    const { actions, calls } = setup((call) => {
      if (call.cmd === "push") throw rejection(kind, message, output);
      return null;
    });

    await actions.push();

    expect(actions.dialog()).toBeUndefined();
    expect(calls.some((call) => call.cmd === "fetch")).toBe(false);
    expect(calls.some((call) => call.cmd === "push_plan")).toBe(false);
    expect(calls.some((call) => call.cmd === "push_force")).toBe(false);
  });

  it("force pushes with the lease from the plan and reports a rejected lease", async () => {
    const plan = { lease: { remote: "origin", branch: "main", remote_ref: "refs/heads/main", expected_sha: "b".repeat(40), local_sha: "a".repeat(40) }, upstream: "origin/main", replaced: { count: 1, commits: [{ sha: "b".repeat(40), summary: "Remote" }] } };
    const { actions, calls, session } = setup((call) => {
      if (call.cmd === "push_force") throw rejection("push_rejected", "The remote rejected the push", "! [rejected] (stale info)");
      return null;
    });

    await actions.confirmForcePush(plan);

    expect(calls.filter((call) => call.cmd === "push_force")).toMatchObject([{ args: { lease: plan.lease } }]);
    expect(session.notice()).toMatch(/Nothing was replaced/);
    expect(actions.dialog()).toBeUndefined();
  });

  it("refuses confirmForcePush without calling push_force when local tip changed since review", async () => {
    const plan = {
      lease: { remote: "origin", branch: "main", remote_ref: "refs/heads/main", expected_sha: "b".repeat(40), local_sha: "d".repeat(40) },
      upstream: "origin/main",
      replaced: { count: 1, commits: [{ sha: "b".repeat(40), summary: "Remote" }] },
    };
    const { actions, calls, session } = setup(() => null);

    await actions.confirmForcePush(plan);

    expect(calls.some((call) => call.cmd === "push_force")).toBe(false);
    expect(session.notice()).toMatch(/Nothing was replaced/);
  });

  it("ignores a second sync while one is running", async () => {
    let release: () => void = () => {};
    const { actions, calls } = setup((call) => (call.cmd === "fetch" ? new Promise((resolve) => (release = () => resolve(null))) : null));

    const first = actions.fetchAll();
    await actions.fetchAll();
    release();
    await first;

    expect(calls.filter((call) => call.cmd === "fetch")).toHaveLength(1);
  });
});

describe("stash", () => {
  const stash: StashEntry = { index: 0, sha: "s0", base_sha: null, author_name: "Yui", author_email: "a@example.test", message: "On main: wip", time: 1 };

  it("applies, pops, and reports conflicts", async () => {
    const { actions, calls, session } = setup((call) => (call.cmd === "stash_pop" ? "conflicts" : "applied"));

    actions.openStashMenu(stash, { left: 0, top: 0 });
    actions.menu()?.run("apply");
    await new Promise((resolve) => setTimeout(resolve, 0));
    actions.openStashMenu(stash, { left: 0, top: 0 });
    actions.menu()?.run("pop");
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(calls.filter((call) => call.cmd.startsWith("stash_")).map((call) => [call.cmd, call.args])).toEqual([
      ["stash_apply", { path: "/r", index: 0, sha: "s0" }],
      ["stash_pop", { path: "/r", index: 0, sha: "s0" }],
    ]);
    expect(session.notice()).toMatch(/kept/);
    expect(restoreMessage("apply", "applied")).toBeUndefined();
  });

  it("drops only after confirmation", async () => {
    const { actions, calls } = setup(() => null);

    actions.openStashMenu(stash, { left: 0, top: 0 });
    actions.menu()?.run("drop");
    const dialog = actions.dialog();

    expect(dialog?.copy.confirmLabel).toBe("Drop stash");
    expect(calls.some((call) => call.cmd === "stash_drop")).toBe(false);
    await dialog?.run(false);
    expect(calls.find((call) => call.cmd === "stash_drop")?.args).toEqual({ path: "/r", index: 0, sha: "s0" });
  });

  it("stashes changes with the message and the untracked choice", async () => {
    const { actions, calls } = setup(() => null);

    actions.openStashForm({ left: 0, top: 0 });
    expect(actions.popover()?.kind).toBe("stash");
    await actions.stashChanges("wip", true);

    expect(calls[0]).toEqual({ cmd: "stash_push", args: { path: "/r", message: "wip", untracked: true } });
  });
});

describe("operations in progress", () => {
  const merging = snapshot({ operation: "merge", operation_detail: { current: "main", incoming: "topic", message: "Merge topic", step: null, resolved: [] } });

  it("continues with the message and reports when a rebase stops at the next conflict", async () => {
    const { actions, calls, session } = setup((call) => (call.cmd === "operation_continue" ? "conflicts" : null), merging);

    await actions.continueOperation("Merge topic");

    expect(calls[0]).toEqual({ cmd: "operation_continue", args: { path: "/r", message: "Merge topic" } });
    expect(session.notice()).toBe("The next step stopped on conflicts.");
    expect(actions.operationBusy()).toBe(false);
  });

  it("skips a step", async () => {
    const { actions, names } = setup((call) => (call.cmd === "operation_skip" ? "completed" : null), merging);

    await actions.skipOperation();

    expect(names()[0]).toBe("operation_skip");
  });

  it("aborts only after a confirmation naming the operation", async () => {
    const { actions, calls } = setup(() => null, merging);

    actions.abortOperation();
    const dialog = actions.dialog();

    expect(dialog?.copy.title).toBe("Abort the merge?");
    expect(calls).toEqual([]);
    await dialog?.run(false);
    expect(calls[0]).toEqual({ cmd: "operation_abort", args: { path: "/r" } });
  });

  it("marks files resolved and reports the refusal while markers remain", async () => {
    const { actions, calls, session } = setup((call) => {
      if (call.cmd === "mark_resolved") throw rejection("conflict_markers", "a.txt still contains conflict markers");
      return null;
    }, merging);

    await actions.markResolved(["a.txt"]);

    expect(calls[0]).toEqual({ cmd: "mark_resolved", args: { path: "/r", files: ["a.txt"] } });
    expect(session.notice()).toBe("Mark resolved failed: conflict markers remain");
  });
});

const commitBrief = (summary: string) => ({ sha: "1234567890abcdef", summary });
const previewOf = (incoming: number, outgoing: number) => ({
  incoming: { count: incoming, commits: incoming > 0 ? [commitBrief("Incoming")] : [] },
  outgoing: { count: outgoing, commits: outgoing > 0 ? [commitBrief("Mine")] : [] },
  fast_forward: incoming > 0 && outgoing === 0,
});
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const feature = { kind: "local_branch", name: "feature", remoteName: undefined, startPoint: "abc1234def" } as const;

describe("integration actions", () => {
  it("previews a merge, opens the merge form, and merges with the chosen mode", async () => {
    const { actions, calls, session } = setup((call) => (call.cmd === "integration_preview" ? previewOf(2, 0) : "completed"));

    actions.openRefMenu(feature, { left: 1, top: 2 });
    actions.menu()?.run("merge");
    await settle();

    expect(calls[0]).toEqual({ cmd: "integration_preview", args: { path: "/r", base: null, other: "feature" } });
    expect(actions.popover()).toMatchObject({ kind: "merge", source: "feature", current: "main" });
    await actions.submitMerge("merge_commit");
    expect(calls.find((call) => call.cmd === "merge")?.args).toEqual({ path: "/r", source: "feature", mode: "merge_commit" });
    expect(actions.popover()).toBeUndefined();
    expect(session.notice()).toBeUndefined();
  });

  it("says the branch is up to date instead of opening the merge form", async () => {
    const { actions, session } = setup(() => previewOf(0, 3));

    actions.openRefMenu(feature, { left: 1, top: 2 });
    actions.menu()?.run("merge");
    await settle();

    expect(actions.popover()).toBeUndefined();
    expect(session.notice()).toBe("Already up to date.");
  });

  it("lands a conflicting merge in the operation state with a notice", async () => {
    const { actions, session, names } = setup((call) => (call.cmd === "integration_preview" ? previewOf(1, 1) : "conflicts"));

    actions.openRefMenu(feature, { left: 1, top: 2 });
    actions.menu()?.run("merge");
    await settle();
    await actions.submitMerge("merge_commit");

    expect(session.notice()).toBe("Merge stopped on conflicts");
    expect(names().at(-1)).toBe("repo_open");
  });

  it("confirms a rebase with the commits replayed and rebases the current branch onto the ref", async () => {
    const { actions, calls } = setup((call) => (call.cmd === "integration_preview" ? previewOf(1, 2) : "completed"));

    actions.openRefMenu(feature, { left: 1, top: 2 });
    actions.menu()?.run("rebase");
    await settle();

    const dialog = actions.dialog();
    expect(dialog?.copy.title).toBe("Rebase main onto feature?");
    expect(dialog?.copy.names).toEqual(["1234567 Mine"]);
    expect(calls.some((call) => call.cmd === "rebase")).toBe(false);
    await dialog?.run(false);
    expect(calls.find((call) => call.cmd === "rebase")?.args).toEqual({ path: "/r", onto: "feature" });
  });

  it("explains a refused fast-forward without a raw git error", async () => {
    const { actions, session } = setup((call) => {
      if (call.cmd === "fast_forward") throw rejection("not_fast_forward", "diverged", "main has commits that feature does not contain");
      return null;
    });

    actions.openRefMenu(feature, { left: 1, top: 2 });
    actions.menu()?.run("fast_forward");
    await settle();

    expect(session.notice()).toBe("Fast forward failed: the branches cannot be fast-forwarded");
  });

  it("cherry-picks and reverts the commit of a commit menu and reports conflicts", async () => {
    const { actions, calls, session } = setup((call) => (call.cmd === "cherry_pick" ? "conflicts" : "completed"));

    actions.openCommitMenu("bbbbbbbbbbbbbbbb", false, { left: 1, top: 2 });
    actions.menu()?.run("cherry_pick");
    await settle();
    expect(calls[0]).toEqual({ cmd: "cherry_pick", args: { path: "/r", sha: "bbbbbbbbbbbbbbbb" } });
    expect(session.notice()).toBe("Cherry-pick stopped on conflicts");

    actions.openCommitMenu("bbbbbbbbbbbbbbbb", false, { left: 1, top: 2 });
    actions.menu()?.run("revert");
    await settle();
    expect(calls.some((call) => call.cmd === "revert" && call.args.sha === "bbbbbbbbbbbbbbbb")).toBe(true);
  });

  const MERGE = "d".repeat(40);
  const FIRST = "1".repeat(40);
  const SECOND = "2".repeat(40);
  const drain = async () => {
    for (let tick = 0; tick < 5; tick += 1) await settle();
  };
  const mergeHandler = (call: Call) => {
    if (call.cmd !== "commit_details") return "completed";
    const sha = call.args.sha as string;
    const summary = { [MERGE]: "Merge topic", [FIRST]: "Main work", [SECOND]: "Topic work" }[sha];
    return { sha, summary, body: "", parents: sha === MERGE ? [FIRST, SECOND] : [], refs: [], files: [] };
  };

  it("offers a merge commit's parents as the mainline before cherry-picking or reverting it", async () => {
    for (const [id, cmd, choice] of [["cherry_pick", "cherry_pick", "2"], ["revert", "revert", "1"]] as const) {
      const { actions, calls } = setup(mergeHandler);
      const anchor = { left: 1, top: 2 };

      actions.openCommitMenu(MERGE, true, anchor);
      actions.menu()?.run(id);
      await drain();

      expect(calls.some((call) => call.cmd === cmd)).toBe(false);
      expect(actions.menu()?.anchor).toEqual(anchor);
      expect(actions.menu()?.entries.map((entry) => (entry.kind === "item" ? entry.label.map((part) => (typeof part === "string" ? part : part.ref)).join("") : "-"))).toEqual([
        "Parent 1: 1111111 Main work",
        "Parent 2: 2222222 Topic work",
      ]);
      actions.menu()?.run(choice);
      await drain();
      expect(calls.filter((call) => call.cmd === cmd)).toEqual([{ cmd, args: { path: "/r", sha: MERGE, mainline: Number(choice) } }]);
    }
  });

  it("applies a single-parent commit directly when asked to choose its parent first", async () => {
    const { actions, calls } = setup((call) => (call.cmd === "commit_details" ? { sha: FIRST, summary: "Main work", body: "", parents: [SECOND], refs: [], files: [] } : "completed"));

    await actions.openApplyCommit(FIRST, "Revert", { left: 1, top: 2 });
    await drain();

    expect(actions.menu()).toBeUndefined();
    expect(calls.filter((call) => call.cmd === "revert")).toEqual([{ cmd: "revert", args: { path: "/r", sha: FIRST } }]);
  });

  it("offers the three reset modes and confirms a hard reset with a danger dialog naming the lost changes", async () => {
    const dirty = snapshot({
      counts: { ...counts, modified: 1, untracked: 1 },
      files: [
        { path: "a.txt", original_path: null, area: "unstaged", status: "modified" },
        { path: "scratch.txt", original_path: null, area: "untracked", status: "untracked" },
      ],
    });
    const { actions, calls } = setup((call) => (call.cmd === "integration_preview" ? previewOf(0, 2) : null), dirty);

    actions.openCommitMenu("bbbbbbbbbbbbbbbb", false, { left: 1, top: 2 });
    actions.menu()?.run("reset");
    expect(actions.menu()?.entries.flatMap((entry) => (entry.kind === "item" ? [entry.id] : []))).toEqual(["soft", "mixed", "hard"]);
    actions.menu()?.run("hard");
    await settle();

    const dialog = actions.dialog();
    expect(dialog?.copy.title).toBe("Hard reset main to bbbbbbb?");
    expect(dialog?.copy.neutral).toBe(false);
    expect(dialog?.copy.also?.names).toEqual(["a.txt"]);
    expect(calls.some((call) => call.cmd === "reset")).toBe(false);
    actions.closeDialog();
    expect(calls.some((call) => call.cmd === "reset")).toBe(false);

    await dialog?.run(false);
    expect(calls.find((call) => call.cmd === "reset")?.args).toEqual({ path: "/r", target: "bbbbbbbbbbbbbbbb", mode: "hard" });
  });

  it("creates a tag at the commit of the row and pushes it when asked", async () => {
    const { actions, calls } = setup(() => null);

    actions.openCommitMenu("bbbbbbbbbbbbbbbb", false, { left: 1, top: 2 });
    actions.menu()?.run("create_tag");
    expect(actions.popover()).toMatchObject({ kind: "create_tag", at: "bbbbbbbbbbbbbbbb", remote: "origin" });
    const problem = await actions.submitCreateTag({ name: "v1", message: "Release", push: true });

    expect(problem).toBeUndefined();
    expect(calls[0]).toEqual({ cmd: "create_tag", args: { path: "/r", name: "v1", at: "bbbbbbbbbbbbbbbb", message: "Release" } });
    const pushed = calls.find((call) => call.cmd === "push_tag");
    expect(pushed?.args).toMatchObject({ path: "/r", remote: "origin", name: "v1" });
    expect(actions.popover()).toBeUndefined();
  });

  it("keeps the tag form open and returns the reason when the name is taken", async () => {
    const { actions } = setup((call) => {
      if (call.cmd === "create_tag") throw rejection("invalid_request", "Invalid request: a tag named v1 already exists");
      return null;
    });

    actions.openCreateBranch({ left: 0, top: 0 });
    actions.openRefMenu({ kind: "tag", name: "v0", startPoint: "refs/tags/v0" }, { left: 1, top: 2 });
    actions.menu()?.run("create_tag");
    const problem = await actions.submitCreateTag({ name: "v1", message: null, push: false });

    expect(problem).toBe("Invalid request: a tag named v1 already exists");
    expect(actions.popover()?.kind).toBe("create_tag");
  });

  it("confirms deleting a tag locally and from the remote separately", async () => {
    const { actions, calls } = setup(() => null);
    const tag = { kind: "tag", name: "v1", startPoint: "refs/tags/v1" } as const;

    actions.openRefMenu(tag, { left: 1, top: 2 });
    actions.menu()?.run("delete_tag");
    expect(actions.dialog()?.copy.title).toBe("Delete tag v1?");
    await actions.dialog()?.run(false);
    expect(calls[0]).toEqual({ cmd: "delete_tag", args: { path: "/r", name: "v1" } });

    actions.openRefMenu(tag, { left: 1, top: 2 });
    actions.menu()?.run("delete_remote_tag");
    expect(actions.dialog()?.copy.title).toBe("Delete v1 from origin?");
    await actions.dialog()?.run(false);
    expect(calls.find((call) => call.cmd === "delete_remote_tag")?.args).toMatchObject({ path: "/r", remote: "origin", name: "v1" });
  });

  it("pushes a tag to the default remote from the tag menu", async () => {
    const { actions, calls } = setup(() => null);

    actions.openRefMenu({ kind: "tag", name: "v1", startPoint: "refs/tags/v1" }, { left: 1, top: 2 });
    actions.menu()?.run("push_tag");
    await settle();

    expect(calls[0]?.cmd).toBe("push_tag");
    expect(calls[0]?.args).toMatchObject({ remote: "origin", name: "v1" });
  });

  it("opens the drop menu with a fast-forward preview and runs the chosen integration", async () => {
    const { actions, calls } = setup((call) => (call.cmd === "integration_preview" ? previewOf(3, 0) : "completed"));

    await actions.openDropMenu(feature, { kind: "local_branch", name: "main", remoteName: undefined, startPoint: "def" }, { left: 1, top: 2 });

    const menu = actions.menu();
    expect(menu?.title).toEqual(["Drop ", { ref: "feature" }, " on ", { ref: "main" }]);
    expect(calls[0]?.args).toEqual({ path: "/r", base: null, other: "feature" });
    menu?.run("fast_forward");
    await settle();
    expect(calls.find((call) => call.cmd === "fast_forward")?.args).toEqual({ path: "/r", branch: "main", target: "feature" });
  });

  it("explains a drop that has no integration instead of opening a menu", async () => {
    const { actions, session } = setup(() => null);

    await actions.openDropMenu({ kind: "tag", name: "v1", startPoint: "x" }, feature, { left: 1, top: 2 });

    expect(actions.menu()).toBeUndefined();
    expect(session.notice()).toBe("That drop offers no integration");
  });
});

describe("phase 3b actions", () => {
  it("pulls with the effective default mode", async () => {
    const { actions, calls } = setup(() => null, snapshot(), undefined);
    const rebasing = createRepoActions(testSession("/r", snapshot()), { selectedSha: () => undefined, onSelectionGone: () => undefined, pullMode: () => "rebase", offline: () => false, inspectStash: () => undefined, undoEntry: () => undefined });

    await rebasing.pullDefault();
    await actions.pullDefault();

    expect(calls.filter((call) => call.cmd === "pull").map((call) => call.args.mode)).toEqual(["rebase", "fast_forward_or_merge"]);
  });

  it("publishes to the chosen remote as a tracked operation and states it", async () => {
    const { actions, calls } = setup(() => null);

    await actions.publish("backup");

    const publish = calls.find((call) => call.cmd === "publish");
    expect(publish?.args).toMatchObject({ path: "/r", remote: "backup" });
    expect(actions.sync()).toMatchObject({ kind: "done", outcome: "Published main to backup", next: undefined });
  });

  it("auto-fetches without prompting and reports success", async () => {
    const { actions, calls } = setup(() => null);

    await actions.autoFetch();

    expect(calls.find((call) => call.cmd === "fetch")?.args).toMatchObject({ interactive: false, prune: false });
    expect(actions.autoFetchPause()).toBeUndefined();
  });

  it("pauses auto-fetch with the reason in state, not a toast, when an auto-fetch fails, and keeps the auth state", async () => {
    const { actions, session } = setup((call) => {
      if (call.cmd === "fetch") throw rejection("auth_failed", "Authentication failed for origin");
      return null;
    });

    await actions.autoFetch();

    expect(actions.autoFetchPause()).toBe("Auto-fetch failed: authentication failed");
    expect(session.notice()).toBeUndefined();
    expect(actions.sync()).toMatchObject({ kind: "failed", message: "auth failed for origin" });
  });

  it("pauses with the shared concise cause when an auto-fetch fails for another reason", async () => {
    const { actions, session } = setup((call) => {
      if (call.cmd === "fetch") throw rejection("internal", "git fetch failed", "\nfatal: unable to access 'https://host/r.git/': Could not resolve host\n");
      return null;
    });

    await actions.autoFetch();

    expect(actions.autoFetchPause()).toBe("Auto-fetch failed: See Activity for details");
    expect(session.notice()).toBeUndefined();
  });

  it("does not pause when the user cancels the auto-fetch", async () => {
    const { actions } = setup((call) => {
      if (call.cmd === "fetch") throw rejection("cancelled", "Cancelled");
      return null;
    });

    await actions.autoFetch();

    expect(actions.autoFetchPause()).toBeUndefined();
  });

  it("stops auto-fetching while paused, and a successful manual fetch clears the pause and resumes it", async () => {
    let failing = true;
    const { actions, calls } = setup((call) => {
      if (call.cmd === "fetch" && failing) throw rejection("internal", "git fetch failed");
      return null;
    });
    const fetches = () => calls.filter((call) => call.cmd === "fetch").length;

    await actions.autoFetch();
    await actions.autoFetch();
    expect(fetches()).toBe(1);
    expect(actions.autoFetchPause()).toBe("Auto-fetch failed: See Activity for details");

    await actions.fetchAll();
    expect(fetches()).toBe(2);
    expect(actions.autoFetchPause()).toBe("Auto-fetch failed: See Activity for details");

    failing = false;
    await actions.fetchAll();
    expect(actions.autoFetchPause()).toBeUndefined();

    await actions.autoFetch();
    expect(fetches()).toBe(4);
  });

  it("skips the auto-fetch when there are no remotes or an operation is in progress", async () => {
    const none = setup(() => null, snapshot({ remotes: [] }));
    const busy = setup(() => null, snapshot({ operation: "merge" }));

    await none.actions.autoFetch();
    await busy.actions.autoFetch();
    expect(none.actions.autoFetchPause()).toBeUndefined();
    expect(busy.actions.autoFetchPause()).toBeUndefined();
    expect(none.calls.some((call) => call.cmd === "fetch")).toBe(false);
    expect(busy.calls.some((call) => call.cmd === "fetch")).toBe(false);
  });

  it("undoes an operation by id and refreshes, or reports the refusal", async () => {
    const ok = setup(() => "Moved main back to abc1234");
    await ok.actions.undo(7);
    expect(ok.calls.find((call) => call.cmd === "undo_last")?.args).toEqual({ path: "/r", id: 7 });
    expect(ok.names()).toContain("repo_open");

    const refused = setup((call) => {
      if (call.cmd === "undo_last") throw rejection("invalid_request", "Invalid request: HEAD is no longer where the operation left it. Nothing was changed");
      return null;
    });
    await refused.actions.undo(7);
    expect(refused.session.notice()).toBe("Undo last failed: HEAD is no longer where the operation left it");
  });

  it("asks for confirmation that states the consequence before undoing a force push, and runs the undo only when confirmed", async () => {
    const scope = "Undo force push: force-pushes origin/main back to f86d53a with a lease on e2b1c09, so it is refused if the remote moved since";
    const forcePush = { id: 7, operation: "Force push", local: true, ok: true, undo: { kind: "available", scope } } as ActivityEntry;
    const { actions, calls } = setup(() => "Restored refs/heads/main on origin to f86d53a", snapshot(), undefined, () => undefined, [forcePush]);

    await actions.undo(7);

    expect(calls).toEqual([]);
    const dialog = actions.dialog();
    expect(dialog?.copy.title).toBe("Undo the force push?");
    expect(dialog?.copy.lead).toBe(scope);
    await dialog?.run(false);
    expect(calls.find((call) => call.cmd === "undo_last")?.args).toEqual({ path: "/r", id: 7 });
  });

  it("drops a selected commit that the undo removed from the graph, and keeps one that is still in it", async () => {
    const searched: unknown[] = [];
    const searchRows = (rows: number[]) => (call: Call) => {
      if (call.cmd !== "search_commits") return null;
      searched.push(call.args);
      return { total: 3, rows };
    };
    let gone = 0;
    const undone = setup(searchRows([]), snapshot(), "abc1234", () => (gone += 1));
    await undone.actions.undo(7);
    expect(searched).toEqual([{ path: "/r", query: "sha:abc1234" }]);
    expect(gone).toBe(1);

    const kept = setup(searchRows([1]), snapshot(), "abc1234", () => (gone += 1));
    await kept.actions.undo(7);
    expect(gone).toBe(1);

    const unselected = setup(searchRows([]), snapshot(), undefined, () => (gone += 1));
    await unselected.actions.undo(7);
    expect(unselected.names()).not.toContain("search_commits");
    expect(gone).toBe(1);
  });

  describe("deleting a tag with its copy on origin", () => {
    const tag = { kind: "tag", name: "v1", startPoint: "refs/tags/v1" } as const;
    const open = (actions: ReturnType<typeof setup>["actions"]) => {
      actions.openRefMenu(tag, { left: 1, top: 2 });
      actions.menu()?.run("delete_tag");
    };

    it("defaults to also deleting the tag from origin and names what each choice does", () => {
      const { actions } = setup(() => null);

      open(actions);

      expect(actions.dialog()?.copy.option).toMatchObject({ label: "Also delete v1 from origin", checked: true });
      expect(actions.dialog()?.copy.option?.disabledReason).toBeUndefined();
      expect(actions.dialog()?.copy.option?.detail.on).toBe("origin loses v1 for everyone who fetches from it. A branch named v1 is not touched.");
      expect(actions.dialog()?.copy.option?.detail.off).toBe("The copy on origin stays until you delete it there too.");
    });

    it("deletes locally and from origin through one operation on the exact tag name", async () => {
      const { actions, calls } = setup((call) => (call.cmd === "delete_tag_everywhere" ? { kind: "deleted", remote: "origin" } : null));

      open(actions);
      await actions.dialog()?.run(true);

      const sent = calls.find((call) => call.cmd === "delete_tag_everywhere");
      expect(sent?.args).toMatchObject({ path: "/r", remote: "origin", name: "v1" });
      expect(calls.some((call) => call.cmd === "delete_tag" || call.cmd === "delete_remote_tag")).toBe(false);
      expect(actions.sync()).toMatchObject({ kind: "done", outcome: "Deleted tag v1 and its copy on origin" });
    });

    it("deletes only the local tag when the option is cleared", async () => {
      const { actions, calls } = setup(() => null);

      open(actions);
      await actions.dialog()?.run(false);

      expect(calls.filter((call) => call.cmd === "delete_tag").map((call) => call.args)).toEqual([{ path: "/r", name: "v1" }]);
      expect(calls.some((call) => call.cmd === "delete_tag_everywhere")).toBe(false);
    });

    it.each([
      [{ kind: "no_remote", remote: "origin" }, "Deleted tag v1 locally. There is no origin remote, so nothing was deleted there."],
      [{ kind: "absent_on_remote", remote: "origin" }, "Deleted tag v1 locally. origin has no tag v1, so nothing was deleted there."],
      [{ kind: "remote_failed", remote: "origin", reason: "the remote rejected the deletion" }, "Deleted tag v1 locally, but origin kept its copy: the remote rejected the deletion"],
    ])("reports %j accurately", async (outcome, message) => {
      const { actions, session } = setup((call) => (call.cmd === "delete_tag_everywhere" ? outcome : null));

      open(actions);
      await actions.dialog()?.run(true);

      expect(session.notice()).toBe(message);
      expect(actions.sync().kind).toBe("idle");
    });

    it("reports a failure of the operation itself without claiming a deletion", async () => {
      const { actions, session } = setup((call) => {
        if (call.cmd === "delete_tag_everywhere") throw rejection("invalid_request", "there is no tag v1");
        return null;
      });

      open(actions);
      await actions.dialog()?.run(true);

      expect(session.notice()).toBe("Delete tag failed: there is no tag v1");
    });

    it("disables the option with the reason when the repository has no origin", () => {
      const { actions } = setup(() => null, snapshot({ remotes: ["backup"] }));

      open(actions);

      expect(actions.dialog()?.copy.option).toMatchObject({ checked: false, disabledReason: "This repository has no origin remote" });
    });
  });

  it("opens the create tag, rename, and delete flows used by the palette", () => {
    const { actions } = setup(() => null);

    actions.openRenameBranch("feature", { left: 1, top: 2 });
    expect(actions.popover()).toMatchObject({ kind: "rename_branch", name: "feature" });
    actions.openCreateBranchAt("abc1234", { left: 1, top: 2 });
    expect(actions.popover()).toMatchObject({ kind: "create_branch", at: "abc1234", atLabel: "abc1234" });
    actions.deleteLocalTag("v1");
    expect(actions.dialog()?.copy.title).toContain("v1");
    actions.deleteTagOnRemote("v1");
    expect(actions.dialog()?.copy.title).toContain("origin");
  });
});

const dirty = () => snapshot({ counts: { ...counts, modified: 2 } });
const later = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("fetch and prune", () => {
  it("fetches with prune from the fetch menu and the plain fetch never prunes", async () => {
    const { actions, calls } = setup(() => null);

    actions.openFetchMenu({ left: 0, top: 0 });
    actions.menu()?.run("fetch_prune");
    await later();
    actions.openFetchMenu({ left: 0, top: 0 });
    actions.menu()?.run("fetch");
    await later();

    expect(calls.filter((call) => call.cmd === "fetch").map((call) => call.args.prune)).toEqual([true, false]);
  });

  it("disables fetch while offline and does not auto-fetch", async () => {
    offline = true;
    const { actions, calls } = setup(() => null);

    actions.openFetchMenu({ left: 0, top: 0 });
    const fetch = actions.menu()?.entries.find((entry) => entry.kind === "item" && entry.id === "fetch");
    expect(fetch).toMatchObject({ disabledReason: "You are offline" });
    await actions.autoFetch();
    expect(actions.autoFetchPause()).toBeUndefined();
    expect(calls.some((call) => call.cmd === "fetch")).toBe(false);
  });
});

describe("pull with a dirty working tree", () => {
  it("pulls without stashing when the tree is clean", async () => {
    const { actions, names } = setup(() => "updated");

    await actions.pull("rebase");

    expect(names()).toContain("pull");
    expect(names()).not.toContain("pull_with_autostash");
    expect(actions.notices()).toEqual([]);
  });

  it("stashes and restores around the pull and says so until dismissed", async () => {
    const { actions, calls } = setup((call) => (call.cmd === "pull_with_autostash" ? { outcome: "updated", stash: { kind: "restored" } } : null), dirty());

    await actions.pull("rebase");

    expect(calls.find((call) => call.cmd === "pull_with_autostash")?.args).toMatchObject({ path: "/r", mode: "rebase" });
    expect(calls.some((call) => call.cmd === "pull")).toBe(false);
    expect(actions.notices()).toMatchObject([{ text: "Your changes were stashed and restored", actions: [] }]);
    actions.dismissNotice(actions.notices()[0]?.id ?? "");
    expect(actions.notices()).toEqual([]);
  });

  it("keeps the notice with Apply and Pop when the changes stay in the stash, and each acts on that stash", async () => {
    const kept = { outcome: "conflicts", stash: { kind: "kept", reference: "stash@{2}", sha: "abc123", reason: "pull_conflicts" } };
    const { actions, calls } = setup((call) => (call.cmd === "pull_with_autostash" ? kept : "applied"), dirty());

    await actions.pull("fast_forward_or_merge");

    const notice = actions.notices()[0];
    expect(notice?.text).toBe("Your changes are kept in stash@{2}");
    expect(notice?.detail).toBe("The pull stopped on conflicts. Your changes come back when you complete or abort it.");
    expect(notice?.actions.map((action) => action.label)).toEqual(["Apply", "Pop"]);
    await notice?.actions[1]?.run();
    expect(calls.find((call) => call.cmd === "stash_pop")?.args).toEqual({ path: "/r", index: 2, sha: "abc123" });
    expect(actions.notices()).toEqual([]);
  });

  describe("a pull that stopped on conflicts with the changes kept in the stash", () => {
    const stashes = [{ index: 2, sha: "abc123", base_sha: "b", author_name: "Ada", author_email: "a@example.test", message: "On main: YForge: auto-stash before pulling origin/main", time: 1 }];
    const resting = () => snapshot({ counts: { ...counts, modified: 2 }, operation: "merge", operation_detail: { current: "main", incoming: "origin/main", message: "Merge", step: null, resolved: [] }, stashes });
    const kept = { outcome: "conflicts", stash: { kind: "kept", reference: "stash@{2}", sha: "abc123", reason: "pull_conflicts" } };

    async function pulled(outcomeOf: (cmd: string) => unknown) {
      const made = setup((call) => (call.cmd === "pull_with_autostash" ? kept : (outcomeOf(call.cmd) ?? null)), resting());
      await made.actions.pull("fast_forward_or_merge");
      return made;
    }

    it("pops that stash when the operation completes and dismisses the notice", async () => {
      const { actions, calls, session } = await pulled((cmd) => (cmd === "operation_continue" ? "completed" : cmd === "stash_pop" ? "applied" : undefined));

      await actions.continueOperation(null);

      expect(calls.find((call) => call.cmd === "stash_pop")?.args).toEqual({ path: "/r", index: 2, sha: "abc123" });
      expect(actions.notices()).toEqual([]);
      expect(session.notice()).toBe("Restored your stashed changes.");
    });

    it("pops that stash after the operation is aborted", async () => {
      const { actions, calls } = await pulled((cmd) => (cmd === "stash_pop" ? "applied" : undefined));

      actions.abortOperation();
      await actions.dialog()?.run(false);
      await new Promise((resolve) => setTimeout(resolve, 20));

      expect(calls.some((call) => call.cmd === "operation_abort")).toBe(true);
      expect(calls.find((call) => call.cmd === "stash_pop")?.args).toEqual({ path: "/r", index: 2, sha: "abc123" });
      expect(actions.notices()).toEqual([]);
    });

    it("keeps the stash while the next step is still in conflict", async () => {
      const { actions, calls } = await pulled((cmd) => (cmd === "operation_continue" ? "conflicts" : undefined));

      await actions.continueOperation(null);

      expect(calls.some((call) => call.cmd === "stash_pop")).toBe(false);
      expect(actions.notices()[0]?.text).toBe("Your changes are kept in stash@{2}");
    });

    it("leaves the stash alone once the user dismissed the notice", async () => {
      const { actions, calls } = await pulled((cmd) => (cmd === "operation_continue" ? "completed" : undefined));

      actions.dismissNotice(actions.notices()[0]?.id ?? "");
      await actions.continueOperation(null);

      expect(calls.some((call) => call.cmd === "stash_pop")).toBe(false);
    });

    it("reports a restore that conflicts and keeps the stash", async () => {
      const { actions, session } = await pulled((cmd) => (cmd === "operation_continue" ? "completed" : cmd === "stash_pop" ? "conflicts" : undefined));

      await actions.continueOperation(null);

      expect(session.notice()).toBe("The stash applied with conflicts and was kept");
    });
  });

  it("still reports a conflicting or up-to-date pull", async () => {
    const stash = { kind: "none" };
    const { actions, session } = setup(() => ({ outcome: "up_to_date", stash }), dirty());

    await actions.pull("fast_forward_or_merge");

    expect(actions.sync()).toMatchObject({ kind: "done", outcome: "main is up to date with origin/main" });
    expect(session.notice()).toBeUndefined();
    expect(actions.notices()).toEqual([]);
  });
});

describe("stash and switch", () => {
  it("offers to restore the changes stashed when the user left this branch, and restores them", async () => {
    const recorded = [{ branch: "main", sha: "s1", message: "On main: wip", created_at: 5, index: 0 }];
    const { actions, calls } = setup((call) => (call.cmd === "switch_stashes" ? recorded : call.cmd === "switch_stash_restore" ? "applied" : null));

    await actions.offerSwitchStashes();

    const notice = actions.notices()[0];
    expect(notice?.text).toBe("Restore the changes stashed when you left main?");
    expect(notice?.detail).toBe("On main: wip");
    expect(notice?.actions.map((action) => action.label)).toEqual(["Restore", "Keep in stash"]);
    await notice?.actions[0]?.run();
    expect(calls.find((call) => call.cmd === "switch_stash_restore")?.args).toEqual({ path: "/r", branch: "main", sha: "s1" });
    expect(actions.notices()).toEqual([]);
  });

  it("keeps the changes in the stash and forgets the prompt on Keep in stash", async () => {
    const recorded = [{ branch: "main", sha: "s1", message: "wip", created_at: 5, index: 0 }];
    const { actions, calls } = setup((call) => (call.cmd === "switch_stashes" ? recorded : null));

    await actions.offerSwitchStashes();
    await actions.notices()[0]?.actions[1]?.run();

    expect(calls.find((call) => call.cmd === "switch_stash_dismiss")?.args).toEqual({ path: "/r", branch: "main", sha: "s1" });
    expect(calls.some((call) => call.cmd === "switch_stash_restore")).toBe(false);
    expect(actions.notices()).toEqual([]);
  });

  it("reports a conflicting restore and asks once per recorded stash", async () => {
    const recorded = [{ branch: "main", sha: "s1", message: "wip", created_at: 5, index: 0 }];
    const { actions, session } = setup((call) => (call.cmd === "switch_stashes" ? recorded : call.cmd === "switch_stash_restore" ? "conflicts" : null));

    await actions.offerSwitchStashes();
    await actions.offerSwitchStashes();
    expect(actions.notices()).toHaveLength(1);
    await actions.notices()[0]?.actions[0]?.run();

    expect(session.notice()).toMatch(/applied with conflicts/);
  });

  it("asks nothing when no stash was recorded or HEAD is detached", async () => {
    const { actions, names } = setup(() => []);
    await actions.offerSwitchStashes();
    expect(actions.notices()).toEqual([]);

    const detached = setup(() => [], snapshot({ head: { kind: "detached", sha: "a" } as never }));
    await detached.actions.offerSwitchStashes();
    expect(detached.names()).not.toContain("switch_stashes");
    expect(names()).toContain("switch_stashes");
  });
});

describe("remote branches", () => {
  it("confirms before deleting a remote branch, then deletes it through the sync runner", async () => {
    const { actions, calls } = setup(() => null);

    actions.openRefMenu({ kind: "remote_branch", name: "origin/remote-only", startPoint: "a" }, { left: 0, top: 0 });
    actions.menu()?.run("delete_remote");

    expect(actions.dialog()?.copy.title).toBe("Delete origin/remote-only from origin?");
    expect(calls.some((call) => call.cmd === "delete_remote_branch")).toBe(false);
    await actions.dialog()?.run(false);
    expect(calls.find((call) => call.cmd === "delete_remote_branch")?.args).toMatchObject({ path: "/r", remote: "origin", name: "remote-only" });
    expect(actions.sync()).toEqual({ kind: "idle" });
  });

  it("stops the bulk delete after cancelling the running branch deletion", async () => {
    let cancelDelete: (error: unknown) => void = () => undefined;
    const { actions, calls, session } = setup(({ cmd }) => {
      if (cmd === "delete_remote_branch") return new Promise((_resolve, reject) => { cancelDelete = reject; });
      if (cmd === "operation_cancel") cancelDelete(rejection("cancelled", "The operation was cancelled"));
      return true;
    });

    actions.deleteRemoteBranches(["origin/main", "origin/remote-only"]);
    const done = actions.dialog()!.run(false);
    actions.cancelSync();
    await done;

    const deletion = calls.filter(({ cmd }) => cmd === "delete_remote_branch");
    expect(deletion).toHaveLength(1);
    expect(calls.find(({ cmd }) => cmd === "operation_cancel")?.args.id).toBe(deletion[0]?.args.id);
    expect(session.notice()).toContain("Deleted 0 of 2 remote branches");
  });

  it("deletes the remote branch of a local branch from the local branch's menu", async () => {
    const { actions, calls } = setup(() => null);

    actions.openRefMenu({ kind: "local_branch", name: "main", remoteName: "origin/main", startPoint: "a" }, { left: 0, top: 0 });
    actions.menu()?.run("delete_remote");
    await actions.dialog()?.run(false);

    expect(calls.find((call) => call.cmd === "delete_remote_branch")?.args).toMatchObject({ remote: "origin", name: "main" });
  });

  it("deletes a local branch and its remote branch together after one confirmation naming both", async () => {
    const lost = { count: 1, commits: [{ sha: "aaaaaaa1234", summary: "Topic work" }] };
    const { actions, names, calls } = setup((call) => (call.cmd === "branch_delete_preview" ? lost : null), snapshot({ remote_branches: ["origin/feature"] }));

    actions.openRefMenu({ kind: "local_branch", name: "feature", remoteName: "origin/feature", startPoint: "a" }, { left: 0, top: 0 });
    actions.menu()?.run("delete_both");
    await later();

    expect(actions.dialog()?.copy.title).toBe("Delete feature and origin/feature?");
    expect(actions.dialog()?.copy.names).toEqual(["aaaaaaa Topic work"]);
    await actions.dialog()?.run(false);
    const order = names().filter((name) => name === "delete_branch" || name === "delete_remote_branch");
    expect(order).toEqual(["delete_branch", "delete_remote_branch"]);
    expect(calls.find((call) => call.cmd === "delete_branch")?.args).toMatchObject({ name: "feature", force: true });
  });

  it("does not touch the remote when the local deletion fails", async () => {
    const { actions, names, session } = setup((call) => {
      if (call.cmd === "delete_branch") throw rejection("invalid_request", "Cannot delete");
      return call.cmd === "branch_delete_preview" ? noLoss : null;
    }, snapshot({ remote_branches: ["origin/feature"] }));

    actions.openRefMenu({ kind: "local_branch", name: "feature", remoteName: "origin/feature", startPoint: "a" }, { left: 0, top: 0 });
    actions.menu()?.run("delete_both");
    await later();
    await actions.dialog()?.run(false);

    expect(names()).not.toContain("delete_remote_branch");
    expect(session.notice()).toBe("Delete branch failed: Cannot delete");
  });
});

describe("upstream and Push to…", () => {
  it("sets and unsets an upstream through the branch commands", async () => {
    const { actions, calls } = setup(() => null);

    actions.openRefMenu({ kind: "local_branch", name: "feature", remoteName: undefined, startPoint: "a" }, { left: 1, top: 2 });
    actions.menu()?.run("set_upstream");
    expect(actions.popover()).toMatchObject({ kind: "set_upstream", branch: "feature", anchor: { left: 1, top: 2 } });
    await actions.setUpstream("feature", "origin/remote-only");
    await actions.unsetUpstream();

    expect(calls.filter((call) => call.cmd === "set_upstream").map((call) => call.args)).toEqual([
      { path: "/r", branch: "feature", upstream: "origin/remote-only" },
      { path: "/r", branch: "main", upstream: null },
    ]);
    expect(actions.popover()).toBeUndefined();
  });

  it("opens the upstream form for the checked-out branch from the branch menu", () => {
    const { actions } = setup(() => null);

    actions.openBranchPicker({ left: 4, top: 5 });
    actions.menu()?.run("set_upstream");

    expect(actions.popover()).toMatchObject({ kind: "set_upstream", branch: "main" });
  });

  it("pushes the current branch to a chosen remote and name with the set-upstream choice", async () => {
    const { actions, calls } = setup(() => null);

    actions.openPushTo({ left: 0, top: 0 });
    expect(actions.popover()).toMatchObject({ kind: "push_to" });
    await actions.pushTo({ remote: "origin", name: "topic", set_upstream: true, skip_hooks: [] });

    expect(calls.find((call) => call.cmd === "push_to")?.args).toMatchObject({ path: "/r", target: { remote: "origin", name: "topic", set_upstream: true, skip_hooks: [] } });
    expect(actions.popover()).toBeUndefined();
    expect(actions.sync()).toMatchObject({ kind: "done", outcome: "Pushed main to origin/topic", next: undefined });
  });

  it("explains a rejected Push to… instead of offering a force", async () => {
    const { actions, session } = setup((call) => {
      if (call.cmd === "push_to") throw rejection("push_rejected", "The remote rejected the push");
      return null;
    });

    await actions.pushTo({ remote: "origin", name: "main", set_upstream: false, skip_hooks: [] });

    expect(session.notice()).toBe("Push to failed: the remote rejected the push");
    expect(actions.dialog()).toBeUndefined();
  });

  it("forwards the confirmed optional hooks of one Push to… and closes the form even when the push fails", async () => {
    const { actions, calls } = setup((call) => {
      if (call.cmd === "push_to") throw rejection("git_failed", "pre-push refused the push");
      return null;
    });

    actions.openPushTo({ left: 0, top: 0 });
    await actions.pushTo({ remote: "origin", name: "main", set_upstream: false, skip_hooks: ["push-lint"] });

    expect(calls.find((call) => call.cmd === "push_to")?.args).toMatchObject({ target: { skip_hooks: ["push-lint"] } });
    expect(actions.popover()).toBeUndefined();
  });

  it("lists every local branch in the branch picker with the checked-out one marked, and switches on selection", async () => {
    const { actions, calls } = setup(() => ({ auto_stash: "none" }));

    actions.openBranchPicker({ left: 0, top: 0 });
    const entries = actions.menu()?.entries ?? [];
    const checkout = entries.filter((entry) => entry.kind === "item" && entry.id.startsWith("checkout:"));
    expect(checkout.map((entry) => (entry.kind === "item" ? [entry.id, entry.disabledReason, entry.icon] : []))).toEqual([
      ["checkout:main", "Already checked out", "check"],
      ["checkout:feature", undefined, "local"],
    ]);
    expect(entries.some((entry) => entry.kind === "item" && entry.id === "unset_upstream")).toBe(true);
    actions.menu()?.run("checkout:feature");
    await later();

    expect(calls.find((call) => call.cmd === "checkout")?.args).toMatchObject({ target: { kind: "local_branch", name: "feature" } });
  });
});

describe("stash rename and inspect", () => {
  const stash: StashEntry = { index: 1, sha: "s1", base_sha: null, author_name: "Yui", author_email: "a@example.test", message: "On main: wip", time: 1 };

  it("opens the rename form and renames through the stash command", async () => {
    const { actions, calls } = setup(() => null);

    actions.openStashMenu(stash, { left: 0, top: 0 });
    actions.menu()?.run("rename_stash");
    expect(actions.popover()).toMatchObject({ kind: "rename_stash", stash });
    await actions.renameStash(stash, "better name");

    expect(calls.find((call) => call.cmd === "stash_rename")?.args).toEqual({ path: "/r", index: 1, sha: "s1", message: "better name" });
    expect(actions.popover()).toBeUndefined();
  });

  it("hands the stash to the inspector", () => {
    const { actions } = setup(() => null);

    actions.openStashMenu(stash, { left: 0, top: 0 });
    actions.menu()?.run("inspect");

    expect(inspected).toEqual(["s1"]);
  });
});

describe("authentication failure fix", () => {
  const failing = (remoteUrl: string) =>
    setup((call) => {
      if (call.cmd === "fetch") throw rejection("auth_failed", "Authentication failed for origin", "fatal");
      return call.cmd === "remotes_list" ? [{ name: "origin", fetch_url: remoteUrl, push_url: null }] : null;
    });

  it("points an SSH remote at the SSH key setting", async () => {
    const { actions } = failing("git@github.com:o/r.git");

    await actions.fetchAll();

    expect(actions.sync()).toMatchObject({ kind: "failed", fix: { section: "git", label: "Choose an SSH key" } });
  });

  it("points an HTTPS remote at the repository's remotes", async () => {
    const { actions } = failing("https://github.com/o/r.git");

    await actions.fetchAll();

    expect(actions.sync()).toMatchObject({ kind: "failed", fix: { section: "repository" } });
  });
});

describe("commit menu with a multi-selection", () => {
  it("titles the menu with the selection size and disables single-commit verbs", () => {
    const { actions } = setup(() => null);

    actions.openCommitMenu("a1", false, { left: 0, top: 0 }, ["a1", "b2", "c3"]);

    expect(actions.menu()?.title).toEqual(["3 commits selected"]);
    const cherry = actions.menu()?.entries.find((entry) => entry.kind === "item" && entry.id === "cherry_pick");
    expect(cherry).toMatchObject({ disabledReason: "Select a single commit" });
  });
});

describe("commit menu on a row with refs", () => {
  const tick = () => new Promise((resolve) => setTimeout(resolve, 10));
  const idsOf = (actions: ReturnType<typeof setup>["actions"]) => (actions.menu()?.entries ?? []).flatMap((entry) => (entry.kind === "item" ? [entry.id] : []));
  const refs = (...entries: Array<[string, "local_branch" | "remote_branch" | "tag", boolean?]>) => entries.map(([name, kind, is_head]) => ({ name, kind, is_head: is_head ?? false }));

  it("opens the branch menu of the checked-out branch on its tip, runs a branch action, and still runs a commit action", async () => {
    const { actions, calls } = setup(
      (call) => (call.cmd === "commit_details" ? { sha: "bbbbbbbb", summary: "", body: "", author: {}, committer: {}, parents: ["aaaaaaaa"], refs: [], files: [] } : null),
      snapshot({ head: { kind: "branch", name: "main", sha: "bbbbbbbb" } }),
    );

    actions.openCommitMenu("bbbbbbbb", false, { left: 1, top: 2 }, ["bbbbbbbb"], { refs: refs(["feature", "local_branch"], ["main", "local_branch", true]) });
    expect(idsOf(actions)).toEqual(expect.arrayContaining(["checkout", "merge", "rename", "edit_message", "squash", "recompose", "cherry_pick"]));
    expect(actions.menu()?.entries.find((entry) => entry.kind === "item" && entry.id === "checkout")).toMatchObject({ disabledReason: "Already checked out" });

    actions.menu()?.run("rename");
    expect(actions.popover()).toMatchObject({ kind: "rename_branch", name: "main" });

    actions.openCommitMenu("bbbbbbbb", false, { left: 1, top: 2 }, ["bbbbbbbb"], { refs: refs(["main", "local_branch", true]) });
    actions.menu()?.run("recompose");
    await tick();
    expect(calls.find((call) => call.cmd === "commit_details")?.args).toEqual({ path: "/r", sha: "bbbbbbbb" });
    expect(actions.history()).toEqual({ kind: "recompose", base: "aaaaaaaa", head: "bbbbbbbb" });
  });

  it("uses another local branch on an old commit instead of attaching the checked-out branch to it", () => {
    const { actions } = setup(() => null);

    actions.openCommitMenu("bbbbbbbb", false, { left: 1, top: 2 }, ["bbbbbbbb"], { refs: refs(["v1", "tag"], ["origin/feature", "remote_branch"], ["feature", "local_branch"]) });

    const entries = actions.menu()?.entries ?? [];
    expect(entries.find((entry) => entry.kind === "item" && entry.id === "checkout")).toMatchObject({ label: ["Checkout ", { ref: "feature" }] });
    expect(entries.find((entry) => entry.kind === "item" && entry.id === "merge")).toMatchObject({ label: ["Merge ", { ref: "feature" }, " into ", { ref: "main" }] });
    expect(entries.find((entry) => entry.kind === "item" && entry.id === "edit_message")).toMatchObject({ disabledReason: "Check out feature to edit its latest commit message" });
  });

  it("opens a tag menu for a tag-only row and runs its action against the tag", async () => {
    const { actions, calls } = setup(() => null);

    actions.openCommitMenu("bbbbbbbb", false, { left: 1, top: 2 }, ["bbbbbbbb"], { refs: refs(["v1", "tag"]) });
    expect(idsOf(actions)).toEqual(expect.arrayContaining(["push_tag", "delete_tag", "squash"]));
    actions.menu()?.run("push_tag");
    await tick();
    expect(calls.find((call) => call.cmd === "push_tag")?.args).toMatchObject({ remote: "origin", name: "v1" });
  });

  it("keeps the plain commit menu for a row without refs, with Squash shown and disabled", () => {
    const { actions } = setup(() => null);

    actions.openCommitMenu("bbbbbbbb", false, { left: 1, top: 2 }, ["bbbbbbbb"], { refs: [] });

    expect(idsOf(actions)).toEqual(["cherry_pick", "revert", "create_branch", "create_tag", "copy_sha", "reset", "edit_author", "edit_history", "squash", "recompose"]);
    expect(actions.menu()?.entries.find((entry) => entry.kind === "item" && entry.id === "squash")).toMatchObject({ disabledReason: "Select two or more commits to squash" });
  });

  it("ignores the refs of the row for a multi-selection and keeps its squash and single-commit reasons", () => {
    const { actions } = setup(() => null);

    actions.openCommitMenu("bbbbbbbb", false, { left: 1, top: 2 }, ["bbbbbbbb", "dddddddd"], { refs: refs(["main", "local_branch", true]), squashReason: "The selected commits are not one contiguous run of the current branch" });

    expect(idsOf(actions)).not.toContain("checkout");
    expect(actions.menu()?.entries.find((entry) => entry.kind === "item" && entry.id === "cherry_pick")).toMatchObject({ disabledReason: "Select a single commit" });
    expect(actions.menu()?.entries.find((entry) => entry.kind === "item" && entry.id === "squash")).toMatchObject({ disabledReason: "The selected commits are not one contiguous run of the current branch" });
  });
});

describe("stale pull notice", () => {
  it("drops the pull's stash notice when the user switches branch", async () => {
    const { actions } = setup((call) => (call.cmd === "pull_with_autostash" ? { outcome: "updated", stash: { kind: "restored" } } : { auto_stash: "none" }), dirty());

    await actions.pull("rebase");
    expect(actions.notices()).toHaveLength(1);
    actions.checkout({ kind: "local_branch", name: "feature" });
    await later();

    expect(actions.notices()).toEqual([]);
  });
});

describe("history editing entries", () => {
  const details = (parents: string[]) => ({ sha: "bbbbbbbb", summary: "Second", body: "", author: {}, committer: {}, parents, refs: [], files: [] });
  const tick = () => new Promise((resolve) => setTimeout(resolve, 10));

  it("opens the rebase editor from a commit's menu with the commit's parent as the base", async () => {
    const { actions, calls } = setup((call) => (call.cmd === "commit_details" ? details(["aaaaaaaa"]) : null));

    actions.openCommitMenu("bbbbbbbb", false, { left: 1, top: 2 });
    actions.menu()?.run("edit_history");
    await tick();

    expect(calls.find((call) => call.cmd === "commit_details")?.args).toEqual({ path: "/r", sha: "bbbbbbbb" });
    expect(actions.history()).toEqual({ kind: "rebase", base: "aaaaaaaa", from: "bbbbbbbb" });
  });

  it("says so, and opens nothing, when the commit has no parent", async () => {
    const { actions, session } = setup((call) => (call.cmd === "commit_details" ? details([]) : null));

    actions.openCommitMenu("bbbbbbbb", false, { left: 1, top: 2 });
    actions.menu()?.run("edit_history");
    await tick();

    expect(actions.history()).toBeUndefined();
    expect(session.notice()).toBe("bbbbbbb is the root commit, so there is no parent to rebase onto.");
  });

  it("opens the squash dialog for the selected commits and guards single non-HEAD recompose", async () => {
    const { actions, session } = setup((call) => (call.cmd === "commit_details" ? details(["aaaaaaaa"]) : null));

    actions.openCommitMenu("bbbbbbbb", false, { left: 1, top: 2 }, ["bbbbbbbb", "cccccccc"]);
    actions.menu()?.run("squash");
    expect(actions.history()).toEqual({ kind: "squash", shas: ["bbbbbbbb", "cccccccc"] });

    actions.closeHistory();
    expect(actions.history()).toBeUndefined();
    actions.openCommitMenu("bbbbbbbb", false, { left: 1, top: 2 });
    actions.menu()?.run("recompose");
    await tick();
    expect(actions.history()).toBeUndefined();
    expect(session.notice()).toBe("Select commits through HEAD to recompose them");
  });

  it("refuses multi-commit recompose without a pre-validated base and makes no commit_details fan-out", async () => {
    const { actions, calls, session } = setup(() => null);
    actions.openCommitMenu("cccccccc", false, { left: 1, top: 2 }, ["bbbbbbbb", "cccccccc"]);
    actions.menu()?.run("recompose");
    await tick();
    expect(calls.filter((call) => call.cmd === "commit_details")).toEqual([]);
    expect(actions.history()).toBeUndefined();
    expect(session.notice()).toBe("The selected commits could not be verified");
  });

  it("opens recompose with no base so the view can default to the upstream", () => {
    const { actions } = setup(() => null);

    actions.openRecompose(undefined);

    expect(actions.history()).toEqual({ kind: "recompose", base: undefined });
  });

  it("opens multi-commit recompose with pre-validated base and captured head", async () => {
    const head = "cccccccc";
    const { actions } = setup(() => null, snapshot({ head: { kind: "branch", name: "main", sha: head } }));
    const selection = ["bbbbbbbb", head];

    actions.openCommitMenu(head, false, { left: 1, top: 2 }, selection, { recomposeBase: "aaaaaaaa" });
    selection.push("zzzzzzzz");
    actions.menu()?.run("recompose");
    await tick();

    expect(actions.history()).toEqual({ kind: "recompose", base: "aaaaaaaa", head });
  });

  it("passes the squash reason and the root flag of the row to the menu", () => {
    const { actions } = setup(() => null);

    actions.openCommitMenu("bbbbbbbb", false, { left: 1, top: 2 }, ["bbbbbbbb", "dddddddd"], { squashReason: "The selected commits are not one contiguous run of the current branch" });
    const squash = actions.menu()?.entries.find((entry) => entry.kind === "item" && entry.id === "squash");
    expect(squash).toMatchObject({ disabledReason: "The selected commits are not one contiguous run of the current branch" });

    actions.openCommitMenu("bbbbbbbb", false, { left: 1, top: 2 }, ["bbbbbbbb"], { root: true });
    const edit = actions.menu()?.entries.find((entry) => entry.kind === "item" && entry.id === "edit_history");
    expect(edit).toMatchObject({ disabledReason: "The root commit has no parent to rebase onto" });
  });
});

describe("checkout of a branch owned by another worktree", () => {
  const held = snapshot({
    branches: ["main", "feature", "web-model-sort"],
    remote_branches: ["origin/main", "origin/web-model-sort"],
    worktrees: [
      { path: "/r", head: "a", branch: "main", bare: false, locked: false, prunable: false, current: true },
      { path: "/w/my repo", head: "b", branch: "web-model-sort", bare: false, locked: false, prunable: false, current: false },
    ],
  });

  it("checks the branch out here, with no failure and no notice (S79)", async () => {
    const { actions, session, calls } = setup(() => ({ auto_stash: "none" }), held);

    actions.checkout({ kind: "local_branch", name: "web-model-sort" });
    await settle();

    expect(calls.filter((call) => call.cmd === "checkout").map((call) => call.args.target)).toEqual([{ kind: "local_branch", name: "web-model-sort" }]);
    expect(actions.notices()).toEqual([]);
    expect(session.notice()).toBeUndefined();
  });

  it("checks out the local branch here when its remote branch is checked out (S79)", async () => {
    const { actions, calls } = setup(() => ({ auto_stash: "none" }), held);

    actions.checkoutRef({ kind: "remote_branch", name: "origin/web-model-sort", startPoint: "b" });
    await settle();

    expect(calls.filter((call) => call.cmd === "checkout").map((call) => call.args.target)).toEqual([{ kind: "local_branch", name: "web-model-sort" }]);
  });
});

describe("bulk branch and stash actions", () => {
  const stashes = [
    { index: 0, sha: "s0", base_sha: null, author_name: "Yui", author_email: "a@example.test", message: "On main: one", time: 0 },
    { index: 1, sha: "s1", base_sha: null, author_name: "Yui", author_email: "a@example.test", message: "On main: two", time: 0 },
    { index: 2, sha: "s2", base_sha: null, author_name: "Yui", author_email: "a@example.test", message: "On main: three", time: 0 },
  ];

  const batch = (done: string[], failed: Array<{ name: string; reason: string }> = []) => ({ done, failed });

  it("confirms deleting several branches once, naming them and the commits that would lose their name, then forces only those in one call", async () => {
    const lost = { count: 1, commits: [{ sha: "aaaaaaa1234", summary: "Topic work" }] };
    const { actions, calls } = setup((call) => {
      if (call.cmd === "branch_delete_preview") return call.args.name === "feature" ? lost : noLoss;
      return call.cmd === "delete_branches" ? batch(["feature", "spare"]) : null;
    });

    await actions.deleteBranches(["feature", "spare"]);

    const dialog = actions.dialog();
    expect(dialog?.copy).toMatchObject({ title: "Delete 2 branches?", names: ["feature", "spare"], confirmLabel: "Delete branches", warning: true });
    expect(dialog?.copy.also).toEqual({ heading: "Commits left without a name", names: ["feature: aaaaaaa Topic work"], total: 1 });
    expect(calls.some((call) => call.cmd === "delete_branches")).toBe(false);
    await dialog?.run(false);
    expect(calls.filter((call) => call.cmd === "delete_branches").map((call) => call.args)).toEqual([{ path: "/r", names: ["feature", "spare"], forced: ["feature"] }]);
    expect(calls.some((call) => call.cmd === "delete_branch")).toBe(false);
    expect(calls.some((call) => call.cmd === "repo_open")).toBe(true);
  });

  it("previews many branches with a bounded number of requests at a time", async () => {
    const names = Array.from({ length: 40 }, (_, index) => `topic-${index}`);
    let running = 0;
    let busiest = 0;
    const { actions, calls } = setup(async (call) => {
      if (call.cmd !== "branch_delete_preview") return null;
      running += 1;
      busiest = Math.max(busiest, running);
      await new Promise((resolve) => setTimeout(resolve, 0));
      running -= 1;
      return noLoss;
    });

    await actions.deleteBranches(names);

    expect(calls.filter((call) => call.cmd === "branch_delete_preview")).toHaveLength(40);
    expect(busiest).toBeGreaterThan(1);
    expect(busiest).toBeLessThanOrEqual(4);
    expect(actions.dialog()?.copy.title).toBe("Delete 40 branches?");
  });

  it("says which branches could not be deleted when only some were", async () => {
    const { actions, session } = setup((call) => {
      if (call.cmd === "branch_delete_preview") return noLoss;
      return call.cmd === "delete_branches" ? batch(["spare"], [{ name: "feature", reason: "feature is checked out in worktree /w/x" }]) : null;
    });

    await actions.deleteBranches(["feature", "spare"]);
    await actions.dialog()?.run(false);
    await settle();

    expect(session.notice()).toBe("Delete branches failed: 1 of 2: feature: feature is checked out in worktree x");
  });

  it("shows the refusal when no branch could be deleted", async () => {
    const { actions, session } = setup((call) => {
      if (call.cmd === "branch_delete_preview") return noLoss;
      if (call.cmd === "delete_branches") throw rejection("branch_in_worktree", "feature is checked out in worktree x");
      return null;
    });

    await actions.deleteBranches(["feature"]);
    await actions.dialog()?.run(false);
    await settle();

    expect(session.notice()).toBe("Delete branches failed: the branch is checked out in another worktree");
  });

  it("deletes several tags after one confirmation that names them, in one call", async () => {
    const { actions, calls } = setup((call) => (call.cmd === "delete_tags" ? batch(["v1.0", "v2.0"]) : null));

    actions.deleteTags(["v1.0", "v2.0"]);
    const dialog = actions.dialog();

    expect(dialog?.copy).toMatchObject({ title: "Delete 2 tags?", names: ["v1.0", "v2.0"], confirmLabel: "Delete tags" });
    expect(calls.some((call) => call.cmd === "delete_tags")).toBe(false);
    await dialog?.run(false);
    expect(calls.filter((call) => call.cmd === "delete_tags").map((call) => call.args)).toEqual([{ path: "/r", names: ["v1.0", "v2.0"] }]);
    expect(calls.some((call) => call.cmd === "delete_tag")).toBe(false);
  });

  it("says which tags could not be deleted when only some were", async () => {
    const { actions, session } = setup((call) => (call.cmd === "delete_tags" ? batch(["v1.0"], [{ name: "v2.0", reason: "there is no tag v2.0" }]) : null));

    actions.deleteTags(["v1.0", "v2.0"]);
    await actions.dialog()?.run(false);
    await settle();

    expect(session.notice()).toBe("Delete tags failed: 1 of 2: v2.0: there is no tag v2.0");
  });

  it("drops several stashes in one call after one confirmation", async () => {
    const { actions, calls } = setup((call) => (call.cmd === "drop_stashes" ? batch(["stash@{2}", "stash@{0}"]) : null));

    actions.dropStashes([stashes[0], stashes[2]] as never);
    const dialog = actions.dialog();

    expect(dialog?.copy).toMatchObject({ title: "Drop 2 stashes?", names: ["stash@{0} On main: one", "stash@{2} On main: three"], confirmLabel: "Drop stashes" });
    expect(calls.some((call) => call.cmd === "drop_stashes")).toBe(false);
    await dialog?.run(false);
    expect(calls.filter((call) => call.cmd === "drop_stashes").map((call) => call.args)).toEqual([
      {
        path: "/r",
        targets: [
          { index: 0, sha: "s0" },
          { index: 2, sha: "s2" },
        ],
      },
    ]);
    expect(calls.some((call) => call.cmd === "stash_drop")).toBe(false);
  });
});

describe("file operations", () => {
  const change = (path: string, area: "unstaged" | "untracked" | "staged" = "unstaged") => ({ path, original_path: null, area, status: "modified" });
  const shown: unknown[] = [];

  function files(handler: (call: Call) => unknown, initial: RepoSnapshot = snapshot()) {
    const calls: Call[] = [];
    mockIPC((cmd, args) => {
      const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
      calls.push(call);
      if (cmd === "repo_open") return initial;
      return handler(call);
    });
    shown.length = 0;
    const session = testSession("/r", initial);
    const actions = createRepoActions(session, {
      selectedSha: () => undefined,
      onSelectionGone: () => undefined,
      pullMode: () => "fast_forward_or_merge",
      offline: () => false,
      inspectStash: () => undefined,
      undoEntry: () => undefined,
      showFile: (target) => shown.push(target),
    });
    return { calls, session, actions };
  }

  it("creates a file from the name dialog, refreshes the changes, and closes the dialog", async () => {
    const { actions, calls } = files(() => null);

    actions.createFile();
    expect(actions.files.dialog()).toEqual({ kind: "create" });
    const problem = await actions.files.submitCreate("  deep/er/new.txt  ");

    expect(problem).toBeUndefined();
    expect(calls.find((call) => call.cmd === "file_create")?.args).toEqual({ path: "/r", file: "deep/er/new.txt" });
    expect(calls.some((call) => call.cmd === "repo_open")).toBe(true);
    expect(actions.files.dialog()).toBeUndefined();
  });

  it("keeps the dialog open and returns the refusal when the path exists", async () => {
    const { actions } = files((call) => {
      if (call.cmd === "file_create") throw rejection("invalid_request", "Invalid request: a.txt already exists");
      return null;
    });

    actions.createFile();
    const problem = await actions.files.submitCreate("a.txt");

    expect(problem).toBe("Invalid request: a.txt already exists");
    expect(actions.files.dialog()).toEqual({ kind: "create" });
  });

  it("confirms Delete file with a text-labelled danger copy before deleting, then refreshes", async () => {
    const { actions, calls } = files(() => null);

    actions.deleteFile("src/a.txt");
    const dialog = actions.dialog();

    expect(dialog?.copy).toMatchObject({ title: "Delete src/a.txt?", names: ["src/a.txt"], confirmLabel: "Delete file" });
    expect(dialog?.copy.neutral).toBeUndefined();
    expect(dialog?.copy.consequences.join(" ")).toMatch(/Undo/);
    expect(calls.some((call) => call.cmd === "file_delete")).toBe(false);
    await dialog?.run(false);
    expect(calls.find((call) => call.cmd === "file_delete")?.args).toEqual({ path: "/r", file: "src/a.txt" });
    expect(calls.some((call) => call.cmd === "repo_open")).toBe(true);
  });

  it("picks the file to delete from the tracked and untracked files when none is given", async () => {
    const { actions, calls } = files((call) => (call.cmd === "worktree_files" ? ["a.txt", "new/b.txt"] : null));

    actions.deleteFile();
    await settle();

    expect(calls.find((call) => call.cmd === "worktree_files")?.args).toEqual({ path: "/r" });
    expect(actions.files.dialog()).toEqual({ kind: "pick", purpose: "delete", files: ["a.txt", "new/b.txt"] });
    expect(actions.dialog()).toBeUndefined();
    actions.files.choose("delete", "new/b.txt");
    expect(actions.files.dialog()).toBeUndefined();
    expect(actions.dialog()?.copy.title).toBe("Delete new/b.txt?");
  });

  it("opens the working-tree file in the existing file view", async () => {
    const { actions } = files((call) => (call.cmd === "worktree_files" ? ["a.txt"] : null));

    actions.viewFile("a.txt");
    actions.viewFile();
    await settle();
    actions.files.choose("view", "a.txt");

    expect(shown).toEqual([
      { file: "a.txt", rev: ":worktree", source: "Working tree" },
      { file: "a.txt", rev: ":worktree", source: "Working tree" },
    ]);
  });

  it("opens a text file in the editor with its content and line ending", async () => {
    const { actions, calls } = files((call) => (call.cmd === "file_editable" ? { text: "one\r\n", eol: "\r\n", size: 5 } : null));

    actions.editFile("a.txt");
    await settle();

    expect(calls.find((call) => call.cmd === "file_editable")?.args).toEqual({ path: "/r", file: "a.txt" });
    expect(actions.files.editing()).toEqual({ file: "a.txt", text: "one\r\n", eol: "\r\n", size: 5 });
    actions.files.closeEditor();
    expect(actions.files.editing()).toBeUndefined();
  });

  it("asks before another file replaces unsaved editor edits, and replaces them once confirmed", async () => {
    const { actions, calls } = files((call) => (call.cmd === "file_editable" ? { text: `${String(call.args.file)}\n`, eol: "\n", size: 6 } : null));
    actions.editFile("a.txt");
    await settle();
    actions.files.keepDraft({ text: "a.txt\n", saved: "a.txt\n" });
    actions.editFile("b.txt");
    await settle();
    expect(actions.dialog()).toBeUndefined();
    expect(actions.files.editing()?.file).toBe("b.txt");

    actions.files.keepDraft({ text: "edited\n", saved: "b.txt\n" });
    actions.editFile("c.txt");
    await settle();

    expect(actions.files.editing()?.file).toBe("b.txt");
    expect(calls.some((call) => call.cmd === "file_editable" && call.args.file === "c.txt")).toBe(false);
    expect(actions.dialog()?.copy).toEqual({
      title: "Discard unsaved edits to b.txt?",
      names: [],
      confirmLabel: "Discard edits",
      consequences: ["Your edits have not been saved. Closing the editor discards them; the file on disk stays as it was."],
    });
    const run = actions.dialog()?.run;
    actions.closeDialog();
    await run?.(false);
    await settle();

    expect(actions.files.editing()?.file).toBe("c.txt");
    expect(actions.files.draft()).toBeUndefined();
    actions.files.closeEditor();
  });

  it("states the reason and opens no editor when the file is binary or too large", async () => {
    const { actions, session } = files((call) => {
      if (call.cmd === "file_editable") throw rejection("invalid_request", "Invalid request: image.bin is a binary file");
      return null;
    });

    actions.editFile("image.bin");
    await settle();

    expect(actions.files.editing()).toBeUndefined();
    expect(session.notice()).toBe("File editable failed: image.bin is a binary file");
  });

  it("saves the editor text with its line ending and refreshes the changes", async () => {
    const { actions, calls } = files(() => null);

    await actions.files.save("a.txt", "x\ny\n", "\r\n");

    expect(calls.find((call) => call.cmd === "file_save")?.args).toEqual({ path: "/r", file: "a.txt", text: "x\ny\n", eol: "\r\n" });
    expect(calls.some((call) => call.cmd === "repo_open")).toBe(true);
  });

  it("names the count in the Discard all confirmation and discards after confirming", async () => {
    const initial = snapshot({ counts: { ...counts, modified: 2, untracked: 1 }, files: [change("a.txt"), change("a.txt", "staged"), change("b.txt"), change("c.txt", "untracked")] as never });
    const { actions, calls } = files(() => null, initial);

    expect(actions.discardAllReason()).toBeUndefined();
    actions.discardAll();
    const dialog = actions.dialog();

    expect(dialog?.copy).toMatchObject({ title: "Discard all 3 changed files?", confirmLabel: "Discard all changes" });
    expect(dialog?.copy.consequences.join(" ")).toMatch(/untracked/);
    expect(dialog?.copy.consequences.join(" ")).toMatch(/Undo/);
    expect(calls.some((call) => call.cmd === "discard_all")).toBe(false);
    await dialog?.run(false);
    expect(calls.find((call) => call.cmd === "discard_all")?.args).toEqual({ path: "/r" });
  });

  it("is unavailable with its reason when there is nothing to discard or an operation is running", () => {
    const clean = files(() => null);
    expect(clean.actions.discardAllReason()).toBe("There are no changes to discard");
    clean.actions.discardAll();
    expect(clean.actions.dialog()).toBeUndefined();

    const merging = files(() => null, snapshot({ counts: { ...counts, modified: 1 }, files: [change("a.txt")] as never, operation: "merge" }));
    expect(merging.actions.discardAllReason()).toBe("Finish or abort the merge in progress first");
  });

  it("creates a patch of every working-directory change at the chosen path", async () => {
    const { actions, calls } = files((call) => (call.cmd === "plugin:dialog|save" ? "/tmp/all.patch" : null), snapshot({ counts: { ...counts, modified: 1 }, files: [change("a.txt")] as never }));

    actions.createPatch();
    await settle();
    await settle();

    expect(calls.find((call) => call.cmd === "patch_create")?.args).toEqual({ path: "/r", files: null, destination: "/tmp/all.patch" });
  });

  it("creates a patch of the given files and does nothing when the save dialog is cancelled", async () => {
    const chosen = files((call) => (call.cmd === "plugin:dialog|save" ? "/tmp/two.patch" : null));
    chosen.actions.createPatch(["a.txt", "b.txt"]);
    await settle();
    await settle();
    expect(chosen.calls.find((call) => call.cmd === "patch_create")?.args).toEqual({ path: "/r", files: ["a.txt", "b.txt"], destination: "/tmp/two.patch" });

    const cancelled = files((call) => (call.cmd === "plugin:dialog|save" ? null : null));
    cancelled.actions.createPatch(["a.txt"]);
    await settle();
    await settle();
    expect(cancelled.calls.some((call) => call.cmd === "patch_create")).toBe(false);
  });

  it("reports a failed patch creation with its reason", async () => {
    const { actions, session } = files((call) => {
      if (call.cmd === "plugin:dialog|save") return "/tmp/x.patch";
      if (call.cmd === "patch_create") throw rejection("invalid_request", "Invalid request: there are no changes to put in a patch");
      return null;
    });

    actions.createPatch(["a.txt"]);
    await settle();
    await settle();

    expect(session.notice()).toBe("Create patch failed: there are no changes to put in a patch");
  });

  it("applies the chosen patch and refreshes, and shows Git's message when it is refused", async () => {
    const applied = files((call) => (call.cmd === "plugin:dialog|open" ? "/tmp/p.patch" : null));
    applied.actions.applyPatch();
    await settle();
    await settle();
    expect(applied.calls.find((call) => call.cmd === "patch_apply")?.args).toEqual({ path: "/r", patch: "/tmp/p.patch" });
    expect(applied.calls.some((call) => call.cmd === "repo_open")).toBe(true);
    expect(applied.session.notice()).toBe("Applied p.patch");

    const refused = files((call) => {
      if (call.cmd === "plugin:dialog|open") return "/tmp/bad.patch";
      if (call.cmd === "patch_apply") throw rejection("git_failed", "git apply --3way /tmp/bad.patch exited with status 1: error: a.txt: does not match index");
      return null;
    });
    refused.actions.applyPatch();
    await settle();
    await settle();
    expect(refused.session.notice()).toBe("Apply patch failed: a.txt: does not match index");
  });

  it("does nothing when the patch chooser is cancelled", async () => {
    const { actions, calls } = files(() => null);

    actions.applyPatch();
    await settle();
    await settle();

    expect(calls.some((call) => call.cmd === "patch_apply")).toBe(false);
  });

  it("runs repository maintenance with progress for its id, then reports the outcome", async () => {
    let release: () => void = () => {};
    const { actions, calls, session } = files((call) => (call.cmd === "maintenance_run" ? new Promise((resolve) => (release = () => resolve(null))) : null));

    const done = actions.maintain();
    const running = actions.sync();
    expect(running).toMatchObject({ kind: "running", label: "Running maintenance" });
    const id = running.kind === "running" ? running.id : "";
    expect(actions.maintainReason()).toBe("Another operation is running");
    actions.onProgress({ id, phase: "Running repository maintenance", percent: null });
    expect(actions.sync()).toMatchObject({ phase: "Running repository maintenance" });
    release();
    await done;

    expect(calls.find((call) => call.cmd === "maintenance_run")?.args).toEqual({ path: "/r", id });
    expect(actions.sync()).toEqual({ kind: "idle" });
    expect(session.notice()).toBe("Repository maintenance finished");
    expect(actions.maintainReason()).toBeUndefined();
  });

  it("shows a failed maintenance run's message", async () => {
    const { actions, session } = files((call) => {
      if (call.cmd === "maintenance_run") throw rejection("git_failed", "git maintenance run exited with status 1: fatal: unable to lock");
      return null;
    });

    await actions.maintain();

    expect(session.notice()).toBe("Repository maintenance failed: unable to lock");
  });
});

const tracking = (ahead: number, behind: number, overrides: Partial<RepoSnapshot> = {}) => snapshot({ upstream: { name: "origin/main", ahead_behind: { ahead, behind } }, ...overrides });

function operations(handler: (call: Call, become: (next: RepoSnapshot) => void) => unknown, first: RepoSnapshot) {
  let current = first;
  const become = (next: RepoSnapshot) => {
    current = next;
  };
  const calls: Call[] = [];
  mockIPC((cmd, args) => {
    const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
    calls.push(call);
    if (cmd === "repo_open") return current;
    return handler(call, become);
  });
  const session = testSession("/r", first);
  const actions = createRepoActions(session, { selectedSha: () => undefined, onSelectionGone: () => undefined, pullMode: () => "fast_forward_or_merge", offline: () => false, inspectStash: () => undefined, undoEntry: () => undefined });
  return { calls, session, actions, become };
}

describe("operation pill and result chip (S73)", () => {
  it("turns a fetch that brought commits into a result chip that names them, and pulls from it", async () => {
    const { actions, calls } = operations((call, become) => {
      if (call.cmd === "fetch") become(tracking(0, 3));
      return call.cmd === "pull" ? "updated" : null;
    }, tracking(0, 2));

    const fetching = actions.fetchAll();
    expect(actions.sync()).toMatchObject({ kind: "running", label: "Fetching", cancellable: true });
    await fetching;
    expect(actions.sync()).toMatchObject({ kind: "done", outcome: "1 new commit on origin/main", next: "pull" });

    await actions.runNextStep();
    expect(calls.find((call) => call.cmd === "pull")?.args).toMatchObject({ path: "/r", mode: "fast_forward_or_merge" });
  });

  it("keeps the chip until it is dismissed", async () => {
    const { actions } = operations(() => null, tracking(0, 1));
    await actions.fetchAll();
    expect(actions.sync()).toMatchObject({ kind: "done", outcome: "No new commits on origin/main", next: "pull" });
    actions.dismissSync();
    expect(actions.sync()).toEqual({ kind: "idle" });
  });

  it("clears the chip when the repository state changes, and keeps it while only files change", async () => {
    const { actions, session, become } = operations(() => null, tracking(0, 1));
    await actions.fetchAll();

    become(tracking(0, 1, { counts: { ...counts, modified: 3 } }));
    await session.refresh();
    expect(actions.sync()).toMatchObject({ kind: "done" });

    become(tracking(1, 1));
    await session.refresh();
    expect(actions.sync()).toEqual({ kind: "idle" });
    become(tracking(0, 1));
    await session.refresh();
    expect(actions.sync()).toEqual({ kind: "idle" });
  });

  it("shows a background fetch's chip only when it brought commits", async () => {
    const quiet = operations(() => null, tracking(0, 0));
    await quiet.actions.autoFetch();
    expect(quiet.actions.sync()).toEqual({ kind: "idle" });

    const news = operations((call, become) => (call.cmd === "fetch" ? become(tracking(0, 2)) : null), tracking(0, 0));
    await news.actions.autoFetch();
    expect(news.actions.sync()).toMatchObject({ kind: "done", outcome: "2 new commits on origin/main", next: "pull" });
  });

  it("states a pull in the chip instead of a notice and offers Push while local commits remain", async () => {
    const { actions, session } = operations((call, become) => {
      if (call.cmd !== "pull") return null;
      become(tracking(1, 0));
      return "updated";
    }, tracking(1, 2));
    await actions.pull("fast_forward_or_merge");
    expect(actions.sync()).toMatchObject({ kind: "done", outcome: "Updated main from origin/main", next: "push" });
    expect(session.notice()).toBeUndefined();
  });

  it("clears a successful Push without a result chip", async () => {
    const { actions } = operations((call, become) => (call.cmd === "push" ? become(tracking(0, 0)) : null), tracking(2, 0));
    await actions.push();
    expect(actions.sync()).toEqual({ kind: "idle" });
  });

  it("shows Force push stage, progress and Cancel while running, then clears without a result chip", async () => {
    let release: () => void = () => undefined;
    const plan = { lease: { remote: "origin", branch: "main", remote_ref: "refs/heads/main", expected_sha: "c".repeat(40), local_sha: "a".repeat(40) }, upstream: "origin/main", replaced: { count: 1, commits: [{ sha: "c".repeat(40), summary: "Remote" }] } };
    const { actions } = operations((call) => call.cmd === "push_force" ? new Promise<void>((resolve) => { release = resolve; }) : null, tracking(2, 1));
    const pushing = actions.confirmForcePush(plan);
    const running = actions.sync();
    expect(running).toMatchObject({ kind: "running", label: "Force pushing", cancellable: true });
    if (running.kind !== "running") throw new Error("Expected running Force push");
    actions.onProgress({ id: running.id, phase: "Sending objects", percent: 42 });
    expect(actions.sync()).toMatchObject({ kind: "running", phase: "Sending objects", percent: 42, cancellable: true });
    release();
    await pushing;
    expect(actions.sync()).toEqual({ kind: "idle" });
  });

  it("shows a checkout in the pill without Cancel, then states it and offers Pull when the branch is behind", async () => {
    let release: () => void = () => undefined;
    const { actions, become } = operations((call) => (call.cmd === "checkout" ? new Promise((resolve) => (release = () => resolve({ auto_stash: "none" }))) : null), tracking(0, 0));

    actions.checkout({ kind: "local_branch", name: "feature" });
    await settle();
    expect(actions.sync()).toMatchObject({ kind: "running", label: "Checking out feature", cancellable: false });

    become(snapshot({ head: { kind: "branch", name: "feature", sha: "b" }, upstream: { name: "origin/feature", ahead_behind: { ahead: 0, behind: 1 } } }));
    release();
    await vi.waitFor(() => expect(actions.sync()).toMatchObject({ kind: "done", outcome: "Checked out feature", next: "pull" }));
  });

  it("returns to idle when a checkout fails", async () => {
    const { actions, session } = operations((call) => (call.cmd === "checkout" ? Promise.reject(rejection("git_failed", "checkout refused")) : null), tracking(0, 0));
    actions.checkout({ kind: "local_branch", name: "feature" });
    await vi.waitFor(() => expect(session.notice()).toMatch(/checkout refused/));
    expect(actions.sync()).toEqual({ kind: "idle" });
  });

  it("shows a reset in the pill, then states it", async () => {
    const { actions } = operations((call) => (call.cmd === "integration_preview" ? previewOf(0, 2) : null), tracking(0, 0));
    actions.openCommitMenu("bbbbbbbbbbbbbbbb", false, { left: 1, top: 2 });
    actions.menu()?.run("reset");
    actions.menu()?.run("mixed");
    await settle();

    void actions.dialog()?.run(false);
    expect(actions.sync()).toMatchObject({ kind: "running", label: "Resetting main to bbbbbbb", cancellable: false });
    await vi.waitFor(() => expect(actions.sync()).toMatchObject({ kind: "done", outcome: "Reset main to bbbbbbb", next: undefined }));
  });
});

describe("incoming markers (S74)", () => {
  it("marks every incoming commit after a fetch until its row is seen or it is pulled", async () => {
    let incoming = ["c1", "c2"];
    const { actions } = operations((call, become) => {
      if (call.cmd === "fetch") become(tracking(0, 2));
      if (call.cmd === "incoming_commits") return incoming;
      if (call.cmd !== "pull") return null;
      become(tracking(0, 0));
      incoming = [];
      return "updated";
    }, tracking(0, 0));

    expect([...actions.incoming()]).toEqual([]);
    await actions.fetchAll();
    expect([...actions.incoming()]).toEqual(["c1", "c2"]);

    actions.seeIncoming("c1");
    expect([...actions.incoming()]).toEqual(["c2"]);

    await actions.pull("fast_forward_or_merge");
    await vi.waitFor(() => expect([...actions.incoming()]).toEqual([]));
  });

  it("does not mark a commit again on a later fetch once its row was seen", async () => {
    const { actions } = operations((call, become) => {
      if (call.cmd === "fetch") become(tracking(0, 2));
      return call.cmd === "incoming_commits" ? ["c1", "c2"] : null;
    }, tracking(0, 0));
    await actions.fetchAll();
    actions.seeIncoming("c2");
    await actions.fetchAll();
    expect([...actions.incoming()]).toEqual(["c1"]);
  });

  it("marks commits after a background fetch too", async () => {
    const { actions } = operations((call, become) => {
      if (call.cmd === "fetch") become(tracking(0, 1));
      return call.cmd === "incoming_commits" ? ["c9"] : null;
    }, tracking(0, 0));
    await actions.autoFetch();
    expect([...actions.incoming()]).toEqual(["c9"]);
  });

  it("keeps only the markers that are still incoming after the checked-out branch changes", async () => {
    let incoming = ["c1", "c2"];
    const { actions, session, become } = operations((call, change) => {
      if (call.cmd === "fetch") change(tracking(0, 2));
      return call.cmd === "incoming_commits" ? incoming : null;
    }, tracking(0, 0));
    await actions.fetchAll();

    incoming = ["c2", "c3"];
    become(tracking(0, 2, { head: { kind: "branch", name: "feature", sha: "f" } }));
    await session.refresh();
    await vi.waitFor(() => expect([...actions.incoming()]).toEqual(["c2"]));
  });
});

describe("ref menu worktree, copy, message, and graph visibility items", () => {
  function setupWith(
    handler: (call: Call) => unknown = () => null,
    initial: RepoSnapshot = snapshot(),
    prefs: RepoUiPrefs = defaultUiPrefs,
    extraDeps: Partial<Parameters<typeof createRepoActions>[1]> = {},
  ) {
    const calls: Call[] = [];
    mockIPC((cmd, args) => {
      const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
      calls.push(call);
      if (cmd === "repo_open") return initial;
      return handler(call);
    });
    const session = testSession("/r", initial);
    const uiPrefs = testUiPrefs(prefs);
    const prefills: CreatePrefill[] = [];
    const edits: string[] = [];
    const actions = createRepoActions(session, {
      selectedSha: () => undefined,
      onSelectionGone: () => undefined,
      pullMode: () => "fast_forward_or_merge",
      offline: () => false,
      inspectStash: () => undefined,
      undoEntry: () => undefined,
      openCreateWorktree: (prefill) => prefills.push(prefill),
      editHeadMessage: () => edits.push("head"),
      uiPrefs,
      ...extraDeps,
    });
    return { calls, session, actions, uiPrefs, prefills, edits };
  }
  const written: string[] = [];
  const stubClipboard = (writeText: (text: string) => Promise<void> = async (text) => void written.push(text)) => vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
  afterEach(() => {
    written.length = 0;
    vi.unstubAllGlobals();
  });

  it("opens the Create worktree dialog prefilled from the ref", () => {
    const { actions, prefills } = setupWith(undefined, snapshot({ worktrees: [{ path: "/r", head: "a", branch: "main", bare: false, locked: false, prunable: false, current: true }] }));

    actions.openRefMenu(feature, { left: 1, top: 2 });
    actions.menu()?.run("create_worktree");
    actions.openRefMenu({ kind: "local_branch", name: "main", remoteName: "origin/main", startPoint: "refs/heads/main" }, { left: 1, top: 2 });
    actions.menu()?.run("create_worktree");
    actions.openRefMenu({ kind: "remote_branch", name: "origin/remote-only", startPoint: "abc1234" }, { left: 1, top: 2 });
    actions.menu()?.run("create_worktree");

    expect(prefills).toEqual([
      { mode: "existing", branch: "feature", start: "" },
      { mode: "new", branch: "", start: "refs/heads/main" },
      { mode: "new", branch: "remote-only", start: "refs/remotes/origin/remote-only" },
    ]);
  });

  it("asks the workspace to edit the HEAD message from the checked-out branch", () => {
    const { actions, edits } = setupWith();

    actions.openRefMenu({ kind: "local_branch", name: "main", remoteName: "origin/main", startPoint: "refs/heads/main" }, { left: 1, top: 2 });
    actions.menu()?.run("edit_message");

    expect(edits).toEqual(["head"]);
  });

  it("copies the branch name, a remote branch's full name, and the tip SHA, and confirms each", async () => {
    stubClipboard();
    const sha = "f".repeat(40);
    const { actions, calls, session } = setupWith((call) => (call.cmd === "resolve_start_point" ? sha : null));

    actions.openRefMenu(feature, { left: 1, top: 2 });
    actions.menu()?.run("copy_name");
    await settle();
    expect(written).toEqual(["feature"]);
    expect(session.notice()).toBe("Copied feature");

    actions.openRefMenu({ kind: "remote_branch", name: "origin/remote-only", startPoint: "refs/remotes/origin/remote-only" }, { left: 1, top: 2 });
    actions.menu()?.run("copy_name");
    await settle();
    actions.menu()?.run("copy_sha");
    await settle();

    expect(written).toEqual(["feature", "origin/remote-only", sha]);
    expect(calls.find((call) => call.cmd === "resolve_start_point")?.args).toEqual({ path: "/r", start: "refs/remotes/origin/remote-only" });
    expect(session.notice()).toBe(`Copied ${sha}`);
  });

  it("copies the full 40-character SHA from a commit menu even when the row shows the abbreviated one", async () => {
    stubClipboard();
    const sha = "abcdef0123456789abcdef0123456789abcdef01";
    const { actions, calls, session } = setupWith((call) => (call.cmd === "resolve_start_point" ? sha : null));

    actions.openCommitMenu("abcdef0", false, { left: 1, top: 2 });
    actions.menu()?.run("copy_sha");
    await settle();

    expect(calls.find((call) => call.cmd === "resolve_start_point")?.args).toEqual({ path: "/r", start: "abcdef0" });
    expect(written).toEqual([sha]);
    expect(written[0]).toHaveLength(40);
    expect(session.notice()).toBe(`Copied ${sha}`);
  });

  it("copies a full commit SHA unchanged and refuses a commit that no longer exists", async () => {
    stubClipboard();
    const sha = "f".repeat(40);
    const { actions, session } = setupWith((call) => {
      if (call.cmd !== "resolve_start_point") return null;
      if (call.args.start === "dead000") throw rejection("invalid_request", "dead000 is not a commit in this repository");
      return call.args.start;
    });

    actions.openCommitMenu(sha, false, { left: 1, top: 2 });
    actions.menu()?.run("copy_sha");
    await settle();
    expect(written).toEqual([sha]);

    actions.openCommitMenu("dead000", false, { left: 1, top: 2 });
    actions.menu()?.run("copy_sha");
    await settle();
    expect(written).toEqual([sha]);
    expect(session.notice()).toBe("Copy commit SHA failed: dead000 is not a commit in this repository");
  });

  it("reports a clipboard refusal and an unresolved ref through the session notice", async () => {
    stubClipboard(async () => {
      throw new Error("Clipboard write was blocked");
    });
    const { actions, session } = setupWith((call) => {
      if (call.cmd === "resolve_start_point") throw rejection("invalid_request", "refs/tags/gone is not a commit in this repository");
      return null;
    });

    actions.copyRefName({ kind: "tag", name: "v1", startPoint: "refs/tags/v1" });
    await settle();
    expect(session.notice()).toBe("Copy tag name failed: Clipboard write was blocked");

    await actions.copyCommitSha({ kind: "tag", name: "gone", startPoint: "refs/tags/gone" });
    expect(session.notice()).toBe("Copy commit SHA failed: refs/tags/gone is not a commit in this repository");
    expect(written).toEqual([]);
  });

  it("hides a ref by switching All to the hidden list, adds more, and shows them again until All is back", () => {
    const { actions, uiPrefs } = setupWith();

    actions.openRefMenu(feature, { left: 1, top: 2 });
    actions.menu()?.run("hide");
    expect(uiPrefs.prefs().branch_visibility).toEqual({ kind: "hidden", refs: [{ name: "feature", kind: "local_branch" }] });
    actions.openRefMenu({ kind: "tag", name: "v1", startPoint: "refs/tags/v1" }, { left: 1, top: 2 });
    actions.menu()?.run("hide");
    expect(uiPrefs.prefs().branch_visibility).toEqual({ kind: "hidden", refs: [{ name: "feature", kind: "local_branch" }, { name: "v1", kind: "tag" }] });

    actions.openRefMenu(feature, { left: 1, top: 2 });
    expect(actions.menu()?.entries.some((entry) => entry.kind === "item" && entry.id === "show")).toBe(true);
    actions.menu()?.run("show");
    expect(uiPrefs.prefs().branch_visibility).toEqual({ kind: "hidden", refs: [{ name: "v1", kind: "tag" }] });
    actions.showRef({ kind: "tag", name: "v1", startPoint: "refs/tags/v1" });
    expect(uiPrefs.prefs().branch_visibility).toEqual({ kind: "all" });
  });

  it("disables Hide in graph under Current + upstream with its reason", () => {
    const { actions } = setupWith(undefined, snapshot(), { ...defaultUiPrefs, branch_visibility: { kind: "current_and_upstream" } });

    actions.openRefMenu(feature, { left: 1, top: 2 });
    const hide = actions.menu()?.entries.find((entry) => entry.kind === "item" && entry.id === "hide");

    expect(hide?.kind === "item" ? hide.disabledReason : undefined).toBe(CURRENT_AND_UPSTREAM_HIDE_REASON);
  });

  it("removes a linked worktree before deleting a branch held by it", async () => {
    const closed: string[] = [];
    const withWorktree: RepoSnapshot = {
      ...snapshot(),
      worktrees: [
        { path: "/r", branch: "main", head: "a", bare: false, current: true, locked: false, prunable: false },
        { path: "/r-feature", branch: "feature", head: "b", bare: false, current: false, locked: false, prunable: false },
      ],
    };
    const { actions, calls, session } = setupWith(
      (call) => {
        if (call.cmd === "worktree_list") {
          return [
            { path: "/r", branch: "main", head: "a", bare: false, current: true, dirty: false, locked: false, prunable: false },
            { path: "/r-feature", branch: "feature", head: "b", bare: false, current: false, dirty: false, locked: false, prunable: false },
          ];
        }
        if (call.cmd === "branch_delete_preview") return { count: 0, commits: [] };
        if (call.cmd === "worktree_remove") return { kind: "removed" };
        if (call.cmd === "delete_branch") return null;
        return null;
      },
      withWorktree,
      undefined,
      { closeTabsAt: (target) => closed.push(target) },
    );

    actions.openRefMenu(feature, { left: 1, top: 2 });
    const entry = actions.menu()?.entries.find((candidate) => candidate.kind === "item" && candidate.id === "delete");
    expect(entry?.kind === "item" ? entry.disabledReason : "missing").toBeUndefined();

    actions.menu()?.run("delete");
    await settle();

    expect(actions.dialog()?.copy.title).toBe("Remove worktree and delete feature?");
    expect(calls.some((call) => call.cmd === "worktree_remove" || call.cmd === "delete_branch")).toBe(false);

    actions.dialog()?.run(false);
    await settle();

    expect(closed).toEqual(["/r-feature"]);
    expect(calls.filter((call) => call.cmd === "worktree_remove" || call.cmd === "delete_branch").map((call) => [call.cmd, call.args])).toEqual([
      ["worktree_remove", { path: "/r", worktree: "/r-feature", force: false, deleteBranch: false }],
      ["delete_branch", { path: "/r", name: "feature", force: true }],
    ]);
    expect(session.notice()).toBeUndefined();
  });

  it("informs without removing when a branch is held by a locked worktree", async () => {
    const withWorktree: RepoSnapshot = {
      ...snapshot(),
      worktrees: [
        { path: "/r", branch: "main", head: "a", bare: false, current: true, locked: false, prunable: false },
        { path: "/r-feature", branch: "feature", head: "b", bare: false, current: false, locked: true, prunable: false },
      ],
    };
    const { actions, calls, session } = setupWith(
      (call) => {
        if (call.cmd === "worktree_list") {
          return [
            { path: "/r", branch: "main", head: "a", bare: false, current: true, dirty: false, locked: false, prunable: false },
            { path: "/r-feature", branch: "feature", head: "b", bare: false, current: false, dirty: false, locked: true, prunable: false },
          ];
        }
        return null;
      },
      withWorktree,
    );

    await actions.deleteBranch("feature");
    expect(actions.dialog()).toBeUndefined();
    expect(calls.some((call) => call.cmd === "worktree_remove" || call.cmd === "delete_branch")).toBe(false);
    expect(session.notice()).toContain("locked");
  });
});
