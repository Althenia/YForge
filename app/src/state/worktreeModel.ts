import type { WorktreeIntegration } from "../ipc/bindings/WorktreeIntegration";
import type { WorktreeStatus } from "../ipc/bindings/WorktreeStatus";
import { basename } from "../format";
import type { ConfirmCopy } from "./confirmCopy";
import { shortRefName, type RefTarget } from "./refMenu";

export type CreateMode = "new" | "existing";

export type IntegrationTarget = { branch: string; path: string };

export type StartPoint = { value: string; label: string };

export type CreatePrefill = { mode: CreateMode; branch: string; start: string };

export function laneLabel(worktree: WorktreeStatus): string {
  return worktree.branch ?? (worktree.bare ? "bare" : "detached");
}

export function flagsOf(worktree: WorktreeStatus): string[] {
  return [worktree.current ? "current" : "", worktree.dirty ? "changes" : "", worktree.locked ? "locked" : "", worktree.prunable ? "missing" : ""].filter((flag) => flag !== "");
}

export function removeBlock(worktree: WorktreeStatus, all: readonly WorktreeStatus[]): string | undefined {
  if (worktree.current) return "This worktree is open here; switch to another to remove it";
  if (all[0]?.path === worktree.path) return "The main worktree cannot be removed";
  if (worktree.locked) return `${basename(worktree.path)} is locked; unlock it first`;
  return undefined;
}

export function branchDeleteBlock(worktree: WorktreeStatus, all: readonly WorktreeStatus[]): string | undefined {
  const branch = worktree.branch;
  if (branch === null) return `${basename(worktree.path)} has a detached HEAD, so there is no branch to delete`;
  if (all[0]?.branch === branch) return `${branch} is the branch of the main worktree`;
  if (all.some((other) => other.current && other.branch === branch)) return `${branch} is the branch checked out here`;
  const holder = all.find((other) => other.path !== worktree.path && other.branch === branch);
  return holder === undefined ? undefined : `${branch} is also checked out in ${holder.path}`;
}

function branchOption(worktree: WorktreeStatus, all: readonly WorktreeStatus[], deleteBranch: boolean): ConfirmCopy["option"] {
  const branch = worktree.branch;
  const block = branchDeleteBlock(worktree, all);
  const name = branch ?? "The branch";
  return {
    label: branch === null ? "Also delete the branch" : `Also delete the branch ${branch}`,
    checked: block === undefined && deleteBranch,
    ...(block === undefined ? {} : { disabledReason: block }),
    detail: {
      on: `${name} is deleted after the worktree is removed, only if it is fully merged; otherwise it stays and you see why.`,
      off: `${name} stays as a branch.`,
    },
  };
}

export function removeCopy(worktree: WorktreeStatus, force: boolean, all: readonly WorktreeStatus[], deleteBranch = false): ConfirmCopy {
  const option = branchOption(worktree, all, deleteBranch);
  if (!force) {
    return {
      title: `Remove the worktree at ${worktree.path}?`,
      consequences: ["The folder is deleted from disk."],
      names: [worktree.path],
      confirmLabel: "Remove worktree",
      option,
    };
  }
  return {
    title: `Remove the worktree at ${worktree.path} and discard its changes?`,
    consequences: [
      "It has uncommitted changes and untracked files that are deleted with the folder.",
      "A safety snapshot of them is saved first; restore it from Recovery while it is kept (30 days).",
    ],
    names: [worktree.path],
    confirmLabel: "Remove and discard changes",
    warning: true,
    option,
  };
}

export function removeManyCopy(worktrees: readonly WorktreeStatus[]): ConfirmCopy {
  const dirty = worktrees.filter((worktree) => worktree.dirty).length;
  const consequences = ["The folders are deleted from disk.", "Their branches stay as branches."];
  if (dirty === 0) return { title: `Remove ${worktrees.length} worktrees?`, consequences, names: worktrees.map((worktree) => worktree.path), confirmLabel: "Remove worktrees" };
  return {
    title: `Remove ${worktrees.length} worktrees and discard changes?`,
    consequences: [
      `${dirty === 1 ? "1 of them has" : `${dirty} of them have`} uncommitted changes and untracked files that are deleted with the folder.`,
      "A safety snapshot of them is saved first; restore it from Recovery while it is kept (30 days).",
      ...consequences,
    ],
    names: worktrees.map((worktree) => worktree.path),
    confirmLabel: "Remove and discard changes",
    warning: true,
  };
}

