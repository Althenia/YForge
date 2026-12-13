import type { DiffHunk } from "../ipc/bindings/DiffHunk";
import type { FileChange } from "../ipc/bindings/FileChange";
import type { Operation } from "../ipc/bindings/Operation";
import type { ForcePushPlan } from "../ipc/bindings/ForcePushPlan";
import type { PullMode } from "../ipc/bindings/PullMode";
import type { ResetMode } from "../ipc/bindings/ResetMode";
import type { RevisionRange } from "../ipc/bindings/RevisionRange";
import type { StashEntry } from "../ipc/bindings/StashEntry";
import { hunkLineRange } from "./diffModel";
import { pullPolicyLabel, resolveBranchProtection, type ResolvedProtection } from "./pushFlow";

export type ConfirmDetail = {
  label: string;
  value: string;
  mono?: boolean;
  tone?: "default" | "attention" | "danger";
};

export type ConfirmSecondaryAction = {
  label: string;
  tone?: "default" | "danger";
};

export type ConfirmCopy = {
  title: string;
  consequences: string[];
  names: string[];
  total?: number;
  showAllNames?: boolean;
  confirmLabel: string;
  neutral?: boolean;
  warning?: boolean;
  lead?: string;
  details?: ConfirmDetail[];
  namesHeading?: string;
  also?: { heading: string; names: string[]; total?: number };
  option?: ConfirmOption;
  secondaryAction?: ConfirmSecondaryAction;
  defaultFocus?: "cancel" | "confirm";
};

export type ConfirmOption = { label: string; checked: boolean; disabledReason?: string; detail: { on: string; off: string } };

const formatCount = (count: number) => count.toLocaleString("en-US");

const plural = (count: number, one: string, many: string) => `${formatCount(count)} ${count === 1 ? one : many}`;

export function discardFilesCopy(files: readonly FileChange[]): ConfirmCopy {
  const untracked = files.filter((file) => file.area === "untracked");
  const staged = files.filter((file) => file.area === "staged");
  const tracked = files.length - untracked.length - staged.length;
  const consequences: string[] = [];
  if (tracked > 0) {
    consequences.push(
      tracked === 1
        ? "The file returns to its staged content, or to the last commit where nothing is staged. Undo can restore the unstaged edits from a snapshot taken before discarding, while the file is unchanged since; without a snapshot they are lost."
        : "The files return to their staged content, or to the last commit where nothing is staged. Undo can restore the unstaged edits from a snapshot taken before discarding, while the files are unchanged since; without a snapshot they are lost.",
    );
  }
  if (staged.length > 0) {
    consequences.push(
      staged.length === 1
        ? "This file loses its staged and unstaged changes and returns to the last commit; a file that is new is removed from disk. Undo can restore its staged and working tree content from a snapshot taken before discarding, while the file is unchanged since."
        : "These files lose their staged and unstaged changes and return to the last commit; a file that is new is removed from disk. Undo can restore their staged and working tree content from a snapshot taken before discarding, while the files are unchanged since.",
    );
  }
  if (untracked.length > 0) {
    consequences.push(
      untracked.length === 1
        ? "This untracked file is removed from disk. It is in no commit, so Git cannot recover it. Undo can restore it from a snapshot taken before deleting; without a snapshot it is gone."
        : `${untracked.length} untracked files are removed from disk. They are in no commit, so Git cannot recover them. Undo can restore them from a snapshot taken before deleting; without a snapshot they are gone.`,
    );
  }
  const only = files[0];
  const title =
    files.length === 1 && only !== undefined
      ? `${only.area === "untracked" ? "Delete" : "Discard changes to"} ${only.path}?`
      : `Discard changes to ${plural(files.length, "file", "files")}?`;
  const confirmLabel =
    files.length === 1 && untracked.length === 1 ? "Delete file" : untracked.length === files.length ? "Delete files" : "Discard changes";
  return { title, consequences, names: files.map((file) => file.path), confirmLabel };
}

