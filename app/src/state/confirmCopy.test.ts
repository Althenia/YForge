import { describe, expect, it } from "vitest";
import type { DiffHunk } from "../ipc/bindings/DiffHunk";
import type { FileChange } from "../ipc/bindings/FileChange";
import type { RevisionRange } from "../ipc/bindings/RevisionRange";
import {
  removeConnectionCopy,
  removeGitHostCopy,
  removeJiraConnectionCopy,
  removeProviderCopy,
  clearCrashesCopy,
  closeGroupCopy,
  closeTabsCopy,
  clearHistoryCopy,
  clearUsageCopy,
  deleteBranchAndRemoteCopy,
  deleteBranchCopy,
  deleteWorktreeBranchCopy,
  deleteRemoteBranchCopy,
  deleteRemoteTagCopy,
  deleteTagCopy,
  moveTagCopy,
  detachCopy,
  removeRemoteCopy,
  discardFilesCopy,
  discardFolderCopy,
  discardHunkCopy,
  discardLinesCopy,
  dropStashCopy,
  forcePushCopy,
  ignoreFilesCopy,
  pushBlockedCopy,
  pullStashKeptCopy,
  rebaseCopy,
  resetCopy,
  stashAndSwitchCopy,
  uncommittedTracked,
  undoForcePushCopy,
} from "./confirmCopy";

const file = (path: string, area: FileChange["area"]): FileChange => ({ path, original_path: null, area, status: area === "untracked" ? "untracked" : "modified" });

describe("discard confirmation copy", () => {
  it("names the file and the consequence for a tracked change", () => {
    const copy = discardFilesCopy([file("src/util.js", "unstaged")]);
    expect(copy.title).toBe("Discard changes to src/util.js?");
    expect(copy.names).toEqual(["src/util.js"]);
    expect(copy.confirmLabel).toBe("Discard changes");
    expect(copy.consequences).toHaveLength(1);
    expect(copy.consequences[0]).toBe(
      "The file returns to its staged content, or to the last commit where nothing is staged. Undo can restore the unstaged edits from a snapshot taken before discarding, while the file is unchanged since; without a snapshot they are lost.",
    );
  });

  it("says an untracked file is deleted from disk", () => {
    const copy = discardFilesCopy([file("notes/todo.md", "untracked")]);
    expect(copy.title).toBe("Delete notes/todo.md?");
    expect(copy.confirmLabel).toBe("Delete file");
    expect(copy.consequences[0]).toBe(
      "This untracked file is removed from disk. It is in no commit, so Git cannot recover it. Undo can restore it from a snapshot taken before deleting; without a snapshot it is gone.",
    );
  });

  it("states both consequences when tracked and untracked files are mixed", () => {
    const copy = discardFilesCopy([file("a", "unstaged"), file("b", "untracked"), file("c", "untracked")]);
    expect(copy.title).toBe("Discard changes to 3 files?");
    expect(copy.consequences).toHaveLength(2);
    expect(copy.consequences[1]).toContain("2 untracked files are removed from disk");
    expect(copy.consequences[1]).toContain("Undo can restore them from a snapshot taken before deleting");
    expect(copy.confirmLabel).toBe("Discard changes");
  });

  it("names the folder and its file count, keeps the file consequences, and labels the danger button in text", () => {
    const copy = discardFolderCopy("src/ui", [file("src/ui/a.ts", "unstaged"), file("src/ui/b.ts", "untracked"), file("src/ui/c.ts", "untracked")]);
    expect(copy.title).toBe("Discard all changes in src/ui/ (3 files)?");
    expect(copy.names).toEqual(["src/ui/a.ts", "src/ui/b.ts", "src/ui/c.ts"]);
    expect(copy.confirmLabel).toBe("Discard all changes");
    expect(copy.neutral).toBeUndefined();
    expect(copy.consequences).toEqual(discardFilesCopy([file("a", "unstaged"), file("b", "untracked"), file("c", "untracked")]).consequences);
  });

  it("counts one file in the singular", () => {
    expect(discardFolderCopy("src", [file("src/a.ts", "unstaged")]).title).toBe("Discard all changes in src/ (1 file)?");
  });

  it("describes a hunk discard with its line range", () => {
    const hunk: DiffHunk = { old_start: 3, old_lines: 7, new_start: 3, new_lines: 7, heading: "", lines: [] };
    const copy = discardHunkCopy("src/util.js", hunk);
    expect(copy.title).toBe("Discard this hunk?");
    expect(copy.names).toEqual(["src/util.js · lines 3–9"]);
    expect(copy.confirmLabel).toBe("Discard hunk");
    expect(copy.consequences).toEqual([
      "Its lines return to their content in the index. Undo can restore the edit from a snapshot taken before discarding, while the file is unchanged since; without a snapshot it is lost.",
    ]);
  });
});

