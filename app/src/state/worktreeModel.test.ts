import { describe, expect, it } from "vitest";
import type { WorktreeStatus } from "../ipc/bindings/WorktreeStatus";
import {
  branchDeleteBlock,
  createBlock,
  createPrefill,
  defaultIntegrationTarget,
  destinationProblem,
  existingBranchChoices,
  flagsOf,
  integrateBlock,
  integrateCopy,
  integrationNotice,
  integrationTargets,
  laneLabel,
  newBranchProblem,
  removeBlock,
  removeCopy,
  startPointChoices,
} from "./worktreeModel";

const lane = (overrides: Partial<WorktreeStatus>): WorktreeStatus => ({ path: "/w/repo", head: "a".repeat(40), branch: "main", bare: false, locked: false, prunable: false, current: false, dirty: false, ...overrides });

const main = lane({});
const feature = lane({ path: "/w/repo-feature", branch: "feature/x", current: true });
const fix = lane({ path: "/w/repo-fix", branch: "fix", dirty: true });
const detached = lane({ path: "/w/repo-detached", branch: null });
const all = [main, feature, fix, detached];

describe("worktree lanes", () => {
  it("labels a lane with its branch, else bare or detached", () => {
    expect(laneLabel(feature)).toBe("feature/x");
    expect(laneLabel(detached)).toBe("detached");
    expect(laneLabel(lane({ branch: null, bare: true }))).toBe("bare");
  });

  it("names every state of a lane in text, in a fixed order", () => {
    expect(flagsOf(lane({ current: true, dirty: true, locked: true, prunable: true }))).toEqual(["current", "changes", "locked", "missing"]);
    expect(flagsOf(main)).toEqual([]);
  });
});

describe("removing a worktree", () => {
  it("is blocked for the worktree open here, the main worktree, and a locked worktree, each with its reason", () => {
    expect(removeBlock(feature, all)).toBe("This worktree is open here; switch to another to remove it");
    expect(removeBlock(main, all)).toBe("The main worktree cannot be removed");
    expect(removeBlock(lane({ path: "/w/repo-lock", locked: true }), all)).toBe("repo-lock is locked; unlock it first");
    expect(removeBlock(fix, all)).toBeUndefined();
  });

  it("asks once, and again with force for a worktree with changes, naming what is lost and the snapshot taken", () => {
    const plain = removeCopy(feature, false, all);
    expect(plain).toMatchObject({ title: "Remove the worktree at /w/repo-feature?", confirmLabel: "Remove worktree", names: ["/w/repo-feature"] });
    expect(plain.consequences.join(" ")).toContain("The folder is deleted from disk");
    expect(plain.option?.detail.off).toBe("feature/x stays as a branch.");
    expect(plain.option?.detail.on).toContain("only if it is fully merged");

    const forced = removeCopy(fix, true, all);
    expect(forced).toMatchObject({ title: "Remove the worktree at /w/repo-fix and discard its changes?", confirmLabel: "Remove and discard changes" });
    expect(forced.consequences.join(" ")).toContain("uncommitted changes and untracked files");
    expect(forced.consequences.join(" ")).toContain("safety snapshot");
  });
});

describe("deleting the branch of a removed worktree", () => {
  it("qualifies a branch that only this worktree holds", () => {
    expect(branchDeleteBlock(fix, all)).toBeUndefined();
    expect(removeCopy(fix, false, all).option).toMatchObject({ label: "Also delete the branch fix", checked: false });
    expect(removeCopy(fix, false, all).option?.disabledReason).toBeUndefined();
  });

  it("names the reason for a detached HEAD, the main worktree's branch, the branch open here, and a branch held by another worktree", () => {
    const sharedWithMain = lane({ path: "/w/repo-main-copy", branch: "main" });
    const sharedWithHere = lane({ path: "/w/repo-here-copy", branch: "feature/x" });
    const sharedWithFix = lane({ path: "/w/repo-fix-copy", branch: "fix" });

    expect(branchDeleteBlock(detached, all)).toBe("repo-detached has a detached HEAD, so there is no branch to delete");
    expect(branchDeleteBlock(sharedWithMain, [...all, sharedWithMain])).toBe("main is the branch of the main worktree");
    expect(branchDeleteBlock(sharedWithHere, [...all, sharedWithHere])).toBe("feature/x is the branch checked out here");
    expect(branchDeleteBlock(sharedWithFix, [...all, sharedWithFix])).toBe("fix is also checked out in /w/repo-fix");
  });

  it("shows the reason on a disabled, unchecked option even when the choice was carried over", () => {
    const option = removeCopy(detached, false, all, true).option;

    expect(option).toMatchObject({ label: "Also delete the branch", checked: false, disabledReason: "repo-detached has a detached HEAD, so there is no branch to delete" });
  });
});

