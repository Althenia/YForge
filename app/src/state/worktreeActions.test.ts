import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it } from "vitest";
import { testSession } from "../components/testkit";
import type { RepoSnapshot } from "../ipc/bindings/RepoSnapshot";
import type { WorktreeStatus } from "../ipc/bindings/WorktreeStatus";
import { createWorktreeActions } from "./worktreeActions";

afterEach(() => clearMocks());

type Call = { cmd: string; args: Record<string, unknown> };

const lane = (overrides: Partial<WorktreeStatus>): WorktreeStatus => ({ path: "/w/repo", head: "a".repeat(40), branch: "main", bare: false, locked: false, prunable: false, current: true, dirty: false, ...overrides });
const main = lane({});
const feature = lane({ path: "/w/repo-feature", branch: "feature/x", current: false });
const fix = lane({ path: "/w/repo-fix", branch: "fix", current: false, dirty: true });
const rejection = (kind: string, message: string) => ({ kind, message, output: null });

function setup(handler: (call: Call) => unknown, worktrees: WorktreeStatus[] = [main, feature, fix]) {
  const calls: Call[] = [];
  mockIPC((cmd, args) => {
    const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
    calls.push(call);
    if (cmd === "worktree_list") return worktrees;
    if (cmd === "repo_open") return { root: "/r" };
    const result = handler(call);
    return cmd === "worktree_remove" && result == null ? { kind: "removed" } : result;
  });
  const opened: string[] = [];
  const closed: string[] = [];
  const terminals: string[] = [];
  const notices: Array<string | undefined> = [];
  const session = testSession("/r", { root: "/r", branches: ["main", "feature/x", "fix", "spare"], remote_branches: ["origin/main"] } as RepoSnapshot);
  const actions = createWorktreeActions(session, {
    openRepository: async (path) => (opened.push(path), true),
    openTerminal: (path) => terminals.push(path),
    closeTabsAt: (path) => closed.push(path),
    notify: (message) => notices.push(message),
  });
  return { actions, calls, opened, closed, terminals, notices, session, names: () => calls.map((call) => call.cmd) };
}

