import { createSignal } from "solid-js";
import type { WorktreeStatus } from "../ipc/bindings/WorktreeStatus";
import { client, IpcError } from "../ipc/client";
import { failureNotice } from "./errorNotice";
import { basename } from "../format";
import type { ConfirmCopy } from "./confirmCopy";
import type { RepoSession } from "./repoSession";
import {
  integrateBlock,
  integrationNotice,
  removeBlock,
  removeCopy,
  removeManyCopy,
  type CreateMode,
  type CreatePrefill,
} from "./worktreeModel";

export type WorktreeDialog = { kind: "create"; prefill?: CreatePrefill } | { kind: "integrate"; worktree: WorktreeStatus; all: readonly WorktreeStatus[] };

export type WorktreeConfirm = { copy: ConfirmCopy; run: (option: boolean) => Promise<void> };

export type CreateRequest = { mode: CreateMode; branch: string; start: string; destination: string };

export type WorktreeDeps = {
  openRepository: (path: string) => Promise<boolean>;
  openTerminal: (path: string) => void;
  closeTabsAt: (path: string) => void;
  notify: (message: string) => void;
};

const messageOf = (failure: unknown): string => (failure instanceof Error ? failure.message : String(failure));

export function createWorktreeActions(session: RepoSession, deps: WorktreeDeps) {
  const path = session.path;
  const [dialog, setDialog] = createSignal<WorktreeDialog | undefined>();
  const [confirm, setConfirm] = createSignal<WorktreeConfirm | undefined>();

  const fresh = () => session.read(["worktrees"], () => client.worktreeList(path));

  async function find(target: string): Promise<{ worktree: WorktreeStatus; all: WorktreeStatus[] } | undefined> {
    try {
      const all = await fresh();
      const worktree = all.find((entry) => entry.path === target);
      if (worktree === undefined) deps.notify(`${basename(target)} is no longer a worktree`);
      return worktree === undefined ? undefined : { worktree, all };
    } catch (failure) {
      session.report(failure);
      return undefined;
    }
  }

  async function runRemove(worktree: WorktreeStatus, all: readonly WorktreeStatus[], force: boolean, deleteBranch: boolean): Promise<void> {
    try {
      const removal = await client.worktreeRemove(path, worktree.path, force, deleteBranch);
      deps.closeTabsAt(worktree.path);
      if (removal.kind === "branch_deleted") deps.notify(`Removed the worktree and deleted the branch ${removal.branch}`);
      else if (removal.kind === "branch_kept") deps.notify(`Removed the worktree. The branch ${removal.branch} was kept: ${removal.reason}`);
    } catch (failure) {
      if (failure instanceof IpcError && failure.kind === "worktree_dirty" && !force) {
        setConfirm({ copy: removeCopy(worktree, true, all, deleteBranch), run: (option) => runRemove(worktree, all, true, option) });
      } else if (deleteBranch && worktree.branch !== null) session.inform(`${failureNotice(failure)}. The branch ${worktree.branch} was not touched.`);
      else session.report(failure);
    }
    await session.refresh();
  }

  async function runRemoveMany(targets: readonly WorktreeStatus[]): Promise<void> {
    try {
      for (const worktree of targets) {
        await client.worktreeRemove(path, worktree.path, worktree.dirty, false);
        deps.closeTabsAt(worktree.path);
      }
    } catch (failure) {
      session.report(failure);
    }
    await session.refresh();
  }

  return {
    dialog,
    closeDialog: () => setDialog(undefined),
    confirm,
    closeConfirm: () => setConfirm(undefined),
    openCreate: (prefill?: CreatePrefill) => setDialog(prefill === undefined ? { kind: "create" } : { kind: "create", prefill }),
    open: (target: string) => deps.openRepository(target),
    openTerminal: (target: string) => deps.openTerminal(target),
    suggest: (branch: string) => client.worktreeSuggestPath(path, branch),
    async create(request: CreateRequest): Promise<string | undefined> {
      try {
        const location = await client.worktreeCreate(path, request.branch, request.mode === "new", request.mode === "new" && request.start !== "" ? request.start : null, request.destination);
        setDialog(undefined);
        await session.refresh();
        await deps.openRepository(location);
        return undefined;
      } catch (failure) {
        return messageOf(failure);
      }
    },
    async remove(target: string): Promise<void> {
      const found = await find(target);
      if (found === undefined) return;
      const block = removeBlock(found.worktree, found.all);
      if (block !== undefined) {
        deps.notify(block);
        return;
      }
      setConfirm({ copy: removeCopy(found.worktree, found.worktree.dirty, found.all), run: (option) => runRemove(found.worktree, found.all, found.worktree.dirty, option) });
    },
    async removeMany(targets: readonly string[]): Promise<void> {
      let all: WorktreeStatus[];
      try {
        all = await fresh();
      } catch (failure) {
        session.report(failure);
        return;
      }
      const chosen: WorktreeStatus[] = [];
      for (const target of targets) {
        const worktree = all.find((entry) => entry.path === target);
        if (worktree === undefined) {
          deps.notify(`${basename(target)} is no longer a worktree`);
          return;
        }
        const block = removeBlock(worktree, all);
        if (block !== undefined) {
          deps.notify(block);
          return;
        }
        chosen.push(worktree);
      }
      setConfirm({ copy: removeManyCopy(chosen), run: () => runRemoveMany(chosen) });
    },
    async integrate(target: string): Promise<void> {
      const found = await find(target);
      if (found === undefined) return;
      const block = integrateBlock(found.worktree, found.all);
      if (block !== undefined) deps.notify(block);
      else setDialog({ kind: "integrate", worktree: found.worktree, all: found.all });
    },
    async submitIntegrate(branch: string, worktree: string, target: string, cleanup: boolean): Promise<string | undefined> {
      try {
        const outcome = await client.worktreeIntegrate(path, worktree, target, cleanup);
        setDialog(undefined);
        deps.notify(integrationNotice(outcome, branch, target));
        if (outcome.kind === "conflicts") await deps.openRepository(outcome.worktree);
        else if (outcome.cleaned_up) deps.closeTabsAt(worktree);
        await session.refresh();
        return undefined;
      } catch (failure) {
        return messageOf(failure);
      }
    },
  };
}

export type WorktreeActions = ReturnType<typeof createWorktreeActions>;