describe("staged discard and ignore confirmation copy", () => {
  it("says a staged file loses its staged and unstaged changes and that Undo restores both", () => {
    const copy = discardFilesCopy([file("a.ts", "staged"), file("b.ts", "staged")]);

    expect(copy.title).toBe("Discard changes to 2 files?");
    expect(copy.names).toEqual(["a.ts", "b.ts"]);
    expect(copy.confirmLabel).toBe("Discard changes");
    expect(copy.consequences).toEqual([
      "These files lose their staged and unstaged changes and return to the last commit; a file that is new is removed from disk. Undo can restore their staged and working tree content from a snapshot taken before discarding, while the files are unchanged since.",
    ]);
  });

  it("words one staged file for that file", () => {
    const copy = discardFilesCopy([file("a.ts", "staged")]);

    expect(copy.title).toBe("Discard changes to a.ts?");
    expect(copy.consequences[0]).toMatch(/^This file loses its staged and unstaged changes and returns to the last commit; /);
  });

  it("names the files Git stops tracking when ignoring tracked files, and asks for a neutral confirmation", () => {
    const copy = ignoreFilesCopy([file("a.ts", "unstaged"), file("b.ts", "staged")]);

    expect(copy.title).toBe("Ignore 2 files and stop tracking them?");
    expect(copy.names).toEqual(["a.ts", "b.ts"]);
    expect(copy.confirmLabel).toBe("Ignore and untrack");
    expect(copy.neutral).toBe(true);
    expect(copy.consequences).toEqual([
      "Each path is added to .gitignore, and the files are removed from Git's index so the next commit deletes them from the repository. They stay on disk.",
    ]);
  });
});

describe("line discard confirmation copy", () => {
  const hunk: DiffHunk = { old_start: 3, old_lines: 7, new_start: 3, new_lines: 7, heading: "", lines: [] };

  it("counts the selected lines and names the hunk range", () => {
    const copy = discardLinesCopy("src/util.js", hunk, 2);
    expect(copy.title).toBe("Discard 2 selected lines?");
    expect(copy.names).toEqual(["src/util.js · lines 3–9"]);
    expect(copy.confirmLabel).toBe("Discard lines");
    expect(copy.consequences[0]).toContain("Undo can restore");
  });

  it("uses the singular for one line", () => {
    expect(discardLinesCopy("a.txt", hunk, 1).title).toBe("Discard 1 selected line?");
  });
});