describe("worktree actions", () => {
  it("opens a worktree as a tab and hands any worktree path to the configured terminal", async () => {
    const { actions, opened, terminals } = setup(() => null);

    await actions.open("/w/repo-feature");
    actions.openTerminal("/w/repo-feature");

    expect(opened).toEqual(["/w/repo-feature"]);
    expect(terminals).toEqual(["/w/repo-feature"]);
  });

  describe("create", () => {
    it("creates a new branch from the start point, opens the worktree as a tab, and closes the dialog", async () => {
      const { actions, calls, opened } = setup((call) => (call.cmd === "worktree_create" ? "/w/repo-fresh" : null));
      actions.openCreate();

      const failure = await actions.create({ mode: "new", branch: "fresh", start: "refs/heads/main", destination: "/w/repo-fresh" });

      expect(failure).toBeUndefined();
      expect(calls.find((call) => call.cmd === "worktree_create")?.args).toEqual({ path: "/r", branch: "fresh", create: true, start: "refs/heads/main", destination: "/w/repo-fresh" });
      expect(opened).toEqual(["/w/repo-fresh"]);
      expect(actions.dialog()).toBeUndefined();
    });

    it("creates from an existing branch without a start point, and returns the refusal for the dialog to show", async () => {
      const { actions, calls, opened } = setup((call) => {
        if (call.cmd !== "worktree_create") return null;
        if (call.args.branch === "taken") throw rejection("invalid_request", "taken is already checked out at /w/elsewhere");
        return "/w/repo-spare";
      });
      actions.openCreate();

      const refused = await actions.create({ mode: "existing", branch: "taken", start: "refs/heads/main", destination: "/w/repo-taken" });
      expect(refused).toBe("taken is already checked out at /w/elsewhere");
      expect(actions.dialog()).toEqual({ kind: "create" });
      expect(opened).toEqual([]);

      await actions.create({ mode: "existing", branch: "spare", start: "refs/heads/main", destination: "/w/repo-spare" });
      expect(calls.filter((call) => call.cmd === "worktree_create")[1]?.args).toEqual({ path: "/r", branch: "spare", create: false, start: null, destination: "/w/repo-spare" });
    });

    it("suggests the folder for a branch through the core", async () => {
      const { actions, calls } = setup((call) => (call.cmd === "worktree_suggest_path" ? "/w/repo-feature-y" : null));

      expect(await actions.suggest("feature/y")).toBe("/w/repo-feature-y");
      expect(calls.find((call) => call.cmd === "worktree_suggest_path")?.args).toEqual({ path: "/r", branch: "feature/y" });
    });
  });

  describe("remove", () => {
    it("confirms, removes the worktree, closes its tab, and refreshes", async () => {
      const { actions, calls, closed } = setup(() => null);

      await actions.remove("/w/repo-feature");
      expect(actions.confirm()?.copy.title).toBe("Remove the worktree at /w/repo-feature?");
      expect(calls.some((call) => call.cmd === "worktree_remove")).toBe(false);
      await actions.confirm()?.run(false);

      expect(calls.find((call) => call.cmd === "worktree_remove")?.args).toEqual({ path: "/r", worktree: "/w/repo-feature", force: false, deleteBranch: false });
      expect(closed).toEqual(["/w/repo-feature"]);
      expect(calls.some((call) => call.cmd === "repo_open")).toBe(true);
    });

    it("asks for the forced removal up front when the worktree has changes, and never removes without the second confirmation", async () => {
      const { actions, calls, closed } = setup(() => null);

      await actions.remove("/w/repo-fix");

      expect(actions.confirm()?.copy).toMatchObject({ title: "Remove the worktree at /w/repo-fix and discard its changes?", confirmLabel: "Remove and discard changes" });
      await actions.confirm()?.run(false);
      expect(calls.find((call) => call.cmd === "worktree_remove")?.args).toEqual({ path: "/r", worktree: "/w/repo-fix", force: true, deleteBranch: false });
      expect(closed).toEqual(["/w/repo-fix"]);
    });

    it("turns a dirty refusal from the core into the forced confirmation", async () => {
      const { actions, calls } = setup((call) => {
        if (call.cmd === "worktree_remove" && call.args.force === false) throw rejection("worktree_dirty", "/w/repo-feature has changes");
        return null;
      });
      await actions.remove("/w/repo-feature");

      await actions.confirm()?.run(false);

      expect(actions.confirm()?.copy.confirmLabel).toBe("Remove and discard changes");
      await actions.confirm()?.run(false);
      expect(calls.filter((call) => call.cmd === "worktree_remove").map((call) => call.args.force)).toEqual([false, true]);
    });

    it("names a vanished worktree by its folder, not its path", async () => {
      const { actions, notices } = setup(() => null);

      await actions.remove("/w/deep/gone");

      expect(notices).toEqual(["gone is no longer a worktree"]);
    });

    it("refuses the main and the open worktree with the reason, asking nothing", async () => {
      const { actions, notices } = setup(() => null);

      await actions.remove("/w/repo");

      expect(actions.confirm()).toBeUndefined();
      expect(notices).toEqual(["This worktree is open here; switch to another to remove it"]);
    });
  });

  describe("remove with branch cleanup", () => {
    const branchOf = (calls: Call[]) => calls.find((call) => call.cmd === "worktree_remove")?.args;

    it("offers the branch as an unchecked option and removes only the worktree when it stays unchecked", async () => {
      const { actions, calls, notices } = setup(() => null);

      await actions.remove("/w/repo-feature");

      expect(actions.confirm()?.copy.option).toMatchObject({ label: "Also delete the branch feature/x", checked: false });
      expect(actions.confirm()?.copy.option?.disabledReason).toBeUndefined();
      await actions.confirm()?.run(false);
      expect(branchOf(calls)).toEqual({ path: "/r", worktree: "/w/repo-feature", force: false, deleteBranch: false });
      expect(notices).toEqual([]);
    });

    it("asks the core to delete the branch after the removal and reports the deletion", async () => {
      const { actions, calls, notices, closed } = setup((call) => (call.cmd === "worktree_remove" ? { kind: "branch_deleted", branch: "feature/x" } : null));

      await actions.remove("/w/repo-feature");
      await actions.confirm()?.run(true);

      expect(branchOf(calls)).toEqual({ path: "/r", worktree: "/w/repo-feature", force: false, deleteBranch: true });
      expect(closed).toEqual(["/w/repo-feature"]);
      expect(notices).toEqual(["Removed the worktree and deleted the branch feature/x"]);
    });

    it("keeps an unmerged branch, says why, and still closes the removed worktree", async () => {
      const { actions, notices, closed } = setup((call) => (call.cmd === "worktree_remove" ? { kind: "branch_kept", branch: "feature/x", reason: "it is not fully merged" } : null));

      await actions.remove("/w/repo-feature");
      await actions.confirm()?.run(true);

      expect(closed).toEqual(["/w/repo-feature"]);
      expect(notices).toEqual(["Removed the worktree. The branch feature/x was kept: it is not fully merged"]);
    });

    it("leaves the branch alone and says so when the removal fails", async () => {
      const { actions, closed, session, notices } = setup((call) => {
        if (call.cmd === "worktree_remove") throw rejection("git_failed", "could not remove /w/repo-feature");
        return null;
      });

      await actions.remove("/w/repo-feature");
      await actions.confirm()?.run(true);

      expect(closed).toEqual([]);
      expect(notices).toEqual([]);
      expect(session.notice()).toBe("Worktree remove failed: could not remove repo-feature. The branch feature/x was not touched.");
    });

    it("carries the choice into the forced confirmation of a dirty worktree", async () => {
      const { actions, calls } = setup((call) => {
        if (call.cmd === "worktree_remove" && call.args.force === false) throw rejection("worktree_dirty", "/w/repo-feature has changes");
        return null;
      });
      await actions.remove("/w/repo-feature");

      await actions.confirm()?.run(true);

      expect(actions.confirm()?.copy.option).toMatchObject({ checked: true });
      await actions.confirm()?.run(true);
      expect(calls.filter((call) => call.cmd === "worktree_remove").map((call) => [call.args.force, call.args.deleteBranch])).toEqual([[false, true], [true, true]]);
    });

    it("disables the option with the reason for a detached HEAD, the main branch, and a branch checked out elsewhere", async () => {
      const detached = lane({ path: "/w/repo-detached", branch: null, current: false });
      const onMain = lane({ path: "/w/repo-on-main", branch: "main", current: false });
      const shared = lane({ path: "/w/repo-shared", branch: "feature/x", current: false });
      const { actions } = setup(() => null, [main, feature, detached, onMain, shared]);

      await actions.remove("/w/repo-detached");
      expect(actions.confirm()?.copy.option).toMatchObject({ checked: false, disabledReason: "repo-detached has a detached HEAD, so there is no branch to delete" });
      await actions.remove("/w/repo-on-main");
      expect(actions.confirm()?.copy.option?.disabledReason).toBe("main is the branch of the main worktree");
      await actions.remove("/w/repo-shared");
      expect(actions.confirm()?.copy.option?.disabledReason).toBe("feature/x is also checked out in /w/repo-feature");
    });
  });

  describe("remove several", () => {
    const spare = lane({ path: "/w/repo-spare", branch: "spare", current: false });

    it("confirms once, naming every path, then removes each with force only where it has changes and closes its tab", async () => {
      const { actions, calls, closed } = setup(() => null, [main, feature, fix, spare]);

      await actions.removeMany(["/w/repo-feature", "/w/repo-fix"]);

      expect(actions.confirm()?.copy).toMatchObject({ title: "Remove 2 worktrees and discard changes?", names: ["/w/repo-feature", "/w/repo-fix"], confirmLabel: "Remove and discard changes", warning: true });
      expect(calls.some((call) => call.cmd === "worktree_remove")).toBe(false);
      await actions.confirm()?.run(false);
      expect(calls.filter((call) => call.cmd === "worktree_remove").map((call) => call.args)).toEqual([
        { path: "/r", worktree: "/w/repo-feature", force: false, deleteBranch: false },
        { path: "/r", worktree: "/w/repo-fix", force: true, deleteBranch: false },
      ]);
      expect(closed).toEqual(["/w/repo-feature", "/w/repo-fix"]);
      expect(calls.some((call) => call.cmd === "repo_open")).toBe(true);
    });

    it("uses the plain wording when no worktree has changes", async () => {
      const { actions } = setup(() => null, [main, feature, spare]);

      await actions.removeMany(["/w/repo-feature", "/w/repo-spare"]);

      expect(actions.confirm()?.copy).toMatchObject({ title: "Remove 2 worktrees?", confirmLabel: "Remove worktrees" });
    });

    it("refuses the whole selection with the reason of the first worktree that cannot be removed, asking nothing", async () => {
      const { actions, notices, calls } = setup(() => null);

      await actions.removeMany(["/w/repo-feature", "/w/repo"]);

      expect(actions.confirm()).toBeUndefined();
      expect(notices).toEqual(["This worktree is open here; switch to another to remove it"]);
      expect(calls.some((call) => call.cmd === "worktree_remove")).toBe(false);
    });

    it("stops at the first refused removal and reports it", async () => {
      const { actions, calls, closed, session } = setup((call) => {
        if (call.cmd === "worktree_remove" && call.args.worktree === "/w/repo-feature") throw rejection("git_failed", "could not remove /w/repo-feature");
        return null;
      }, [main, feature, spare]);

      await actions.removeMany(["/w/repo-feature", "/w/repo-spare"]);
      await actions.confirm()?.run(false);

      expect(calls.filter((call) => call.cmd === "worktree_remove")).toHaveLength(1);
      expect(closed).toEqual([]);
      expect(session.notice()).toBe("Worktree remove failed: could not remove repo-feature");
    });
  });

  describe("integrate", () => {
    it("opens the target dialog for a worktree that can integrate, and refuses one that cannot with the reason", async () => {
      const { actions, notices } = setup(() => null);

      await actions.integrate("/w/repo-fix");
      expect(actions.dialog()).toBeUndefined();
      await actions.integrate("/w/repo-feature");

      expect(notices).toEqual(["Commit or stash the changes in this worktree first"]);
      const dialog = actions.dialog();
      expect(dialog?.kind === "integrate" && dialog.worktree.path).toBe("/w/repo-feature");
    });

    it("runs the core integration, reports the result, and closes the tab of a cleaned-up worktree", async () => {
      const { actions, calls, closed, notices } = setup((call) => (call.cmd === "worktree_integrate" ? { kind: "integrated", target_sha: "abcdef1234567", cleaned_up: true } : null));
      await actions.integrate("/w/repo-feature");

      const failure = await actions.submitIntegrate("feature/x", "/w/repo-feature", "main", true);

      expect(failure).toBeUndefined();
      expect(calls.find((call) => call.cmd === "worktree_integrate")?.args).toEqual({ path: "/r", worktree: "/w/repo-feature", target: "main", cleanup: true });
      expect(notices.at(-1)).toBe("Integrated feature/x into main at abcdef1 and removed the worktree.");
      expect(closed).toEqual(["/w/repo-feature"]);
      expect(actions.dialog()).toBeUndefined();
    });

    it("keeps the tab of a worktree that stays", async () => {
      const { actions, closed } = setup((call) => (call.cmd === "worktree_integrate" ? { kind: "integrated", target_sha: "abcdef1234567", cleaned_up: false } : null));
      await actions.integrate("/w/repo-feature");

      await actions.submitIntegrate("feature/x", "/w/repo-feature", "main", false);

      expect(closed).toEqual([]);
    });

    it("routes a rebase that stopped on conflicts to the worktree that holds it", async () => {
      const { actions, opened, notices } = setup((call) => (call.cmd === "worktree_integrate" ? { kind: "conflicts", worktree: "/w/repo-feature" } : null));
      await actions.integrate("/w/repo-feature");

      await actions.submitIntegrate("feature/x", "/w/repo-feature", "main", true);

      expect(opened).toEqual(["/w/repo-feature"]);
      expect(notices.at(-1)).toBe("Rebase of feature/x onto main stopped on conflicts");
      expect(actions.dialog()).toBeUndefined();
    });

    it("returns a refusal for the dialog and keeps it open", async () => {
      const { actions } = setup((call) => {
        if (call.cmd === "worktree_integrate") throw rejection("operation_in_progress", "a rebase is in progress in /w/repo");
        return null;
      });
      await actions.integrate("/w/repo-feature");

      expect(await actions.submitIntegrate("feature/x", "/w/repo-feature", "main", false)).toBe("a rebase is in progress in /w/repo");
      expect(actions.dialog()?.kind).toBe("integrate");
    });
  });
});