export function ignoreFilesCopy(files: readonly FileChange[]): ConfirmCopy {
  return {
    title: `Ignore ${plural(files.length, "file", "files")} and stop tracking ${files.length === 1 ? "it" : "them"}?`,
    consequences: [
      files.length === 1
        ? "The path is added to .gitignore, and the file is removed from Git's index so the next commit deletes it from the repository. It stays on disk."
        : "Each path is added to .gitignore, and the files are removed from Git's index so the next commit deletes them from the repository. They stay on disk.",
    ],
    names: files.map((file) => file.path),
    confirmLabel: "Ignore and untrack",
    neutral: true,
  };
}

export function discardFolderCopy(folder: string, files: readonly FileChange[]): ConfirmCopy {
  return {
    ...discardFilesCopy(files),
    title: `Discard all changes in ${folder}/ (${plural(files.length, "file", "files")})?`,
    confirmLabel: "Discard all changes",
  };
}

export function discardHunkCopy(file: string, hunk: DiffHunk): ConfirmCopy {
  return {
    title: "Discard this hunk?",
    consequences: [
      "Its lines return to their content in the index. Undo can restore the edit from a snapshot taken before discarding, while the file is unchanged since; without a snapshot it is lost.",
    ],
    names: [`${file} · ${hunkLineRange(hunk)}`],
    confirmLabel: "Discard hunk",
  };
}

export function discardLinesCopy(file: string, hunk: DiffHunk, count: number): ConfirmCopy {
  return {
    title: `Discard ${count} selected ${count === 1 ? "line" : "lines"}?`,
    consequences: [
      "The selected lines return to their content in the index. Undo can restore the edit from a snapshot taken before discarding, while the file is unchanged since; without a snapshot it is lost.",
    ],
    names: [`${file} · ${hunkLineRange(hunk)}`],
    confirmLabel: "Discard lines",
  };
}

export function detachCopy(label: string, dirty: boolean): ConfirmCopy {
  const consequences = [
    "HEAD will point at this commit instead of a branch. Commits you make here belong to no branch and can be lost when you switch away.",
    "Create a branch here first if you want to keep new work.",
  ];
  if (dirty) consequences.push("You have local changes, so you will be offered to stash them before the switch.");
  return { title: `Check out ${label} as a detached HEAD?`, consequences, names: [], confirmLabel: "Check out detached", neutral: true };
}

export function stashAndSwitchCopy(label: string, from: string | undefined): ConfirmCopy {
  return {
    title: `Stash your changes and switch to ${label}?`,
    consequences: [
      "Your local changes would be overwritten by this switch.",
      from === undefined
        ? "They are stashed first and kept in the stash list."
        : `They are stashed first, kept in the stash list, and offered back when you return to ${from}.`,
    ],
    names: [],
    confirmLabel: "Stash and switch",
    neutral: true,
  };
}

export function deleteBranchCopy(name: string, lost: RevisionRange): ConfirmCopy {
  const count = lost.count;
  return {
    title: `Delete ${name}?`,
    consequences: [
      `${count === 1 ? "This commit is" : `These ${formatCount(count)} commits are`} on no other branch, remote branch, or tag, so deleting ${name} leaves ${count === 1 ? "it" : "them"} without a name. ${count === 1 ? "It" : "They"} can only be recovered through the reflog.`,
    ],
    names: lost.commits.map(commitLine),
    total: count,
    confirmLabel: "Delete branch",
  };
}

export function deleteBranchesCopy(names: readonly string[], lost: ReadonlyArray<{ branch: string; range: RevisionRange }>): ConfirmCopy {
  const commits = lost.flatMap((entry) => entry.range.commits.map((commit) => `${entry.branch}: ${commitLine(commit)}`));
  const total = lost.reduce((sum, entry) => sum + entry.range.count, 0);
  const copy: ConfirmCopy = {
    title: `Delete ${names.length} branches?`,
    consequences: ["The branches are deleted from this repository. Remote branches stay."],
    names: [...names],
    confirmLabel: "Delete branches",
  };
  if (total === 0) return copy;
  return {
    ...copy,
    consequences: [
      ...copy.consequences,
      `${total === 1 ? "One commit is" : `${formatCount(total)} commits are`} on no other branch, remote branch, or tag, so deleting ${total === 1 ? "it leaves it" : "them leaves them"} without a name. ${total === 1 ? "It" : "They"} can only be recovered through the reflog.`,
    ],
    also: { heading: "Commits left without a name", names: commits, total },
    warning: true,
  };
}