describe("branch and stash confirmations", () => {
  it("states the consequence of a detached checkout and mentions stashing only when dirty", () => {
    const clean = detachCopy("v1.0", false);
    const dirty = detachCopy("abc1234", true);

    expect(clean.title).toBe("Check out v1.0 as a detached HEAD?");
    expect(clean.consequences.join(" ")).toMatch(/belong to no branch/);
    expect(clean.consequences.join(" ")).not.toMatch(/stash/);
    expect(dirty.consequences.join(" ")).toMatch(/stash them/);
    expect(clean.neutral).toBe(true);
  });

  it("explains that stash and switch keeps the changes in the stash list and offers them back on return", () => {
    const copy = stashAndSwitchCopy("feature/x", "main");

    expect(copy.title).toBe("Stash your changes and switch to feature/x?");
    expect(copy.confirmLabel).toBe("Stash and switch");
    expect(copy.consequences.join(" ")).toMatch(/stashed first, kept in the stash list, and offered back when you return to main/);
    expect(stashAndSwitchCopy("feature/x", undefined).consequences.join(" ")).toMatch(/kept in the stash list/);
  });

  it("names the remote and the undo limit when deleting a remote branch", () => {
    const copy = deleteRemoteBranchCopy("origin", "feature/x");

    expect(copy.title).toBe("Delete origin/feature/x from origin?");
    expect(copy.confirmLabel).toBe("Delete from origin");
    expect(copy.consequences[0]).toMatch(/removed from origin for everyone who fetches from it/);
    expect(copy.consequences.join(" ")).toMatch(/Undo/);
  });

  it("lists the commits only the local branch holds when deleting a branch with its remote branch", () => {
    const copy = deleteBranchAndRemoteCopy("topic", "origin", { count: 1, commits: [{ sha: "0123456789abcdef", summary: "Topic work" }] });

    expect(copy.title).toBe("Delete topic and origin/topic?");
    expect(copy.confirmLabel).toBe("Delete both");
    expect(copy.namesHeading).toBe("This commit is only on the local branch");
    expect(copy.names).toEqual(["0123456 Topic work"]);
    expect(copy.consequences.join(" ")).toMatch(/local branch is deleted first/);
    expect(deleteBranchAndRemoteCopy("topic", "origin", { count: 0, commits: [] }).names).toEqual([]);
  });

  it("describes worktree removal, dirty changes, unmerged commits, and remote deletion when deleting a worktree-held branch", () => {
    const clean = deleteWorktreeBranchCopy("topic", { path: "/w/topic", dirty: false }, { count: 0, commits: [] });
    expect(clean.title).toBe("Remove worktree and delete topic?");
    expect(clean.names).toEqual(["/w/topic"]);
    expect(clean.confirmLabel).toBe("Remove worktree and delete");
    expect(clean.warning).toBeUndefined();

    const dirty = deleteWorktreeBranchCopy(
      "topic",
      { path: "/w/topic", dirty: true },
      { count: 1, commits: [{ sha: "0123456789abcdef", summary: "Topic work" }] },
      "origin",
    );
    expect(dirty.title).toBe("Remove worktree and delete topic and origin/topic?");
    expect(dirty.confirmLabel).toBe("Remove and discard changes");
    expect(dirty.warning).toBe(true);
    expect(dirty.names).toEqual(["0123456 Topic work"]);
    expect(dirty.consequences.join(" ")).toContain("uncommitted changes");
    expect(dirty.consequences.join(" ")).toContain("origin/topic is removed from origin");
  });

  it("explains why a pull left the changes in the stash", () => {
    const copy = pullStashKeptCopy("pull_conflicts");
    expect(copy).toBe("The pull stopped on conflicts. Your changes come back when you complete or abort it.");
    expect(pullStashKeptCopy("restore_conflicts")).toBe("Restoring them conflicted with the pulled changes.");
    expect(pullStashKeptCopy("restore_failed")).toBe("Git could not restore them.");
  });

  it("names every commit a branch deletion would leave without a name", () => {
    const one = deleteBranchCopy("topic", { count: 1, commits: [{ sha: "0123456789abcdef", summary: "Topic work" }] });
    const two = deleteBranchCopy("topic", {
      count: 2,
      commits: [
        { sha: "aaaaaaaa1", summary: "Two" },
        { sha: "bbbbbbbb2", summary: "One" },
      ],
    });

    expect(one.names).toEqual(["0123456 Topic work"]);
    expect(one.consequences[0]).toMatch(/^This commit is on no other branch/);
    expect(two.names).toEqual(["aaaaaaa Two", "bbbbbbb One"]);
    expect(two.consequences[0]).toMatch(/^These 2 commits are on no other branch/);
    expect(deleteBranchCopy("topic", { count: 1200, commits: two.names.map((name) => ({ sha: name.slice(0, 7), summary: "x" })) }).consequences[0]).toMatch(/^These 1,200 commits are/);
    expect(deleteBranchCopy("topic", { count: 1200, commits: [] }).total).toBe(1200);
    expect(two.confirmLabel).toBe("Delete branch");
    expect(two.neutral).toBeUndefined();
  });

  it("confirms a stash drop by naming the stash and its message", () => {
    const copy = dropStashCopy({ index: 1, message: "On main: wip" });

    expect(copy.title).toBe("Drop stash@{1}?");
    expect(copy.names).toEqual(["On main: wip"]);
    expect(copy.confirmLabel).toBe("Drop stash");
    expect(copy.consequences.join(" ")).toMatch(/Recovery/);
    expect(copy.consequences.join(" ")).not.toMatch(/cannot be restored/);
  });
});