describe("integrating a worktree", () => {
  it("offers the branches checked out in the other worktrees as targets, preferring main", () => {
    expect(integrationTargets(feature, all).map((target) => target.branch)).toEqual(["main", "fix"]);
    expect(defaultIntegrationTarget(integrationTargets(feature, all))).toBe("main");
    expect(defaultIntegrationTarget(integrationTargets(main, all))).toBe("feature/x");
    expect(defaultIntegrationTarget([])).toBe("");
  });

  it("is blocked without a branch, with changes, while missing or locked, or without another worktree to integrate into", () => {
    expect(integrateBlock(detached, all)).toBe("Check out a branch in this worktree first");
    expect(integrateBlock(fix, all)).toBe("Commit or stash the changes in this worktree first");
    expect(integrateBlock(lane({ path: "/w/gone", branch: "gone", prunable: true }), all)).toBe("This worktree is missing from disk");
    expect(integrateBlock(main, [main])).toBe("No other worktree has a branch checked out to integrate into");
    expect(integrateBlock(feature, all)).toBeUndefined();
  });

  it("states the exact sequence, with and without cleanup", () => {
    const plain = integrateCopy(feature, "main", false);
    expect(plain.title).toBe("Integrate feature/x into main?");
    expect(plain.consequences).toEqual(["Rebase feature/x onto main in /w/repo-feature, fast-forward main to it, so the history stays linear.", "The worktree and feature/x are kept."]);
    expect(plain.confirmLabel).toBe("Integrate");

    const cleaned = integrateCopy(feature, "main", true);
    expect(cleaned.consequences[1]).toBe("Remove the worktree at /w/repo-feature and delete the branch feature/x.");
  });

  it("reports the outcome and routes a stopped rebase to the worktree that holds it", () => {
    expect(integrationNotice({ kind: "integrated", target_sha: "abcdef1234567890", cleaned_up: false }, "feature/x", "main")).toBe("Integrated feature/x into main at abcdef1.");
    expect(integrationNotice({ kind: "integrated", target_sha: "abcdef1234567890", cleaned_up: true }, "feature/x", "main")).toBe("Integrated feature/x into main at abcdef1 and removed the worktree.");
    expect(integrationNotice({ kind: "conflicts", worktree: "/w/repo-feature" }, "feature/x", "main")).toBe("Rebase of feature/x onto main stopped on conflicts");
  });
});

describe("creating a worktree", () => {
  const branches = ["main", "feature/x", "fix", "spare"];

  it("checks a new branch name against the existing names and requires a name", () => {
    expect(newBranchProblem("", branches)).toBe("Enter a branch name");
    expect(newBranchProblem("fix", branches)).toBe("A branch named fix already exists");
    expect(newBranchProblem("fresh", branches)).toBeUndefined();
  });

  it("offers only the local branches no worktree holds, and HEAD then the branches and tags as start points", () => {
    expect(existingBranchChoices(branches, all)).toEqual(["spare"]);
    expect(startPointChoices(branches, ["origin/main"], ["v1"])).toEqual([
      { value: "", label: "Current HEAD" },
      { value: "refs/heads/main", label: "main" },
      { value: "refs/heads/feature/x", label: "feature/x" },
      { value: "refs/heads/fix", label: "fix" },
      { value: "refs/heads/spare", label: "spare" },
      { value: "refs/remotes/origin/main", label: "origin/main" },
      { value: "refs/tags/v1", label: "v1" },
    ]);
  });

  it("prefills an existing branch no worktree holds, and otherwise a new branch started from the ref", () => {
    const repository = { branches, remotes: ["origin"], worktrees: all };

    expect(createPrefill({ kind: "local_branch", name: "spare", remoteName: undefined, startPoint: "abc1234" }, repository)).toEqual({ mode: "existing", branch: "spare", start: "" });
    expect(createPrefill({ kind: "local_branch", name: "feature/x", remoteName: undefined, startPoint: "refs/heads/feature/x" }, repository)).toEqual({ mode: "new", branch: "", start: "refs/heads/feature/x" });
    expect(createPrefill({ kind: "remote_branch", name: "origin/topic/y", startPoint: "abc1234" }, repository)).toEqual({ mode: "new", branch: "topic/y", start: "refs/remotes/origin/topic/y" });
    expect(createPrefill({ kind: "tag", name: "v1", startPoint: "abc1234" }, repository)).toEqual({ mode: "new", branch: "", start: "refs/tags/v1" });
  });

  it("needs a full path for the folder", () => {
    expect(destinationProblem("")).toBe("Enter the folder for the worktree");
    expect(destinationProblem("relative/dir")).toBe("Use a full path, starting with /");
    expect(destinationProblem("/w/new")).toBeUndefined();
  });

  it("states why creating is not possible yet", () => {
    expect(createBlock("new", "", "/w/x", ["main"])).toBe("Enter a branch name");
    expect(createBlock("new", "fresh", "", ["main"])).toBe("Enter the folder for the worktree");
    expect(createBlock("existing", "", "/w/x", ["main"])).toBe("Choose a branch");
    expect(createBlock("new", "fresh", "/w/x", ["main"])).toBeUndefined();
    expect(createBlock("existing", "spare", "/w/x", ["main"])).toBeUndefined();
  });
});