export function deleteRemoteBranchCopy(remote: string, name: string): ConfirmCopy {
  return {
    title: `Delete ${remote}/${name} from ${remote}?`,
    consequences: [
      `The branch is removed from ${remote} for everyone who fetches from it. A local branch of the same name stays.`,
      "Undo pushes the branch back to the commit this repository last saw for it, unless the name has been used again or that commit is unknown.",
    ],
    names: [],
    confirmLabel: `Delete from ${remote}`,
  };
}

export function deleteRemoteBranchesCopy(names: readonly string[]): ConfirmCopy {
  return {
    title: `Delete ${plural(names.length, "remote branch", "remote branches")}?`,
    namesHeading: "Branches on each remote",
    names: [...names],
    showAllNames: true,
    consequences: [
      "Each branch is removed from its listed remote for everyone who fetches from it. Local branches stay.",
      "Undo restores branches one at a time when the last known commit is available and the name has not been reused.",
    ],
    confirmLabel: "Delete remote branches",
  };
}

export function deleteBranchAndRemoteCopy(name: string, remote: string, lost: RevisionRange): ConfirmCopy {
  return {
    title: `Delete ${name} and ${remote}/${name}?`,
    consequences: [
      `The local branch is deleted first, then the branch is removed from ${remote} for everyone who fetches from it.`,
      "Each deletion is its own operation, so Undo restores them one at a time.",
    ],
    namesHeading: lost.count === 0 ? undefined : `${lost.count === 1 ? "This commit is" : "These commits are"} only on the local branch`,
    names: lost.commits.map(commitLine),
    total: lost.count,
    confirmLabel: "Delete both",
  };
}

export function deleteWorktreeBranchCopy(name: string, worktree: { path: string; dirty: boolean }, lost: RevisionRange, remote?: string): ConfirmCopy {
  const count = lost.count;
  const consequences = [
    `${name} is checked out in worktree ${worktree.path}.`,
    ...(worktree.dirty
      ? [
          "The worktree has uncommitted changes and untracked files that are deleted with the folder.",
          "A safety snapshot of them is saved first; restore it from Recovery while it is kept (30 days).",
        ]
      : ["The worktree folder is deleted from disk before deleting the branch."]),
    ...(count > 0
      ? [
          `${count === 1 ? "This commit is" : `These ${formatCount(count)} commits are`} on no other branch, remote branch, or tag, so deleting ${name} leaves ${count === 1 ? "it" : "them"} without a name. ${count === 1 ? "It" : "They"} can only be recovered through the reflog.`,
        ]
      : []),
    ...(remote === undefined
      ? []
      : [
          `Then ${remote}/${name} is removed from ${remote} for everyone who fetches from it.`,
        ]),
  ];
  return {
    title: remote === undefined ? `Remove worktree and delete ${name}?` : `Remove worktree and delete ${name} and ${remote}/${name}?`,
    consequences,
    namesHeading: count === 0 ? undefined : `${count === 1 ? "This commit is" : "These commits are"} only on ${name}`,
    names: count === 0 ? [worktree.path] : lost.commits.map(commitLine),
    total: count === 0 ? undefined : count,
    confirmLabel: worktree.dirty ? "Remove and discard changes" : remote === undefined ? "Remove worktree and delete" : "Remove and delete both",
    ...(worktree.dirty || count > 0 ? { warning: true } : {}),
  };
}