describe("force push with lease copy", () => {
  const lease = { remote: "origin", branch: "feature/greeting", remote_ref: "refs/heads/feature/greeting", expected_sha: "f86d53a9999", local_sha: "a".repeat(40) };

  it("lists the remote commits that will be replaced and states the lease", () => {
    const copy = forcePushCopy({
      lease,
      upstream: "origin/feature/greeting",
      replaced: {
        count: 2,
        commits: [
          { sha: "f86d53a9999", summary: "Personalize greeting" },
          { sha: "e2b1c09aaaa", summary: "Tweak greeting" },
        ],
      },
      protection: "unknown",
    });

    expect(copy.title).toBe("Force Push with Lease");
    expect(copy.confirmLabel).toBe("Force Push with Lease");
    expect(copy.namesHeading).toBe("These remote-only commits will be discarded from the remote branch");
    expect(copy.names).toEqual(["f86d53a Personalize greeting", "e2b1c09 Tweak greeting"]);
    expect(copy.lead).toContain("origin · refs/heads/feature/greeting");
    expect(copy.details).toEqual([
      { label: "Target", value: "origin · refs/heads/feature/greeting", mono: true },
      {
        label: "Branch protection",
        value: "Remote branch protection cannot be verified locally. Server protection rules and hooks still apply.",
        tone: "default",
      },
      { label: "Local tip", value: lease.local_sha, mono: true },
      { label: "Expected remote tip", value: lease.expected_sha, mono: true },
    ]);
    expect(copy.consequences.join(" ")).toContain("Pinned to the expected remote tip above");
    expect(copy.warning).toBe(true);
    expect(copy.neutral).toBeUndefined();
  });

  it("preserves full 64-character SHA-256 tips and default-branch protection warnings", () => {
    const sha256Lease = {
      remote: "origin",
      branch: "main",
      remote_ref: "refs/heads/main",
      local_sha: "1".repeat(64),
      expected_sha: "2".repeat(64),
    };
    const copy = forcePushCopy({
      lease: sha256Lease,
      upstream: "origin/main",
      replaced: { count: 1, commits: [{ sha: sha256Lease.expected_sha, summary: "Remote SHA-256 tip" }] },
      protection: "default_branch",
    });

    expect(copy.details?.find((detail) => detail.label === "Local tip")).toEqual({
      label: "Local tip",
      value: sha256Lease.local_sha,
      mono: true,
    });
    expect(copy.details?.find((detail) => detail.label === "Expected remote tip")).toEqual({
      label: "Expected remote tip",
      value: sha256Lease.expected_sha,
      mono: true,
    });
    expect(copy.details?.find((detail) => detail.label === "Branch protection")).toMatchObject({
      tone: "attention",
    });
  });

  it("counts every replaced commit when only a preview of them was fetched", () => {
    const commits = Array.from({ length: 20 }, (_, index) => ({ sha: `${index}abcdef0123`, summary: `Remote ${index}` }));
    const copy = forcePushCopy({ lease, upstream: "origin/x", replaced: { count: 25, commits } });

    expect(copy.total).toBe(25);
    expect(copy.names).toHaveLength(20);
  });

  it("uses the singular for one replaced commit", () => {
    const copy = forcePushCopy({ lease, upstream: "origin/x", replaced: { count: 1, commits: [{ sha: "f86d53a9999", summary: "Only" }] } });

    expect(copy.namesHeading).toBe("This remote-only commit will be discarded from the remote branch");
  });
});