export function integrationTargets(source: WorktreeStatus, all: readonly WorktreeStatus[]): IntegrationTarget[] {
  return all
    .filter((other) => other.path !== source.path && other.branch !== null && other.branch !== source.branch && !other.prunable && !other.bare)
    .map((other) => ({ branch: other.branch as string, path: other.path }));
}

export function defaultIntegrationTarget(targets: readonly IntegrationTarget[]): string {
  return (targets.find((target) => target.branch === "main" || target.branch === "master") ?? targets[0])?.branch ?? "";
}

export function integrateBlock(worktree: WorktreeStatus, all: readonly WorktreeStatus[]): string | undefined {
  if (worktree.prunable) return "This worktree is missing from disk";
  if (worktree.branch === null) return "Check out a branch in this worktree first";
  if (worktree.dirty) return "Commit or stash the changes in this worktree first";
  if (integrationTargets(worktree, all).length === 0) return "No other worktree has a branch checked out to integrate into";
  return undefined;
}

export function integrateCopy(worktree: WorktreeStatus, target: string, cleanup: boolean): ConfirmCopy {
  const branch = worktree.branch ?? "";
  return {
    title: `Integrate ${branch} into ${target}?`,
    consequences: [
      `Rebase ${branch} onto ${target} in ${worktree.path}, fast-forward ${target} to it, so the history stays linear.`,
      cleanup ? `Remove the worktree at ${worktree.path} and delete the branch ${branch}.` : `The worktree and ${branch} are kept.`,
    ],
    names: [],
    confirmLabel: "Integrate",
    neutral: true,
  };
}

export function integrationNotice(outcome: WorktreeIntegration, branch: string, target: string): string {
  if (outcome.kind === "conflicts") return `Rebase of ${branch} onto ${target} stopped on conflicts`;
  return `Integrated ${branch} into ${target} at ${outcome.target_sha.slice(0, 7)}${outcome.cleaned_up ? " and removed the worktree" : ""}.`;
}

export function newBranchProblem(name: string, branches: readonly string[]): string | undefined {
  if (name === "") return "Enter a branch name";
  return branches.includes(name) ? `A branch named ${name} already exists` : undefined;
}

export function existingBranchChoices(branches: readonly string[], all: ReadonlyArray<{ branch: string | null }>): string[] {
  const held = new Set(all.flatMap((worktree) => (worktree.branch === null ? [] : [worktree.branch])));
  return branches.filter((branch) => !held.has(branch));
}

export function startPointChoices(branches: readonly string[], remoteBranches: readonly string[], tags: readonly string[]): StartPoint[] {
  return [
    { value: "", label: "Current HEAD" },
    ...branches.map((name) => ({ value: `refs/heads/${name}`, label: name })),
    ...remoteBranches.map((name) => ({ value: `refs/remotes/${name}`, label: name })),
    ...tags.map((name) => ({ value: `refs/tags/${name}`, label: name })),
  ];
}

const refPrefix: Record<RefTarget["kind"], string> = { local_branch: "refs/heads/", remote_branch: "refs/remotes/", tag: "refs/tags/" };

export function createPrefill(target: RefTarget, repository: { branches: readonly string[]; remotes: readonly string[]; worktrees: ReadonlyArray<{ branch: string | null }> }): CreatePrefill {
  if (target.kind === "local_branch" && existingBranchChoices(repository.branches, repository.worktrees).includes(target.name)) return { mode: "existing", branch: target.name, start: "" };
  return { mode: "new", branch: target.kind === "remote_branch" ? shortRefName(target, repository.remotes) : "", start: `${refPrefix[target.kind]}${target.name}` };
}

export function destinationProblem(destination: string): string | undefined {
  if (destination.trim() === "") return "Enter the folder for the worktree";
  return destination.startsWith("/") ? undefined : "Use a full path, starting with /";
}

export function createBlock(mode: CreateMode, branch: string, destination: string, branches: readonly string[]): string | undefined {
  if (mode === "existing" && branch === "") return "Choose a branch";
  const name = mode === "new" ? newBranchProblem(branch, branches) : undefined;
  return name ?? destinationProblem(destination);
}