export function pullStashKeptCopy(reason: "pull_conflicts" | "restore_conflicts" | "restore_failed"): string {
  switch (reason) {
    case "pull_conflicts":
      return "The pull stopped on conflicts. Your changes come back when you complete or abort it.";
    case "restore_conflicts":
      return "Restoring them conflicted with the pulled changes.";
    case "restore_failed":
      return "Git could not restore them.";
  }
}

export function dropStashCopy(stash: Pick<StashEntry, "index" | "message">): ConfirmCopy {
  return {
    title: `Drop stash@{${stash.index}}?`,
    consequences: ["The stash is removed from the list and its changes are not applied anywhere. A snapshot of it is saved first; bring it back from Recovery, Lost commits or Safety snapshots."],
    names: [stash.message],
    confirmLabel: "Drop stash",
  };
}

export function dropStashesCopy(stashes: ReadonlyArray<Pick<StashEntry, "index" | "message">>): ConfirmCopy {
  return {
    title: `Drop ${stashes.length} stashes?`,
    consequences: ["The stashes are removed from the list and their changes are not applied anywhere. A snapshot of each is saved first; bring them back from Recovery, Lost commits or Safety snapshots."],
    names: stashes.map((stash) => `stash@{${stash.index}} ${stash.message}`),
    confirmLabel: "Drop stashes",
  };
}

export type PushBlockedInput = {
  branch: string;
  upstream: string;
  remote: string;
  remoteRef: string;
  pullMode: PullMode;
  ahead: number;
  behind: number;
  dirtyFiles: number;
  canReviewForcePush: boolean;
  forcePushWithheldReason?: string;
  protection?: ResolvedProtection;
};

export function pushBlockedCopy(input: PushBlockedInput): ConfirmCopy {
  const status =
    input.ahead > 0 && input.behind > 0
      ? `${plural(input.ahead, "local commit", "local commits")} ahead, ${plural(input.behind, "remote commit", "remote commits")} behind`
      : input.behind > 0
        ? `${plural(input.behind, "remote commit", "remote commits")} behind ${input.upstream}`
        : `Remote ${input.upstream} has commits not in local ${input.branch}`;
  const details: ConfirmDetail[] = [
    { label: "Target", value: `${input.remote} · ${input.remoteRef}`, mono: true },
    { label: "Branch status", value: status },
    { label: "Pull policy", value: pullPolicyLabel(input.pullMode) },
  ];
  if (input.dirtyFiles > 0) {
    details.push({
      label: "Uncommitted changes",
      value: `${plural(input.dirtyFiles, "local file has", "local files have")} uncommitted changes. Pull will stash them before updating and restore them afterward; if conflicts occur, they remain in a stash.`,
      tone: "attention",
    });
  }
  if (input.protection !== undefined && input.protection.kind === "default_branch") {
    details.push({
      label: "Branch protection",
      value: input.protection.label,
      tone: input.protection.tone,
    });
  }
  if (input.forcePushWithheldReason !== undefined) {
    details.push({
      label: "Force push",
      value: input.forcePushWithheldReason,
      tone: input.protection?.kind === "disallowed" ? "danger" : "attention",
    });
  } else if (input.protection !== undefined && input.protection.kind === "disallowed") {
    details.push({
      label: "Branch protection",
      value: input.protection.label,
      tone: input.protection.tone,
    });
  }
  const consequences = [
    "Pull to update applies your configured pull policy, surfaces any conflicts for resolution, and never pushes automatically afterward.",
  ];
  if (input.canReviewForcePush) {
    consequences.push(
      "Only choose Review force-push… if you intend to replace remote history with your local branch in a separate Force Push with Lease confirmation.",
    );
  } else if (input.forcePushWithheldReason === undefined) {
    consequences.push("Force-push is unavailable because remote status or capability could not be verified.");
  }
  return {
    title: "Remote has newer commits",
    warning: true,
    neutral: true,
    defaultFocus: "confirm",
    lead: `Normal push stopped to prevent overwriting commits on ${input.upstream}. Pull to update local ${input.branch} first.`,
    details,
    names: [],
    consequences,
    confirmLabel: "Pull to update",
    ...(input.canReviewForcePush ? { secondaryAction: { label: "Review force-push…" } } : {}),
  };
}