describe("push blocked recovery copy", () => {
  it("offers Pull to update as safe default and conditional Review force-push… with policy and dirty-worktree details", () => {
    const copy = pushBlockedCopy({
      branch: "feature/topic",
      upstream: "origin/feature/topic",
      remote: "origin",
      remoteRef: "refs/heads/feature/topic",
      pullMode: "rebase",
      ahead: 2,
      behind: 1,
      dirtyFiles: 3,
      canReviewForcePush: true,
    });

    expect(copy.title).toBe("Remote has newer commits");
    expect(copy.confirmLabel).toBe("Pull to update");
    expect(copy.neutral).toBe(true);
    expect(copy.defaultFocus).toBe("confirm");
    expect(copy.secondaryAction).toEqual({ label: "Review force-push…" });
    expect(copy.details).toContainEqual({ label: "Target", value: "origin · refs/heads/feature/topic", mono: true });
    expect(copy.details).toContainEqual({ label: "Pull policy", value: "Rebase" });
    expect(copy.details?.find((d) => d.label === "Uncommitted changes")?.tone).toBe("attention");
    expect(copy.consequences.join(" ")).toContain("never pushes automatically afterward");
  });

  it("withholds Review force-push… when disallowed or unverified, preserving default-branch protection awareness", () => {
    const disallowed = pushBlockedCopy({
      branch: "main",
      upstream: "origin/main",
      remote: "origin",
      remoteRef: "refs/heads/main",
      pullMode: "fast_forward_only",
      ahead: 1,
      behind: 2,
      dirtyFiles: 0,
      canReviewForcePush: false,
      forcePushWithheldReason: "The remote disallows non-fast-forward pushes on this branch.",
      protection: { kind: "disallowed", tone: "danger", label: "Disallowed" },
    });

    expect(disallowed.secondaryAction).toBeUndefined();
    expect(disallowed.details).toContainEqual({
      label: "Force push",
      value: "The remote disallows non-fast-forward pushes on this branch.",
      tone: "danger",
    });

    const unverifiedDefault = pushBlockedCopy({
      branch: "main",
      upstream: "origin/main",
      remote: "origin",
      remoteRef: "refs/heads/main",
      pullMode: "fast_forward_or_merge",
      ahead: 1,
      behind: 1,
      dirtyFiles: 0,
      canReviewForcePush: false,
      forcePushWithheldReason:
        "Remote force-push capability and branch protection could not be independently verified for this target, so Review force-push is withheld.",
      protection: {
        kind: "default_branch",
        tone: "attention",
        label: "Protected or default branch (main). Remote protection cannot be verified locally.",
      },
    });

    expect(unverifiedDefault.secondaryAction).toBeUndefined();
    expect(unverifiedDefault.details?.find((d) => d.label === "Branch protection")?.tone).toBe("attention");
    expect(unverifiedDefault.details?.find((d) => d.label === "Force push")?.tone).toBe("attention");
  });
});

const range = (...summaries: string[]): RevisionRange => ({ count: summaries.length, commits: summaries.map((summary, index) => ({ sha: `${index}abcdef0123`, summary })) });

describe("rebase confirmation", () => {
  it("names the branches and lists the commits that are replayed", () => {
    const copy = rebaseCopy("feature", "origin/main", range("One", "Two"));

    expect(copy.title).toBe("Rebase feature onto origin/main?");
    expect(copy.lead).toBe("2 commits on feature are replayed on top of origin/main.");
    expect(copy.names).toEqual(["0abcdef One", "1abcdef Two"]);
    expect(copy.neutral).toBe(true);
    expect(copy.consequences.join(" ")).toMatch(/reflog/);
  });

  it("carries the true commit total when only a preview of the commits was fetched", () => {
    const preview: RevisionRange = { count: 5000, commits: Array.from({ length: 20 }, (_, index) => ({ sha: `${index}abcdef0123`, summary: `Commit ${index}` })) };

    expect(rebaseCopy("feature", "main", preview).total).toBe(5000);
    expect(rebaseCopy("feature", "main", preview).lead).toBe("5,000 commits on feature are replayed on top of main.");
  });

  it("says the branch only moves forward when it has no commits of its own", () => {
    const copy = rebaseCopy("feature", "main", range());

    expect(copy.lead).toBe("feature has no commits of its own, so it simply moves forward to main.");
    expect(copy.names).toEqual([]);
  });
});