export function forcePushCopy(plan: ForcePushPlan): ConfirmCopy {
  const { lease, replaced } = plan;
  const protection = resolveBranchProtection(plan);
  return {
    title: "Force Push with Lease",
    warning: true,
    lead: `Replace ${lease.remote} · ${lease.remote_ref} with the reviewed tip of local ${lease.branch}?`,
    details: [
      { label: "Target", value: `${lease.remote} · ${lease.remote_ref}`, mono: true },
      { label: "Branch protection", value: protection.label, tone: protection.tone },
      { label: "Local tip", value: lease.local_sha, mono: true },
      { label: "Expected remote tip", value: lease.expected_sha, mono: true },
    ],
    namesHeading: `${replaced.count === 1 ? "This remote-only commit" : "These remote-only commits"} will be discarded from the remote branch`,
    names: replaced.commits.map(commitLine),
    total: replaced.count,
    consequences: [
      "This rewrites remote history and discards the listed remote-only commits from the remote branch.",
      "Pinned to the expected remote tip above: Git rejects the push without retrying if the remote tip has changed. Repository protections still apply.",
    ],
    confirmLabel: "Force Push with Lease",
  };
}

export function undoForcePushCopy(scope: string): ConfirmCopy {
  return {
    title: "Undo the force push?",
    warning: true,
    lead: scope,
    names: [],
    consequences: [
      "The remote branch moves back to the commit it had before your force push; the commits your force push put there are removed from it for everyone who fetches from it.",
      "Your local branch is not changed.",
      "If the remote branch has moved since your force push, git refuses the push and nothing changes.",
    ],
    confirmLabel: "Force push back",
  };
}

const commitLine = (commit: { sha: string; summary: string }): string => `${commit.sha.slice(0, 7)} ${commit.summary}`;

export function rebaseCopy(current: string, onto: string, replayed: RevisionRange): ConfirmCopy {
  const count = replayed.count;
  return {
    title: `Rebase ${current} onto ${onto}?`,
    lead:
      count === 0
        ? `${current} has no commits of its own, so it simply moves forward to ${onto}.`
        : `${plural(count, "commit", "commits")} on ${current} ${count === 1 ? "is" : "are"} replayed on top of ${onto}.`,
    namesHeading: count === 0 ? undefined : `${count === 1 ? "This commit" : "These commits"} get new ids`,
    names: replayed.commits.map(commitLine),
    total: count,
    consequences: [
      "The original commits stay reachable through the reflog, but any copy already pushed now differs from your branch.",
      "If a commit conflicts, the rebase stops and you resolve it in the operation banner.",
    ],
    confirmLabel: "Rebase",
    neutral: true,
  };
}

const modeName: Record<ResetMode, string> = { soft: "Soft", mixed: "Mixed", hard: "Hard" };

export function uncommittedTracked(files: readonly FileChange[]): string[] {
  return [...new Set(files.filter((change) => change.area !== "untracked").map((change) => change.path))];
}

export function resetCopy(mode: ResetMode, current: string, target: string, leaving: RevisionRange, files: readonly FileChange[]): ConfirmCopy {
  const consequences: string[] = [];
  if (mode === "soft") consequences.push("The index and your files are untouched: changes from the commits that leave the branch stay staged.");
  else if (mode === "mixed") consequences.push("Your files are untouched: changes from the commits that leave the branch stay in the working tree, unstaged.");
  else consequences.push("The index and every tracked file match the target commit. Untracked files are kept.");
  if (leaving.count === 0) consequences.push(`No commits leave ${current}; only the index and files can change.`);
  else if (mode === "hard") consequences.push("Commits that leave the branch can be brought back from Recovery, Reflog.");
  const lost = uncommittedTracked(files);
  if (mode === "hard" && lost.length > 0) consequences.push("A snapshot of your uncommitted changes is saved first; restore it from Recovery, Safety snapshots.");
  const copy: ConfirmCopy = {
    title: `${modeName[mode]} reset ${current} to ${target}?`,
    lead: `${current} moves to ${target}.`,
    namesHeading: leaving.count === 0 ? undefined : `${plural(leaving.count, "commit leaves", "commits leave")} ${current}`,
    names: leaving.commits.map(commitLine),
    total: leaving.count,
    consequences,
    confirmLabel: `${modeName[mode]} reset`,
    neutral: mode !== "hard",
    warning: mode === "hard",
  };
  if (mode !== "hard") return copy;
  if (lost.length === 0) consequences.push("There are no uncommitted changes to lose.");
  else copy.also = { heading: `${plural(lost.length, "uncommitted change", "uncommitted changes")} will be lost`, names: lost };
  return copy;
}

export function moveTagCopy(name: string, from: string, to: string, remote: string | undefined): ConfirmCopy {
  return {
    title: `Move tag ${name}?`,
    names: [`From ${from}`, `To ${to}`],
    consequences: ["The tag moves in this repository. Published releases stay as they are."],
    confirmLabel: "Move tag",
    option: {
      label: `Also force-push ${name} to ${remote ?? "the remote"}`,
      checked: remote !== undefined,
      ...(remote === undefined ? { disabledReason: "This repository has no remote" } : {}),
      detail: {
        on: `${remote} replaces its ${name} with the moved tag for everyone who fetches from it. A branch named ${name} is not touched.`,
        off: `${remote} keeps ${name} at its old commit until you force-push the tag.`,
      },
    },
  };
}

export function deleteTagCopy(name: string, remote: string | undefined): ConfirmCopy {
  return {
    title: `Delete tag ${name}?`,
    consequences: ["The tag is removed from this repository. No commit changes."],
    names: [],
    confirmLabel: "Delete tag",
    option: {
      label: `Also delete ${name} from origin`,
      checked: remote !== undefined,
      ...(remote === undefined ? { disabledReason: "This repository has no origin remote" } : {}),
      detail: {
        on: `origin loses ${name} for everyone who fetches from it. A branch named ${name} is not touched.`,
        off: "The copy on origin stays until you delete it there too.",
      },
    },
  };
}

export function deleteTagsCopy(names: readonly string[]): ConfirmCopy {
  return {
    title: `Delete ${names.length} tags?`,
    consequences: ["The tags are removed from this repository. No commit changes. Copies on a remote stay there until you delete them from the remote too."],
    names: [...names],
    confirmLabel: "Delete tags",
  };
}

export function deleteRemoteTagCopy(name: string, remote: string): ConfirmCopy {
  return {
    title: `Delete ${name} from ${remote}?`,
    consequences: [
      `The tag is removed from ${remote} for everyone who fetches from it. Your local tag stays.`,
      "Other clones keep their copy until they prune it.",
    ],
    names: [],
    confirmLabel: `Delete from ${remote}`,
  };
}

export function removeRemoteCopy(name: string, url: string): ConfirmCopy {
  return {
    title: `Remove remote ${name}`,
    names: [`${name} → ${url}`],
    consequences: [
      "Its remote-tracking branches are deleted from this repository, and branches that track it lose their upstream.",
      "Nothing changes on the remote itself, and no local branch or commit is deleted.",
    ],
    confirmLabel: "Remove remote",
  };
}

export function clearUsageCopy(): ConfirmCopy {
  return {
    title: "Delete all usage data?",
    consequences: ["Every stored usage event is deleted from this Mac. This cannot be undone. Recording continues while the switch is on."],
    names: [],
    confirmLabel: "Delete usage data",
  };
}

export function clearCrashesCopy(): ConfirmCopy {
  return {
    title: "Clear crash reports?",
    consequences: ["Every stored crash report is deleted from this Mac. This cannot be undone. Export them first to keep a copy."],
    names: [],
    confirmLabel: "Clear crash reports",
  };
}