describe("reset confirmation", () => {
  const files = [file("a.txt", "unstaged"), file("b.txt", "staged"), file("b.txt", "unstaged"), file("scratch.txt", "untracked")];

  it("lists only tracked uncommitted paths once each", () => {
    expect(uncommittedTracked(files)).toEqual(["a.txt", "b.txt"]);
  });

  it("states what each non-destructive mode keeps and keeps the primary action neutral", () => {
    const soft = resetCopy("soft", "main", "abc1234", range("One"), files);
    const mixed = resetCopy("mixed", "main", "abc1234", range("One"), files);

    expect(soft.title).toBe("Soft reset main to abc1234?");
    expect(soft.consequences[0]).toMatch(/stay staged/);
    expect(mixed.consequences[0]).toMatch(/unstaged/);
    for (const copy of [soft, mixed]) {
      expect(copy.neutral).toBe(true);
      expect(copy.also).toBeUndefined();
      expect(copy.names).toEqual(["0abcdef One"]);
    }
  });

  it("makes a hard reset a danger confirmation that names the uncommitted changes that would be discarded", () => {
    const copy = resetCopy("hard", "main", "abc1234", range("One", "Two"), files);

    expect(copy.title).toBe("Hard reset main to abc1234?");
    expect(copy.neutral).toBe(false);
    expect(copy.warning).toBe(true);
    expect(copy.confirmLabel).toBe("Hard reset");
    expect(copy.also).toEqual({ heading: "2 uncommitted changes will be lost", names: ["a.txt", "b.txt"] });
    expect(copy.namesHeading).toBe("2 commits leave main");
    expect(copy.consequences.join(" ")).toMatch(/Untracked files are kept/);
    expect(copy.consequences.join(" ")).toMatch(/Recovery, Reflog/);
    expect(copy.consequences.join(" ")).toMatch(/Recovery, Safety snapshots/);
  });

  it("carries the true commit total when only a preview of the commits was fetched", () => {
    const preview: RevisionRange = { count: 5000, commits: Array.from({ length: 20 }, (_, index) => ({ sha: `${index}abcdef0123`, summary: `Commit ${index}` })) };
    const copy = resetCopy("hard", "main", "abc1234", preview, []);

    expect(copy.total).toBe(5000);
    expect(copy.namesHeading).toBe("5,000 commits leave main");
  });

  it("says a clean hard reset loses no uncommitted changes and that nothing leaves when the target is ahead", () => {
    const copy = resetCopy("hard", "main", "abc1234", range(), [file("x", "untracked")]);

    expect(copy.also).toBeUndefined();
    expect(copy.consequences).toContain("There are no uncommitted changes to lose.");
    expect(copy.consequences.join(" ")).toMatch(/No commits leave main/);
    expect(copy.namesHeading).toBeUndefined();
  });
});

describe("tag delete confirmations", () => {
  it("offers the origin copy as an option that is on by default, and off with the reason when there is no origin", () => {
    expect(deleteTagCopy("v1", "origin").option).toMatchObject({ label: "Also delete v1 from origin", checked: true });
    expect(deleteTagCopy("v1", "origin").option?.disabledReason).toBeUndefined();
    expect(deleteTagCopy("v1", undefined).option).toMatchObject({ checked: false, disabledReason: "This repository has no origin remote" });
  });

  it("offers to force-push a moved tag to the remote, on by default, and disables it without a remote", () => {
    const copy = moveTagCopy("v1", "aaa", "bbb", "origin");
    expect(copy).toMatchObject({ title: "Move tag v1?", names: ["From aaa", "To bbb"], confirmLabel: "Move tag" });
    expect(copy.option).toMatchObject({ label: "Also force-push v1 to origin", checked: true });
    expect(copy.option?.detail.on).toContain("origin replaces its v1");
    expect(moveTagCopy("v1", "aaa", "bbb", undefined).option).toMatchObject({ checked: false, disabledReason: "This repository has no remote" });
  });

  it("separates the local delete from the remote delete and names the remote", () => {
    expect(deleteTagCopy("v1", "origin").option?.detail.off).toMatch(/stays until you delete it there/);
    const remote = deleteRemoteTagCopy("v1", "origin");
    expect(remote.title).toBe("Delete v1 from origin?");
    expect(remote.confirmLabel).toBe("Delete from origin");
    expect(remote.consequences[0]).toMatch(/Your local tag stays/);
    expect(remote.neutral).toBeUndefined();
  });
});

describe("remove remote copy", () => {
  it("names the remote and its address and states what is and is not deleted", () => {
    const copy = removeRemoteCopy("origin", "https://example.test/a.git");
    expect(copy.title).toBe("Remove remote origin");
    expect(copy.names).toEqual(["origin → https://example.test/a.git"]);
    expect(copy.consequences.join(" ")).toContain("Nothing changes on the remote itself");
    expect(copy.confirmLabel).toBe("Remove remote");
    expect(copy.neutral).toBeUndefined();
  });
});