export function clearHistoryCopy(repository: string): ConfirmCopy {
  return {
    title: `Clear activity history for ${repository}?`,
    consequences: [
      "The stored history of this repository is deleted, and so is this session's list of its operations, so Undo no longer reaches them.",
      "Nothing changes in the repository itself.",
    ],
    names: [],
    confirmLabel: "Clear history",
  };
}

export function removeProviderCopy(name: string, usedBy: readonly string[]): ConfirmCopy {
  const consequences = ["Any saved API key or sign-in token is deleted from the YForge database. Claude Code's own sign-in is not changed."];
  if (usedBy.length > 0) consequences.push(`It is set up for ${usedBy.join(" and ")}, so ${usedBy.length === 1 ? "that tool pauses" : "those tools pause"} until you choose a replacement. Saved prompts and tool settings are kept.`);
  return { title: "Remove this AI provider?", names: [name], consequences, confirmLabel: "Remove provider" };
}

export function removeConnectionCopy(name: string, host: string): ConfirmCopy {
  return {
    title: "Remove this platform connection?",
    names: [`${name} · ${host}`],
    consequences: ["Its access token is deleted from the YForge database. Pull requests on the platform are not changed, and repositories on this host lose their Pull requests section until you connect again."],
    confirmLabel: "Remove connection",
  };
}

export function removeJiraConnectionCopy(host: string, displayName: string): ConfirmCopy {
  return {
    title: "Remove this Jira connection?",
    names: [`${host} · ${displayName}`],
    consequences: ["Its token is deleted from the YForge database. Issues in Jira are not changed; issue keys from this site show the key only and its issues leave the sidebar until you connect again."],
    confirmLabel: "Remove connection",
  };
}

export function removeGitHostCopy(host: string): ConfirmCopy {
  return {
    title: "Remove this host identity?",
    names: [host],
    consequences: ["Remotes on this host use the app-wide key, or your SSH agent and ~/.ssh/config, again. YForge deletes this host's sign-in from the macOS Keychain. The key files stay in ~/.ssh, saved key passphrases stay in the YForge database, and passwords typed at Git's prompt stay in Git's credential helper."],
    confirmLabel: "Remove host",
  };
}

export function closeGroupCopy(name: string, tabs: readonly string[]): ConfirmCopy {
  return {
    title: `Close the ${name} group?`,
    namesHeading: `Closes ${plural(tabs.length, "tab", "tabs")}:`,
    names: [...tabs],
    consequences: ["Uncommitted changes stay on disk; the repositories stay in Recent."],
    confirmLabel: `Close ${plural(tabs.length, "tab", "tabs")}`,
  };
}

const OPERATION_NOUNS: Record<Operation, string> = {
  merge: "merge",
  rebase: "rebase",
  cherry_pick: "cherry-pick",
  revert: "revert",
  cherry_pick_sequence: "cherry-pick sequence",
  revert_sequence: "revert sequence",
  bisect: "bisect",
};

export function closeTabsCopy(count: number, busy: ReadonlyArray<{ name: string; operation: Operation }>): ConfirmCopy {
  const confirmLabel = `Close ${plural(count, "tab", "tabs")}`;
  const only = busy.length === 1 ? busy[0] : undefined;
  if (only !== undefined) {
    const noun = OPERATION_NOUNS[only.operation];
    return {
      title: `${confirmLabel}?`,
      lead: `${only.name} is in the middle of a ${noun}.`,
      names: [],
      consequences: [`Closing its tab does not stop or undo the ${noun}; it stays in the repository until you continue or abort it there.`],
      confirmLabel,
    };
  }
  return {
    title: `${confirmLabel}?`,
    namesHeading: "In progress:",
    names: busy.map((entry) => `${entry.name} · ${OPERATION_NOUNS[entry.operation]}`),
    consequences: ["Closing a tab does not stop or undo its operation; it stays in the repository until you continue or abort it there."],
    confirmLabel,
  };
}