describe("undo force push confirmation copy", () => {
  it("states the plan from the undo scope and what the remote and local branch end up as", () => {
    const scope = "Undo force push: force-pushes origin/main back to f86d53a with a lease on e2b1c09, so it is refused if the remote moved since";

    const copy = undoForcePushCopy(scope);

    expect(copy.title).toBe("Undo the force push?");
    expect(copy.warning).toBe(true);
    expect(copy.lead).toBe(scope);
    expect(copy.confirmLabel).toBe("Force push back");
    expect(copy.consequences.join(" ")).toMatch(/removed from it for everyone who fetches/);
    expect(copy.consequences.join(" ")).toMatch(/local branch is not changed/);
    expect(copy.consequences.join(" ")).toMatch(/moved since your force push, git refuses the push and nothing changes/);
  });
});

describe("diagnostics confirmation copy", () => {
  it("states what each clear deletes and that it cannot be undone from the diagnostics lists", () => {
    expect(clearUsageCopy()).toMatchObject({ title: "Delete all usage data?", confirmLabel: "Delete usage data" });
    expect(clearUsageCopy().consequences.join(" ")).toContain("cannot be undone");
    expect(clearCrashesCopy()).toMatchObject({ title: "Clear crash reports?", confirmLabel: "Clear crash reports" });
    expect(clearCrashesCopy().consequences.join(" ")).toContain("Export them first");
  });

  it("names the repository and warns that Undo stops reaching this session's operations", () => {
    const copy = clearHistoryCopy("sample");

    expect(copy.title).toBe("Clear activity history for sample?");
    expect(copy.consequences.join(" ")).toContain("Undo no longer reaches them");
    expect(copy.confirmLabel).toBe("Clear history");
  });
});

describe("close tab group confirmation copy", () => {
  it("names the group and its tabs and says the changes stay on disk and the repositories stay in Recent", () => {
    const copy = closeGroupCopy("Corp B", ["ledger", "gateway"]);

    expect(copy).toEqual({
      title: "Close the Corp B group?",
      namesHeading: "Closes 2 tabs:",
      names: ["ledger", "gateway"],
      consequences: ["Uncommitted changes stay on disk; the repositories stay in Recent."],
      confirmLabel: "Close 2 tabs",
    });
    expect(closeGroupCopy("Solo", ["only"])).toMatchObject({ namesHeading: "Closes 1 tab:", confirmLabel: "Close 1 tab" });
  });
});

describe("close several tabs confirmation copy", () => {
  it("names a single tab with an operation in progress in a sentence and says closing the tab does not end the operation", () => {
    expect(closeTabsCopy(2, [{ name: "gateway", operation: "rebase" }])).toEqual({
      title: "Close 2 tabs?",
      lead: "gateway is in the middle of a rebase.",
      names: [],
      consequences: ["Closing its tab does not stop or undo the rebase; it stays in the repository until you continue or abort it there."],
      confirmLabel: "Close 2 tabs",
    });
  });

  it("lists several tabs with their operations", () => {
    expect(closeTabsCopy(3, [{ name: "ledger", operation: "cherry_pick" }, { name: "gateway", operation: "bisect" }])).toEqual({
      title: "Close 3 tabs?",
      namesHeading: "In progress:",
      names: ["ledger · cherry-pick", "gateway · bisect"],
      consequences: ["Closing a tab does not stop or undo its operation; it stays in the repository until you continue or abort it there."],
      confirmLabel: "Close 3 tabs",
    });
  });
});

describe("credential removal copy", () => {
  it("names the YForge database, not the Keychain, for provider, platform, and Jira secrets", () => {
    expect(removeProviderCopy("OpenRouter", []).consequences[0]).toBe("Any saved API key or sign-in token is deleted from the YForge database. Claude Code's own sign-in is not changed.");
    expect(removeConnectionCopy("Work", "github.com").consequences[0]).toContain("Its access token is deleted from the YForge database.");
    expect(removeJiraConnectionCopy("acme.atlassian.net", "Acme").consequences[0]).toContain("Its token is deleted from the YForge database.");
    for (const copy of [removeProviderCopy("A", []), removeConnectionCopy("W", "h"), removeJiraConnectionCopy("h", "n")]) expect(copy.consequences.join(" ")).not.toMatch(/Keychain/);
  });

  it("deletes the host's sign-in from the macOS Keychain and keeps SSH passphrases and typed passwords when a host identity is removed", () => {
    const text = removeGitHostCopy("github.com").consequences.join(" ");
    expect(text).toContain("YForge deletes this host's sign-in from the macOS Keychain");
    expect(text).toContain("saved key passphrases stay in the YForge database");
    expect(text).toContain("passwords typed at Git's prompt stay in Git's credential helper");
  });
});
