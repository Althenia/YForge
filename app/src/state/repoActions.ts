import type { JiraIssue } from "../ipc/bindings/JiraIssue";
import { createSignal } from "solid-js";
import type { ActivityEntry } from "../ipc/bindings/ActivityEntry";
import type { AutoStash } from "../ipc/bindings/AutoStash";
import type { CheckoutTarget } from "../ipc/bindings/CheckoutTarget";
import type { GraphRef } from "../ipc/bindings/GraphRef";
import type { GraphVisibility } from "../ipc/bindings/GraphVisibility";
import type { BatchOutcome } from "../ipc/bindings/BatchOutcome";
import type { ForcePushPlan } from "../ipc/bindings/ForcePushPlan";
import type { IntegrationPreview } from "../ipc/bindings/IntegrationPreview";
import type { MergeMode } from "../ipc/bindings/MergeMode";
import type { OperationOutcome } from "../ipc/bindings/OperationOutcome";
import type { OperationProgress } from "../ipc/bindings/OperationProgress";
import type { RepoSnapshot } from "../ipc/bindings/RepoSnapshot";
import type { ResetMode } from "../ipc/bindings/ResetMode";
import type { RevisionRange } from "../ipc/bindings/RevisionRange";
import type { PullMode } from "../ipc/bindings/PullMode";
import type { PullOutcome } from "../ipc/bindings/PullOutcome";
import type { PullStash } from "../ipc/bindings/PullStash";
import type { PushTarget } from "../ipc/bindings/PushTarget";
import type { TagDeletion } from "../ipc/bindings/TagDeletion";
import type { StashEntry } from "../ipc/bindings/StashEntry";
import type { StashRestore } from "../ipc/bindings/StashRestore";
import type { IconName } from "../iconNames";
import { client, IpcError } from "../ipc/client";
import { defaultBranchNameForIssue } from "./jiraModel";
import { rowRefTarget } from "../graph/refLabels";
import { changeTotal } from "./changes";
import {
  deleteBranchAndRemoteCopy,
  deleteBranchCopy,
  deleteBranchesCopy,
  deleteWorktreeBranchCopy,
  deleteRemoteBranchCopy,
  deleteRemoteBranchesCopy,
  deleteRemoteTagCopy,
  deleteTagCopy,
  moveTagCopy,
  deleteTagsCopy,
  detachCopy,
  dropStashCopy,
  dropStashesCopy,
  forcePushCopy,
  pushBlockedCopy,
  pullStashKeptCopy,
  rebaseCopy,
  resetCopy,
  stashAndSwitchCopy,
  undoForcePushCopy,
  type ConfirmCopy,
} from "./confirmCopy";
import {
  isAuthoritativeNonFastForward,
  isStaleLeaseRejection,
  resolveBranchProtection,
  validateForcePushPlan,
  validateForcePushReview,
} from "./pushFlow";
import { abortCopy } from "./operationModel";
import {
  branchPickerMenu,
  commitMenu,
  dropBase,
  dropPlan,
  localTarget,
  mainlineMenu,
  pushRemote,
  refMenu,
  remoteOf,
  remoteTarget,
  resetModeMenu,
  shortRefName,
  startLabel,
  stashMenu,
  type CommitParent,
  type MenuContext,
  type MenuEntry,
  type MenuPart,
  type RefTarget,
} from "./refMenu";
import type { RepoSession } from "./repoSession";
import { withHidden, withShown, type RepoUiPrefsStore } from "./repoUiPrefs";
import { createPrefill, removeBlock, type CreatePrefill } from "./worktreeModel";
import { announceOperation } from "./operationLabels";
import { createFileOps } from "./fileOps";
import { failureNotice } from "./errorNotice";
import type { FileViewTarget } from "./fileView";
import { authFailure, authFix, fetchedCommits, fetchMenu, fetchResult, nextStepOf, pullMenu, pullResult, pushMenu, pushResult, refsKey, tagDeletionMessage, type AuthFix, type OperationResult, type SyncState } from "./syncModel";

const PREVIEW_CONCURRENCY = 4;

const COMMIT_ONLY_ITEMS: ReadonlySet<string> = new Set(["cherry_pick", "revert", "edit_history", "edit_author", "squash", "recompose"]);

async function inBatches<T, R>(items: readonly T[], size: number, load: (item: T) => Promise<R>): Promise<R[]> {
  const results: R[] = [];
  for (let at = 0; at < items.length; at += size) results.push(...(await Promise.all(items.slice(at, at + size).map(load))));
  return results;
}

export type Anchor = { left: number; top: number };

export type MenuState = { anchor: Anchor; entries: MenuEntry[]; run: (id: string) => void; title?: MenuPart[] };

export type PopoverState =
  | { kind: "create_branch"; anchor: Anchor; at: string | null; atLabel: string; name?: string }
  | { kind: "rename_branch"; anchor: Anchor; name: string }
  | { kind: "stash"; anchor: Anchor }
  | { kind: "merge"; anchor: Anchor; source: string; current: string; preview: IntegrationPreview }
  | { kind: "create_tag"; anchor: Anchor; at: string | null; atLabel: string; remote: string | undefined }
  | { kind: "set_upstream"; anchor: Anchor; branch: string }
  | { kind: "push_to"; anchor: Anchor }
  | { kind: "rename_stash"; anchor: Anchor; stash: StashEntry };

export type HistoryView =
  | { kind: "rebase"; base: string; from: string }
  | { kind: "author"; shas: readonly string[] }
  | { kind: "squash"; shas: readonly string[] }
  | { kind: "recompose"; base: string | undefined; head?: string };

export type ApplyVerb = "Cherry-pick" | "Revert";

export type HistoryRow = { root?: boolean; squashReason?: string; recomposeReason?: string; recomposeBase?: string; recomposeHead?: string; refs?: readonly GraphRef[] };

export type StripNotice = { id: string; text: string; icon?: IconName; detail?: string; dismiss?: boolean; actions: Array<{ label: string; run: () => void | Promise<void> }> };

export type DialogState = { copy: ConfirmCopy; run: (option: boolean) => void | Promise<void>; secondary?: () => void | Promise<void> };

type SyncName = "Fetch" | "Pull" | "Push" | "Push to" | "Publish" | "Force push" | "Push tag" | "Force push tag" | "Delete tag" | "Delete remote tag" | "Delete remote branch" | "Maintain";

const progressive: Record<SyncName, string> = {
  Fetch: "Fetching",
  Pull: "Pulling",
  Push: "Pushing",
  "Push to": "Pushing to",
  Publish: "Publishing",
  "Force push": "Force pushing",
  "Push tag": "Pushing tag",
  "Force push tag": "Force-pushing tag",
  "Delete tag": "Deleting tag",
  "Delete remote tag": "Deleting remote tag",
  "Delete remote branch": "Deleting remote branch",
  Maintain: "Running maintenance",
};

export type TagRequest = { name: string; message: string | null; push: boolean };

const conflictNotice = (verb: string): string => `${verb} stopped on conflicts`;

type SyncResult<T> = { value: T } | { error: IpcError };

const asIpcError = (failure: unknown): IpcError =>
  failure instanceof IpcError ? failure : new IpcError({ kind: "internal", message: String(failure) });

export function autoStashMessage(outcome: AutoStash, label: string, left?: string): string | undefined {
  switch (outcome) {
    case "none":
      return undefined;
    case "restored":
      return `Switched to ${label}; stash restored`;
    case "conflicts":
      return `Switched to ${label}; restoring the stash conflicted`;
    case "kept":
      return `Switched to ${label}; stash kept in stash@{0}`;
    case "stashed":
      return left === undefined
        ? `Switched to ${label}; changes stashed in stash@{0}`
        : `Switched to ${label}; changes stashed for ${left}`;
  }
}

export function restoreMessage(kind: "apply" | "pop", restore: StashRestore): string | undefined {
  if (restore === "applied") return undefined;
  return kind === "pop"
    ? "The stash applied with conflicts and was kept"
    : "The stash applied with conflicts";
}

const PULL_STASH_NOTICE = "pull-stash";

let sequence = 0;
const nextId = (): string => `op-${Date.now()}-${(sequence += 1)}`;

export type RepoActionDeps = {
  selectedSha: () => string | undefined;
  onSelectionGone: () => void;
  pullMode: () => PullMode;
  offline: () => boolean;
  inspectStash: (sha: string) => void;
  undoEntry: (id: number) => ActivityEntry | undefined;
  submoduleUpdateOnFetch?: () => boolean;
  showFile?: (target: FileViewTarget) => void;
  openCreateWorktree?: (prefill: CreatePrefill) => void;
  closeTabsAt?: (path: string) => void;
  editHeadMessage?: () => void;
  uiPrefs?: RepoUiPrefsStore;
};

export function createRepoActions(session: RepoSession, deps: RepoActionDeps) {
  const path = session.path;
  const [menu, setMenu] = createSignal<MenuState | undefined>();
  const [popover, setPopover] = createSignal<PopoverState | undefined>();
  const [dialog, setDialog] = createSignal<DialogState | undefined>();
  const [syncState, setSync] = createSignal<SyncState>({ kind: "idle" });
  const [operationBusy, setOperationBusy] = createSignal(false);
  const [notices, setNotices] = createSignal<StripNotice[]>([]);
  const [autoFetchPause, setAutoFetchPause] = createSignal<string | undefined>();
  const [history, setHistory] = createSignal<HistoryView | undefined>();
  let retry: (() => Promise<void>) | undefined;

  const snapshot = session.snapshot;
  const sync = (): SyncState => {
    const state = syncState();
    if (state.kind !== "done" || refsKey(snapshot()) === state.baseline) return state;
    queueMicrotask(() => {
      if (syncState() === state) setSync({ kind: "idle" });
    });
    return { kind: "idle" };
  };
  const [incomingShas, setIncomingShas] = createSignal<ReadonlySet<string>>(new Set());
  const seenIncoming = new Set<string>();
  let incomingKey = "";
  async function markIncoming(): Promise<void> {
    try {
      const listed = await client.incomingCommits(path);
      incomingKey = refsKey(snapshot());
      setIncomingShas(new Set(listed.filter((sha) => !seenIncoming.has(sha))));
    } catch (failure) {
      fail(failure);
    }
  }
  async function pruneIncoming(key: string): Promise<void> {
    try {
      const still = new Set(await client.incomingCommits(path));
      if (incomingKey !== key) return;
      setIncomingShas((current) => new Set([...current].filter((sha) => still.has(sha))));
    } catch (failure) {
      fail(failure);
    }
  }
  const incoming = (): ReadonlySet<string> => {
    const current = incomingShas();
    const key = refsKey(snapshot());
    if (current.size > 0 && key !== incomingKey) {
      incomingKey = key;
      queueMicrotask(() => void pruneIncoming(key));
    }
    return current;
  };
  const seeIncoming = (sha: string) => {
    seenIncoming.add(sha);
    setIncomingShas((current) => {
      if (!current.has(sha)) return current;
      const next = new Set(current);
      next.delete(sha);
      return next;
    });
  };
  const finish = (id: string, result: OperationResult | undefined) => {
    const state = syncState();
    if (state.kind !== "running" || state.id !== id) return;
    setSync(result === undefined ? { kind: "idle" } : { kind: "done", ...result, baseline: refsKey(snapshot()) });
  };
  const currentBranch = () => {
    const head = snapshot().head;
    return head.kind === "branch" ? head.name : undefined;
  };
  const fail = (failure: unknown) => session.report(failure);
  const confirm = (copy: ConfirmCopy, run: (option: boolean) => void | Promise<void>, secondary?: () => void | Promise<void>) =>
    setDialog(secondary === undefined ? { copy, run } : { copy, run, secondary });
  const busy = () => sync().kind === "running";
  const addNotice = (notice: StripNotice) => setNotices((list) => [...list.filter((entry) => entry.id !== notice.id), notice]);
  let pendingPullStash: string | undefined;
  const dismissNotice = (id: string) => {
    if (id === PULL_STASH_NOTICE) pendingPullStash = undefined;
    setNotices((list) => list.filter((entry) => entry.id !== id));
  };

  async function authFixFor(remote: string | undefined): Promise<AuthFix> {
    try {
      const remotes = await session.read(["remotes"], () => client.remotesList(path));
      const url = remotes.find((entry) => entry.name === remote)?.fetch_url;
      let hosts: string[] = [];
      try {
        hosts = (await client.platformConnectionsList()).map((connection) => connection.host);
      } catch {
        hosts = [];
      }
      return authFix(url, hosts);
    } catch {
      return authFix(undefined);
    }
  }

  async function runSync<T>(
    name: SyncName,
    start: (id: string) => Promise<T>,
    onError?: (error: IpcError) => boolean,
    settle?: (value: T, before: RepoSnapshot) => OperationResult | undefined,
  ): Promise<SyncResult<T>> {
    const running = sync();
    if (running.kind === "running") return { error: new IpcError({ kind: "invalid_request", message: "Another sync is running" }) };
    const id = nextId();
    const before = snapshot();
    dismissNotice(PULL_STASH_NOTICE);
    announceOperation(id, name.toLowerCase());
    setSync({ kind: "running", id, label: progressive[name], phase: undefined, percent: null, cancellable: true });
    retry = undefined;
    try {
      const value = await start(id);
      if (name === "Fetch") setAutoFetchPause(undefined);
      await session.refresh();
      finish(id, settle?.(value, before));
      return { value };
    } catch (failure) {
      const error = asIpcError(failure);
      setSync({ kind: "idle" });
      if (error.kind === "cancelled") session.inform(`${name} cancelled.`);
      else if (error.kind === "auth_failed") {
        const copy = authFailure(error.message);
        setSync({ kind: "failed", message: copy.text, hint: copy.hint, fix: await authFixFor(copy.remote) });
        retry = async () => void (await runSync(name, start, onError, settle));
      } else if (onError?.(error) !== true) fail(error);
      await session.refresh();
      return { error };
    }
  }

  async function runLocal<T>(label: string, work: () => Promise<T>, settle: (value: T) => OperationResult | undefined): Promise<T> {
    if (busy()) return work();
    const id = nextId();
    setSync({ kind: "running", id, label, phase: undefined, percent: null, cancellable: false });
    try {
      const value = await work();
      finish(id, settle(value));
      return value;
    } catch (failure) {
      finish(id, undefined);
      throw failure;
    }
  }

  async function runNextStep(): Promise<void> {
    const state = sync();
    if (state.kind !== "done" || state.next === undefined) return;
    if (state.next === "pull") await pullDefault();
    else await push();
  }

  async function fetchAll(prune = false): Promise<void> {
    const result = await runSync("Fetch", (id) => client.fetch(path, id, prune), undefined, (_value, before) => fetchResult(before, snapshot(), prune));
    if (!("value" in result)) return;
    await markIncoming();
    if (deps.submoduleUpdateOnFetch?.() !== true) return;
    try {
      await client.submoduleUpdate(path, null);
      await session.refresh();
    } catch (failure) {
      fail(failure);
    }
  }

  function reportPull(outcome: PullOutcome): void {
    if (outcome === "conflicts") session.inform(conflictNotice("Pull"));
  }

  function showPullStash(stash: PullStash): void {
    if (stash.kind === "restored") {
      addNotice({ id: PULL_STASH_NOTICE, text: "Your changes were stashed and restored", actions: [] });
    } else if (stash.kind === "kept") {
      const index = Number(/\{(\d+)\}/.exec(stash.reference)?.[1] ?? 0);
      if (stash.reason === "pull_conflicts") pendingPullStash = stash.sha;
      const restore = (kind: "apply" | "pop") => async () => {
        dismissNotice(PULL_STASH_NOTICE);
        await restoreStash(kind, { index, sha: stash.sha });
      };
      addNotice({
        id: PULL_STASH_NOTICE,
        text: `Your changes are kept in ${stash.reference}`,
        detail: pullStashKeptCopy(stash.reason),
        actions: [
          { label: "Apply", run: restore("apply") },
          { label: "Pop", run: restore("pop") },
        ],
      });
    }
  }

  async function pull(mode: PullMode): Promise<void> {
    if (changeTotal(snapshot().counts) > 0) {
      const stashing = await runSync("Pull", (id) => client.pullWithAutostash(path, id, mode), undefined, (report) => pullResult(report.outcome, snapshot()));
      if (!("value" in stashing)) return;
      reportPull(stashing.value.outcome);
      showPullStash(stashing.value.stash);
      return;
    }
    const result = await runSync("Pull", (id) => client.pull(path, id, mode), undefined, (outcome) => pullResult(outcome, snapshot()));
    if ("value" in result) reportPull(result.value);
  }

  const pullDefault = () => pull(deps.pullMode());

  async function publish(remote: string, branch?: string): Promise<boolean> {
    const result = await runSync("Publish", (id) => client.publish(path, id, remote, branch), undefined, () =>
      branch === undefined ? pushResult("Published", snapshot(), remote) : { outcome: `Published ${branch} to ${remote}`, next: undefined },
    );
    return "value" in result;
  }

  async function autoFetch(): Promise<void> {
    if (autoFetchPause() !== undefined || deps.offline() || sync().kind === "running" || snapshot().operation !== null || snapshot().remotes.length === 0) return;
    const result = await runSync("Fetch", (id) => client.fetch(path, id, false, false), () => true, (_value, before) => (fetchedCommits(before, snapshot()) > 0 ? fetchResult(before, snapshot(), false) : undefined));
    if ("value" in result) await markIncoming();
    else if (result.error.kind !== "cancelled") setAutoFetchPause(failureNotice(result.error, "Auto-fetch"));
  }

  async function undo(id: number): Promise<void> {
    const entry = deps.undoEntry(id);
    if (entry?.operation === "Force push" && entry.undo.kind === "available") {
      confirm(undoForcePushCopy(entry.undo.scope), () => runUndo(id));
      return;
    }
    await runUndo(id);
  }

  async function runUndo(id: number): Promise<void> {
    try {
      await client.undoLast(path, id);
    } catch (failure) {
      fail(failure);
    }
    await session.refresh();
    await dropUndoneSelection();
  }

  async function dropUndoneSelection(): Promise<void> {
    const sha = deps.selectedSha();
    if (sha === undefined) return;
    try {
      if ((await session.searchCommits(`sha:${sha}`)).rows.length === 0) deps.onSelectionGone();
    } catch (failure) {
      fail(failure);
    }
  }

  function openReviewedForcePush(plan: ForcePushPlan, requireVerifiedCapability = false): void {
    if (deps.offline()) {
      session.inform("You are offline. Nothing was replaced.");
      return;
    }
    const check = validateForcePushPlan(plan, snapshot(), { requireVerifiedCapability });
    if (!check.ok) {
      session.inform(check.reason);
      return;
    }
    confirm(forcePushCopy(check.plan), () => confirmForcePush(check.plan, requireVerifiedCapability));
  }

  async function openForcePush(): Promise<void> {
    if (deps.offline()) {
      session.inform("You are offline.");
      return;
    }
    if (snapshot().operation !== null) {
      session.inform("Finish the operation in progress before reviewing a force push.");
      return;
    }
    try {
      const plan = await client.pushPlan(path);
      openReviewedForcePush(plan);
    } catch (failure) {
      fail(failure);
    }
  }

  function splitUpstream(upstream: string): { remote: string; remoteRef: string } {
    const slash = upstream.indexOf("/");
    if (slash <= 0 || slash === upstream.length - 1) return { remote: upstream, remoteRef: `refs/heads/${upstream}` };
    return { remote: upstream.slice(0, slash), remoteRef: `refs/heads/${upstream.slice(slash + 1)}` };
  }

  async function recoverFromBlockedPush(expectedBranch: string, expectedUpstream: string): Promise<void> {
    if (deps.offline()) {
      session.inform("Remote has new commits, and you are offline. Reconnect and pull to update before pushing.");
      return;
    }
    const current = snapshot();
    if (current.operation !== null) {
      session.inform("Remote has new commits. Finish the operation in progress before pulling or reviewing a force push.");
      return;
    }
    if (current.head.kind !== "branch" || current.head.name !== expectedBranch || current.upstream?.name !== expectedUpstream) {
      session.inform("Branch or upstream changed while pushing. Recheck your branch before retrying.");
      return;
    }

    const recheck = await runSync("Fetch", (id) => client.fetch(path, id, false, false), () => true);
    const fresh = snapshot();
    if (fresh.operation !== null) {
      session.inform("Finish the operation in progress before pulling or reviewing a force push.");
      return;
    }
    if (fresh.head.kind !== "branch" || fresh.head.name !== expectedBranch || fresh.upstream?.name !== expectedUpstream) {
      session.inform("Branch or upstream changed while checking the remote. Recheck your branch before retrying.");
      return;
    }

    const fallbackTarget = splitUpstream(fresh.upstream.name);
    let reviewedPlan: ForcePushPlan | undefined;
    let forcePushWithheldReason: string | undefined;
    let protection: ReturnType<typeof resolveBranchProtection> | undefined;

    if ("error" in recheck) {
      if (recheck.error.kind === "cancelled" || recheck.error.kind === "auth_failed") return;
      forcePushWithheldReason = "Remote status could not be refreshed, so force-push is withheld until you fetch or pull.";
    } else {
      try {
        const plan = await client.pushPlan(path);
        const check = validateForcePushReview(plan, fresh);
        protection = resolveBranchProtection(plan);
        if (check.ok) {
          reviewedPlan = check.plan;
        } else {
          forcePushWithheldReason = check.reason;
        }
      } catch (failure) {
        const message = asIpcError(failure).message.trim();
        forcePushWithheldReason = message.length > 0 ? message : "Force-push is unavailable for this remote.";
      }
    }

    const copy = pushBlockedCopy({
      branch: fresh.head.name,
      upstream: fresh.upstream.name,
      remote: reviewedPlan?.lease.remote ?? fallbackTarget.remote,
      remoteRef: reviewedPlan?.lease.remote_ref ?? fallbackTarget.remoteRef,
      pullMode: deps.pullMode(),
      ahead: fresh.upstream.ahead_behind?.ahead ?? 0,
      behind: fresh.upstream.ahead_behind?.behind ?? 0,
      dirtyFiles: changeTotal(fresh.counts),
      canReviewForcePush: reviewedPlan !== undefined,
      ...(forcePushWithheldReason === undefined ? {} : { forcePushWithheldReason }),
      ...(protection === undefined ? {} : { protection }),
    });

    confirm(
      copy,
      () => pullDefault(),
      reviewedPlan === undefined ? undefined : () => openReviewedForcePush(reviewedPlan, true),
    );
  }

  async function push(): Promise<void> {
    const before = snapshot();
    const trackedBranch = before.head.kind === "branch" ? before.head.name : undefined;
    const trackedUpstream = before.upstream?.name;
    let blockedByRemote = false;
    await runSync("Push", (id) => client.push(path, id), (error) => {
      if (trackedBranch === undefined || trackedUpstream === undefined || !isAuthoritativeNonFastForward(error)) {
        return false;
      }
      blockedByRemote = true;
      return true;
    });
    if (blockedByRemote && trackedBranch !== undefined && trackedUpstream !== undefined) {
      await recoverFromBlockedPush(trackedBranch, trackedUpstream);
    }
  }

  async function confirmForcePush(plan: ForcePushPlan, requireVerifiedCapability = false): Promise<void> {
    if (deps.offline()) {
      session.inform("You are offline. Nothing was replaced.");
      return;
    }
    const check = validateForcePushPlan(plan, snapshot(), { requireVerifiedCapability });
    if (!check.ok) {
      session.inform(`${check.reason} Nothing was replaced.`);
      return;
    }
    await runSync("Force push", (id) => client.pushForce(path, id, check.plan.lease), (error) => {
      if (!isStaleLeaseRejection(error)) return false;
      session.inform("Remote tip changed. Nothing was replaced. Fetch and review a new lease.");
      return true;
    });
  }

  function cancelSync(): void {
    const state = sync();
    if (state.kind === "running") void client.operationCancel(state.id).catch(fail);
  }

  function onProgress(progress: OperationProgress): void {
    const state = sync();
    if (state.kind === "running" && state.id === progress.id) setSync({ ...state, phase: progress.phase, percent: progress.percent });
  }

  async function switchTo(target: CheckoutTarget, label: string, stash: boolean): Promise<void> {
    dismissNotice(PULL_STASH_NOTICE);
    const left = currentBranch();
    try {
      const outcome = await runLocal(
        `Checking out ${label}`,
        async () => {
          const result = await client.checkout(path, target, stash, stash);
          await session.refresh();
          return result;
        },
        () => ({ outcome: `Checked out ${label}`, next: nextStepOf(snapshot()) }),
      );
      const message = autoStashMessage(outcome.auto_stash, label, left);
      if (message !== undefined) session.inform(message);
    } catch (failure) {
      const error = asIpcError(failure);
      if (error.kind === "local_changes" && !stash) confirm(stashAndSwitchCopy(label, currentBranch()), () => switchTo(target, label, true));
      else fail(error);
      await session.refresh();
    }
  }

  function checkout(target: CheckoutTarget): void {
    if (target.kind === "tag" || target.kind === "commit") {
      const label = target.kind === "tag" ? target.name : target.sha.slice(0, 7);
      confirm(detachCopy(label, changeTotal(snapshot().counts) > 0), () => switchTo(target, label, false));
      return;
    }
    const label = target.kind === "local_branch" ? target.name : shortRefName(target, snapshot().remotes);
    void switchTo(target, label, false);
  }

  function checkoutRef(target: RefTarget): void {
    if (target.kind === "local_branch") checkout({ kind: "local_branch", name: target.name });
    else if (target.kind === "tag") checkout({ kind: "tag", name: target.name });
    else {
      const short = shortRefName(target, snapshot().remotes);
      if (snapshot().branches.includes(short)) checkout({ kind: "local_branch", name: short });
      else checkout({ kind: "remote_branch", name: target.name });
    }
  }

  function activateRef(target: RefTarget, anchor: Anchor): void {
    if (target.kind === "remote_branch") {
      const branch = shortRefName(target, snapshot().remotes);
      if (!snapshot().branches.includes(branch)) {
        checkoutRef(target);
        return;
      }
      void activateRemoteBranch(target, branch, anchor);
      return;
    }
    if (target.kind === "local_branch") {
      if (target.name === currentBranch()) {
        const upstream = snapshot().upstream;
        const counts = upstream?.ahead_behind;
        if (upstream?.name !== undefined && counts !== null && counts !== undefined && counts.ahead === 0 && counts.behind > 0) {
          void fastForwardOnActivation(target.name, upstream.name);
        }
        return;
      }
      void activateLocalBranch(target);
      return;
    }
    checkoutRef(target);
  }

  async function activateRemoteBranch(target: Extract<RefTarget, { kind: "remote_branch" }>, branch: string, anchor: Anchor): Promise<void> {
    const preview = await previewOf(branch, target.name);
    if (preview === undefined) return;
    if (preview.outgoing.count > 0 && branch === currentBranch()) {
      openResetModes(target.startPoint, target.name, anchor);
      return;
    }
    if (preview.incoming.count === 0 || preview.outgoing.count > 0) {
      if (branch !== currentBranch()) checkoutRef({ kind: "local_branch", name: branch, remoteName: undefined, startPoint: target.startPoint });
      return;
    }
    await fastForwardOnActivation(branch, target.name);
  }

  async function activateLocalBranch(target: Extract<RefTarget, { kind: "local_branch" }>): Promise<void> {
    if (target.remoteName === undefined) {
      checkoutRef(target);
      return;
    }
    const preview = await previewOf(target.name, target.remoteName);
    if (preview === undefined) return;
    if (preview.incoming.count === 0 || preview.outgoing.count !== 0) {
      checkoutRef(target);
      return;
    }
    await fastForwardOnActivation(target.name, target.remoteName);
  }

  async function fastForwardOnActivation(branch: string, target: string): Promise<void> {
    let succeeded = false;
    try {
      await runLocal(`Updating ${branch}`, async () => {
        await client.fastForward(path, branch, target);
        await session.refresh();
      }, () => undefined);
      succeeded = true;
    } catch (failure) {
      fail(failure);
      await session.refresh();
    }
    if (succeeded && branch !== currentBranch()) checkout({ kind: "local_branch", name: branch });
  }

  async function deleteWorktreeHeldBranch(name: string, remoteTargetBranch?: { remote: string; name: string }): Promise<boolean> {
    const listed = snapshot().worktrees.find((worktree) => !worktree.current && worktree.branch === name);
    if (listed === undefined) return false;
    let all;
    try {
      all = await session.read(["worktrees"], () => client.worktreeList(path));
    } catch (failure) {
      fail(failure);
      return true;
    }
    const holder = all.find((worktree) => !worktree.current && worktree.branch === name);
    if (holder === undefined) return false;
    const block = removeBlock(holder, all);
    if (block !== undefined) {
      session.inform(block);
      return true;
    }
    let lost;
    try {
      lost = await session.read(["delete-preview", name], () => client.branchDeletePreview(path, name));
    } catch (failure) {
      fail(failure);
      return true;
    }
    const execute = async (forceWorktree: boolean): Promise<void> => {
      try {
        await client.worktreeRemove(path, holder.path, forceWorktree, false);
        deps.closeTabsAt?.(holder.path);
      } catch (failure) {
        if (failure instanceof IpcError && failure.kind === "worktree_dirty" && !forceWorktree) {
          confirm(deleteWorktreeBranchCopy(name, { path: holder.path, dirty: true }, lost, remoteTargetBranch?.remote), () => void execute(true));
          return;
        }
        fail(failure);
        await session.refresh();
        return;
      }
      const deleted = await session.mutate(() => client.deleteBranch(path, name, true));
      if (deleted && remoteTargetBranch !== undefined) await removeRemoteBranch(remoteTargetBranch.remote, remoteTargetBranch.name);
    };
    confirm(deleteWorktreeBranchCopy(name, holder, lost, remoteTargetBranch?.remote), () => void execute(holder.dirty));
    return true;
  }

  async function deleteBranch(name: string): Promise<void> {
    if (await deleteWorktreeHeldBranch(name)) return;
    let lost;
    try {
      lost = await session.read(["delete-preview", name], () => client.branchDeletePreview(path, name));
    } catch (failure) {
      fail(failure);
      return;
    }
    if (lost.count === 0) {
      await session.mutate(() => client.deleteBranch(path, name, false));
      return;
    }
    confirm(deleteBranchCopy(name, lost), () => void session.mutate(() => client.deleteBranch(path, name, true)));
  }

  async function runBatch(total: number, operation: string, run: () => Promise<BatchOutcome>): Promise<void> {
    const outcomes: BatchOutcome[] = [];
    await session.mutate(async () => void outcomes.push(await run()));
    const failed = outcomes[0]?.failed ?? [];
    const [first] = failed;
    if (first !== undefined) session.inform(failureNotice(`${failed.length} of ${total}: ${first.name}: ${first.reason}`, operation));
  }

  async function deleteBranches(names: readonly string[]): Promise<void> {
    let previews: Array<{ branch: string; range: RevisionRange }>;
    try {
      previews = await inBatches(names, PREVIEW_CONCURRENCY, async (branch) => ({ branch, range: await session.read(["delete-preview", branch], () => client.branchDeletePreview(path, branch)) }));
    } catch (failure) {
      fail(failure);
      return;
    }
    const lost = previews.filter((preview) => preview.range.count > 0);
    confirm(deleteBranchesCopy(names, lost), () =>
      runBatch(
        names.length,
        "Delete branches",
        () =>
          client.deleteBranches(
            path,
            names,
            lost.map((preview) => preview.branch),
          ),
      ),
    );
  }

  function remoteBranchOf(target: RefTarget): { remote: string; name: string } | undefined {
    const ref = target.kind === "remote_branch" ? target.name : target.kind === "local_branch" ? target.remoteName : undefined;
    const remote = ref === undefined ? undefined : remoteOf({ kind: "remote_branch", name: ref }, snapshot().remotes);
    return ref === undefined || remote === undefined ? undefined : { remote, name: ref.slice(remote.length + 1) };
  }

  const removeRemoteBranch = (remote: string, name: string, onError?: (error: IpcError) => boolean) =>
    runSync("Delete remote branch", (id) => client.deleteRemoteBranch(path, id, remote, name), onError);

  function deleteRemoteBranch(target: RefTarget): void {
    const found = remoteBranchOf(target);
    if (found === undefined) return;
    confirm(deleteRemoteBranchCopy(found.remote, found.name), async () => void (await removeRemoteBranch(found.remote, found.name)));
  }

  function deleteRemoteBranches(refs: readonly string[]): void {
    const names = [...new Set(refs)];
    const targets = names.flatMap((ref) => {
      const target = remoteBranchOf(remoteTarget(ref));
      return target === undefined || !snapshot().remote_branches.includes(ref) ? [] : [{ ref, ...target }];
    });
    if (targets.length !== names.length || targets.length < 2) {
      session.inform("The remote branch selection changed. Select the branches again.");
      return;
    }
    if (busy()) {
      session.inform("Another operation is running.");
      return;
    }

    confirm(deleteRemoteBranchesCopy(names), async () => {
      if (busy()) {
        session.inform("Another operation is running.");
        return;
      }

      let deleted = 0;
      let firstFailure: string | undefined;
      for (const { ref, remote, name } of targets) {
        const current = remoteBranchOf(remoteTarget(ref));
        if (current?.remote !== remote || !snapshot().remote_branches.includes(ref)) {
          firstFailure ??= `${ref} is no longer in the remote branch list.`;
          continue;
        }

        const result = await removeRemoteBranch(remote, name, () => true);
        if ("value" in result) {
          deleted++;
          continue;
        }

        firstFailure ??= failureNotice(result.error, ref);
        // Preserve the existing authentication recovery and stop on Cancel.
        if (result.error.kind === "auth_failed" || result.error.kind === "cancelled") break;
      }
      session.inform(deleted === targets.length
        ? `Deleted ${deleted} remote branches.`
        : `Deleted ${deleted} of ${targets.length} remote branches. ${firstFailure}`);
    });
  }

  async function deleteBranchAndRemote(name: string): Promise<void> {
    const found = remoteBranchOf(localTarget(snapshot(), name));
    if (found === undefined) {
      session.inform(`${name} has no remote branch.`);
      return;
    }
    if (await deleteWorktreeHeldBranch(name, found)) return;
    let lost;
    try {
      lost = await session.read(["delete-preview", name], () => client.branchDeletePreview(path, name));
    } catch (failure) {
      fail(failure);
      return;
    }
    confirm(deleteBranchAndRemoteCopy(name, found.remote, lost), async () => {
      if (await session.mutate(() => client.deleteBranch(path, name, true))) await removeRemoteBranch(found.remote, found.name);
    });
  }

  const openSetUpstream = (branch: string, anchor: Anchor) => setPopover({ kind: "set_upstream", anchor, branch });

  async function setUpstream(branch: string, upstream: string | null): Promise<void> {
    setPopover(undefined);
    await session.mutate(() => client.setUpstream(path, branch, upstream));
  }

  async function unsetUpstream(): Promise<void> {
    const branch = currentBranch();
    if (branch !== undefined) await setUpstream(branch, null);
  }

  const openPushTo = (anchor: Anchor) => setPopover({ kind: "push_to", anchor });

  async function pushTo(target: PushTarget): Promise<void> {
    setPopover(undefined);
    await runSync("Push to", (id) => client.pushTo(path, id, target), (error) => {
      if (error.kind !== "push_rejected") return false;
      session.report(error, "Push to");
      return true;
    }, () => pushResult("Pushed", snapshot(), `${target.remote}/${target.name}`));
  }

  function openBranchPicker(anchor: Anchor): void {
    const upstream = snapshot().upstream?.name ?? null;
    setMenu({
      anchor,
      entries: branchPickerMenu(snapshot().branches, currentBranch(), upstream, snapshot().remotes),
      run: (id) => {
        if (id.startsWith("checkout:")) checkoutRef(localTarget(snapshot(), id.slice("checkout:".length)));
        else if (id === "set_upstream") openSetUpstream(currentBranch() ?? "", anchor);
        else if (id === "unset_upstream") void unsetUpstream();
      },
    });
  }

  async function offerSwitchStashes(): Promise<void> {
    const branch = currentBranch();
    setNotices((list) => list.filter((entry) => !entry.id.startsWith("switch:") || (branch !== undefined && entry.id.startsWith(`switch:${branch}:`))));
    if (branch === undefined) return;
    let recorded;
    try {
      recorded = await client.switchStashes(path, branch);
    } catch (failure) {
      fail(failure);
      return;
    }
    for (const entry of recorded) {
      const id = `switch:${branch}:${entry.sha}`;
      const settle = async (act: () => Promise<StashRestore | null>) => {
        dismissNotice(id);
        try {
          const restore = await act();
          const message = restore === null ? undefined : restoreMessage("pop", restore);
          if (message !== undefined) session.inform(message);
        } catch (failure) {
          fail(failure);
        }
        await session.refresh();
      };
      addNotice({
        id,
        text: `Restore the changes stashed when you left ${branch}?`,
        detail: entry.message,
        actions: [
          { label: "Restore", run: () => settle(() => client.switchStashRestore(path, branch, entry.sha)) },
          { label: "Keep in stash", run: () => settle(async () => (await client.switchStashDismiss(path, branch, entry.sha), null)) },
        ],
      });
    }
  }

  const graphVisibility = (): GraphVisibility => deps.uiPrefs?.prefs().branch_visibility ?? { kind: "all" };
  const menuContext = (): MenuContext => ({
    current: currentBranch(),
    remotes: snapshot().remotes,
    operation: snapshot().operation,
    upstream: snapshot().upstream?.name ?? null,
    visibility: graphVisibility(),
    worktrees: snapshot().worktrees,
  });

  const openCreateWorktree = (target: RefTarget) => deps.openCreateWorktree?.(createPrefill(target, snapshot()));
  const editHeadMessage = () => deps.editHeadMessage?.();
  const hideRef = (target: RefTarget) => deps.uiPrefs?.update((current) => withHidden(current, target));
  const showRef = (target: RefTarget) => deps.uiPrefs?.update((current) => withShown(current, target));

  async function copyText(text: string, operation: string): Promise<void> {
    try {
      await navigator.clipboard.writeText(text);
      session.inform(`Copied ${text}`);
    } catch (failure) {
      session.report(failure, operation);
    }
  }

  const copyRefName = (target: RefTarget) => copyText(target.name, target.kind === "tag" ? "Copy tag name" : "Copy branch name");

  async function copyResolvedSha(startPoint: string): Promise<void> {
    let sha: string;
    try {
      sha = await client.resolveStartPoint(path, startPoint);
    } catch (failure) {
      session.report(failure, "Copy commit SHA");
      return;
    }
    await copyText(sha, "Copy commit SHA");
  }

  const copyCommitSha = (target: RefTarget) => copyResolvedSha(target.startPoint);
  const currentLabel = () => currentBranch() ?? "HEAD";

  async function integrate(verb: string, step: () => Promise<OperationOutcome>): Promise<void> {
    try {
      if ((await step()) === "conflicts") session.inform(conflictNotice(verb));
    } catch (failure) {
      fail(failure);
    }
    await session.refresh();
  }

  async function previewOf(base: string | null, other: string): Promise<IntegrationPreview | undefined> {
    try {
      return await session.read(["integration-preview", base ?? "", other], () => client.integrationPreview(path, base, other));
    } catch (failure) {
      fail(failure);
      return undefined;
    }
  }

  async function openMerge(source: string, anchor: Anchor): Promise<void> {
    const preview = await previewOf(null, source);
    if (preview === undefined) return;
    if (preview.incoming.count === 0) session.inform("Already up to date.");
    else setPopover({ kind: "merge", anchor, source, current: currentLabel(), preview });
  }

  async function submitMerge(mode: MergeMode): Promise<void> {
    const state = popover();
    if (state?.kind !== "merge") return;
    setPopover(undefined);
    await integrate("Merge", () => client.merge(path, state.source, mode));
  }

  async function startRebase(onto: string): Promise<void> {
    const preview = await previewOf(null, onto);
    if (preview === undefined) return;
    if (preview.incoming.count === 0) session.inform("Already up to date.");
    else confirm(rebaseCopy(currentLabel(), onto, preview.outgoing), () => integrate("Rebase", () => client.rebase(path, onto)));
  }

  async function fastForward(branch: string, target: string): Promise<void> {
    try {
      await client.fastForward(path, branch, target);
    } catch (failure) {
      const error = asIpcError(failure);
      fail(error);
    }
    await session.refresh();
  }

  const applyCommit = (sha: string, verb: ApplyVerb, mainline?: number) =>
    integrate(verb, () => (verb === "Revert" ? client.revert(path, sha, mainline) : client.cherryPick(path, sha, mainline)));

  async function openApplyCommit(sha: string, verb: ApplyVerb, anchor: Anchor): Promise<void> {
    const details = (shown: string) => session.read(["details", shown], () => client.commitDetails(path, shown));
    let parents: CommitParent[];
    try {
      const commit = await details(sha);
      parents = commit.parents.length < 2 ? [] : await Promise.all(commit.parents.map(async (parent) => ({ sha: parent, summary: (await details(parent)).summary })));
    } catch (failure) {
      fail(failure);
      return;
    }
    if (parents.length === 0) return applyCommit(sha, verb);
    setMenu({ anchor, entries: mainlineMenu(parents), run: (id) => void applyCommit(sha, verb, Number(id)) });
  }

  async function startReset(target: string, label: string, mode: ResetMode): Promise<void> {
    const preview = await previewOf(null, target);
    if (preview === undefined) return;
    const branch = currentLabel();
    const copy = resetCopy(mode, branch, label, preview.outgoing, snapshot().files);
    confirm(copy, () => void runLocal(`Resetting ${branch} to ${label}`, () => session.mutate(() => client.reset(path, target, mode)), (reset) => (reset ? { outcome: `Reset ${branch} to ${label}`, next: undefined } : undefined)));
  }

  function openResetModes(target: string, label: string, anchor: Anchor): void {
    setMenu({ anchor, entries: resetModeMenu(), run: (id) => void startReset(target, label, id as ResetMode) });
  }

  function openCreateTag(at: string | null, anchor: Anchor): void {
    setPopover({ kind: "create_tag", anchor, at, atLabel: at === null ? "HEAD" : startLabel(at), remote: pushRemote(snapshot().remotes) });
  }

  async function pushTag(name: string): Promise<void> {
    const remote = pushRemote(snapshot().remotes);
    if (remote === undefined) return;
    await runSync("Push tag", (id) => client.pushTag(path, id, remote, name), undefined, () => ({ outcome: `Pushed tag ${name} to ${remote}`, next: undefined }));
  }

  async function submitCreateTag(request: TagRequest): Promise<string | undefined> {
    const state = popover();
    if (state?.kind !== "create_tag") return undefined;
    try {
      await client.createTag(path, request.name, state.at, request.message);
    } catch (failure) {
      return asIpcError(failure).message;
    }
    setPopover(undefined);
    await session.refresh();
    if (request.push) await pushTag(request.name);
    return undefined;
  }

  function runRefItem(target: RefTarget, id: string, anchor: Anchor): void {
    if (id === "checkout") checkoutRef(target);
    else if (id === "merge") void openMerge(target.name, anchor);
    else if (id === "rebase") void startRebase(target.name);
    else if (id === "fast_forward") void fastForward(currentBranch() ?? "", target.name);
    else if (id === "reset") openResetModes(target.startPoint, target.name, anchor);
    else if (id === "create_tag") openCreateTag(target.startPoint, anchor);
    else if (id === "push_tag") void pushTag(target.name);
    else if (id === "delete_tag") deleteLocalTag(target.name);
    else if (id === "delete_remote_tag") deleteTagOnRemote(target.name);
    else if (id === "create_branch") openCreateBranchAt(target.startPoint, anchor);
    else if (id === "rename" && target.kind === "local_branch") openRenameBranch(target.name, anchor);
    else if (id === "delete" && target.kind === "local_branch") void deleteBranch(target.name);
    else if (id === "delete_remote") deleteRemoteBranch(target);
    else if (id === "delete_both") void deleteBranchAndRemote(target.name);
    else if (id === "set_upstream") openSetUpstream(target.name, anchor);
    else if (id === "unset_upstream") void unsetUpstream();
    else if (id === "push_to") openPushTo(anchor);
    else if (id === "create_worktree") openCreateWorktree(target);
    else if (id === "edit_message") editHeadMessage();
    else if (id === "copy_name") void copyRefName(target);
    else if (id === "copy_sha") void copyCommitSha(target);
    else if (id === "hide") hideRef(target);
    else if (id === "show") showRef(target);
  }

  function openRefMenu(target: RefTarget, anchor: Anchor): void {
    setMenu({ anchor, entries: refMenu(target, menuContext()), run: (id) => runRefItem(target, id, anchor) });
  }

  function openCreateBranch(anchor: Anchor): void {
    const at = deps.selectedSha();
    setPopover({ kind: "create_branch", anchor, at: at ?? null, atLabel: at === undefined ? "HEAD" : startLabel(at) });
  }

  async function submitCreateBranch(name: string, checkoutNew: boolean): Promise<void> {
    const state = popover();
    if (state?.kind !== "create_branch") return;
    setPopover(undefined);
    await session.mutate(() => client.createBranch(path, name, state.at, checkoutNew));
  }

  async function parentOf(sha: string, purpose: string): Promise<string | undefined> {
    try {
      const details = await session.read(["details", sha], () => client.commitDetails(path, sha));
      const parent = details.parents[0];
      if (parent === undefined) session.inform(`${sha.slice(0, 7)} is the root commit, so there is no parent to ${purpose}.`);
      return parent;
    } catch (failure) {
      fail(failure);
      return undefined;
    }
  }

  async function openRebaseEditor(sha: string): Promise<void> {
    const base = await parentOf(sha, "rebase onto");
    if (base !== undefined) setHistory({ kind: "rebase", base, from: sha });
  }

  async function openRecomposeFrom(sha: string, selection: readonly string[] = [sha], recomposeBase?: string, capturedHead?: string): Promise<void> {
    if (selection.length > 1) {
      if (recomposeBase === undefined || capturedHead === undefined) {
        session.inform("The selected commits could not be verified");
        return;
      }
      setHistory({ kind: "recompose", base: recomposeBase, head: capturedHead });
      return;
    }
    if (capturedHead === undefined || sha !== capturedHead) {
      session.inform("Select commits through HEAD to recompose them");
      return;
    }
    const base = recomposeBase ?? (await parentOf(sha, "recompose from"));
    if (base !== undefined) setHistory({ kind: "recompose", base, head: capturedHead });
  }

  const rowTarget = (sha: string, selection: readonly string[], row: HistoryRow): RefTarget | undefined =>
    selection.length > 1 || row.refs === undefined ? undefined : rowRefTarget(row.refs, sha, snapshot().remotes, currentBranch());

  const commitEntries = (sha: string, merge: boolean, selection: readonly string[] = [sha], row: HistoryRow = {}): MenuEntry[] => {
    const target = rowTarget(sha, selection, row);
    return commitMenu({
      ...menuContext(),
      sha,
      merge,
      selection,
      ...(row.root === undefined ? {} : { root: row.root }),
      ...(row.squashReason === undefined ? {} : { squashReason: row.squashReason }),
      ...(row.recomposeReason === undefined ? {} : { recomposeReason: row.recomposeReason }),
      ...(target === undefined ? {} : { target }),
    });
  };

  function runCommitItem(id: string, sha: string, anchor: Anchor, selection: readonly string[] = [sha], merge = false, recomposeBase?: string, capturedHead?: string): void {
    const captured = [...selection];
    const apply = (verb: ApplyVerb) => void (merge ? openApplyCommit(sha, verb, anchor) : applyCommit(sha, verb));
    if (id === "create_branch") openCreateBranchAt(sha, anchor);
    else if (id === "create_tag") openCreateTag(sha, anchor);
    else if (id === "cherry_pick") apply("Cherry-pick");
    else if (id === "revert") apply("Revert");
    else if (id === "reset") openResetModes(sha, sha.slice(0, 7), anchor);
    else if (id === "edit_history") void openRebaseEditor(sha);
    else if (id === "edit_author") setHistory({ kind: "author", shas: captured });
    else if (id === "squash") setHistory({ kind: "squash", shas: captured });
    else if (id === "recompose") void openRecomposeFrom(sha, captured, recomposeBase, capturedHead);
    else if (id === "copy_sha") void copyResolvedSha(sha);
  }

  function openCommitMenu(sha: string, merge: boolean, anchor: Anchor, selection: readonly string[] = [sha], row: HistoryRow = {}): void {
    const captured = [...selection];
    const currentHead = snapshot().head;
    const capturedHead = row.recomposeHead ?? (currentHead.kind === "unborn" ? undefined : currentHead.sha);
    const target = rowTarget(sha, captured, row);
    setMenu({
      anchor,
      entries: commitEntries(sha, merge, captured, row),
      ...(captured.length > 1 ? { title: [`${captured.length} commits selected`] } : {}),
      run: (id) => (target !== undefined && !COMMIT_ONLY_ITEMS.has(id) ? runRefItem(target, id, anchor) : runCommitItem(id, sha, anchor, captured, merge, row.recomposeBase, capturedHead)),
    });
  }

  async function openDropMenu(dragged: RefTarget, dropped: RefTarget, anchor: Anchor): Promise<void> {
    const base = dropBase(dragged, dropped, currentBranch());
    if (base === undefined) {
      session.inform("That drop offers no integration");
      return;
    }
    const preview = await previewOf(base.into === currentBranch() ? null : base.into, base.other);
    if (preview === undefined) return;
    const plan = dropPlan(dragged, dropped, menuContext(), preview);
    if (plan === undefined) return;
    setMenu({
      anchor,
      title: plan.title,
      entries: plan.entries,
      run: (id) => {
        if (id === "fast_forward") void fastForward(plan.into, plan.other);
        else if (id === "merge") void openMerge(plan.other, anchor);
        else if (id === "rebase") void startRebase(plan.other);
      },
    });
  }

  const renameBranch = (from: string, to: string) => session.mutate(() => client.renameBranch(path, from, to));

  const openRenameBranch = (name: string, anchor: Anchor) => setPopover({ kind: "rename_branch", anchor, name });

  const hasOrigin = () => snapshot().remotes.includes("origin");

  function deleteTagWithOrigin(name: string): Promise<unknown> {
    const outcome = (deletion: TagDeletion): OperationResult | undefined => {
      if (deletion.kind === "deleted") return { outcome: tagDeletionMessage(name, deletion), next: undefined };
      session.inform(tagDeletionMessage(name, deletion));
      return undefined;
    };
    return runSync("Delete tag", (id) => client.deleteTagEverywhere(path, id, "origin", name), undefined, outcome);
  }

  function moveTag(name: string, expectedOid: string, from: string, to: string): void {
    if (from === to) return;
    const remote = pushRemote(snapshot().remotes);
    confirm(moveTagCopy(name, from, to, remote), async (withRemote) => {
      const moved = await session.mutate(() => client.moveTag(path, name, expectedOid, from, to));
      if (!moved || !withRemote || remote === undefined) return;
      await runSync("Force push tag", (id) => client.forcePushTag(path, id, remote, name), undefined, () => ({ outcome: `Force-pushed tag ${name} to ${remote}`, next: undefined }));
    });
  }

  const deleteLocalTag = (name: string) =>
    confirm(deleteTagCopy(name, hasOrigin() ? "origin" : undefined), async (withOrigin) => {
      await (withOrigin ? deleteTagWithOrigin(name) : session.mutate(() => client.deleteTag(path, name)));
    });

  const deleteTags = (names: readonly string[]) => confirm(deleteTagsCopy(names), () => runBatch(names.length, "Delete tags", () => client.deleteTags(path, names)));

  function deleteTagOnRemote(name: string): void {
    const remote = pushRemote(snapshot().remotes);
    if (remote === undefined) return;
    confirm(deleteRemoteTagCopy(name, remote), () => void runSync("Delete remote tag", (opId) => client.deleteRemoteTag(path, opId, remote, name)));
  }

  const dropStash = (stash: StashEntry) => confirm(dropStashCopy(stash), () => void session.mutate(() => client.stashDrop(path, stash.index, stash.sha)));

  const dropStashes = (stashes: readonly StashEntry[]) =>
    confirm(dropStashesCopy(stashes), () =>
      runBatch(stashes.length, "Drop stashes", () =>
        client.dropStashes(
          path,
          stashes.map(({ index, sha }) => ({ index, sha })),
        ),
      ),
    );

  const openCreateBranchAt = (at: string | null, anchor: Anchor) =>
    setPopover({ kind: "create_branch", anchor, at, atLabel: at === null ? "HEAD" : startLabel(at) });

  async function openCreateBranchFromIssue(issue: Pick<JiraIssue, "key" | "summary">, anchor: Anchor): Promise<void> {
    let name = "";
    try {
      name = (await client.jiraBranchName(issue.key, issue.summary)).trim();
    } catch {
      name = "";
    }
    if (name === "") {
      name = defaultBranchNameForIssue(issue);
    }
    setPopover({ kind: "create_branch", anchor, at: null, atLabel: "HEAD", name });
  }

  const openStashForm = (anchor: Anchor) => setPopover({ kind: "stash", anchor });

  const openRenameStash = (stash: StashEntry, anchor: Anchor) => setPopover({ kind: "rename_stash", anchor, stash });

  const renameStash = async (stash: StashEntry, message: string) => {
    setPopover(undefined);
    await session.mutate(() => client.stashRename(path, stash.index, stash.sha, message));
  };

  const stashChanges = (message: string, untracked: boolean) => session.mutate(() => client.stashPush(path, message, untracked));

  async function restoreStash(kind: "apply" | "pop", stash: Pick<StashEntry, "index" | "sha">): Promise<StashRestore | undefined> {
    let restore: StashRestore | undefined;
    try {
      restore = await (kind === "apply" ? client.stashApply : client.stashPop)(path, stash.index, stash.sha);
      const message = restoreMessage(kind, restore);
      if (message !== undefined) session.inform(message);
    } catch (failure) {
      fail(failure);
    }
    await session.refresh();
    return restore;
  }

  async function restorePullStash(): Promise<void> {
    const sha = pendingPullStash;
    if (sha === undefined) return;
    dismissNotice(PULL_STASH_NOTICE);
    const stash = snapshot().stashes.find((entry) => entry.sha === sha);
    if (stash !== undefined && (await restoreStash("pop", stash)) === "applied") session.inform("Restored your stashed changes.");
  }

  function openStashMenu(stash: StashEntry, anchor: Anchor): void {
    setMenu({
      anchor,
      entries: stashMenu(stash),
      run: (id) => {
        if (id === "apply" || id === "pop") void restoreStash(id, stash);
        else if (id === "drop") dropStash(stash);
        else if (id === "inspect") deps.inspectStash(stash.sha);
        else if (id === "rename_stash") openRenameStash(stash, anchor);
      },
    });
  }

  function openFetchMenu(anchor: Anchor): void {
    setMenu({
      anchor,
      entries: fetchMenu(snapshot(), busy(), deps.offline()),
      run: (id) => {
        if (id === "fetch") void fetchAll();
        else if (id === "fetch_prune") void fetchAll(true);
      },
    });
  }

  function openPullMenu(anchor: Anchor): void {
    setMenu({
      anchor,
      entries: pullMenu(snapshot(), busy(), deps.pullMode(), deps.offline()),
      run: (id) => {
        if (id.startsWith("pull:")) void pull(id.slice("pull:".length) as PullMode);
      },
    });
  }

  function openPushMenu(anchor: Anchor): void {
    setMenu({
      anchor,
      entries: pushMenu(snapshot(), busy(), deps.offline()),
      run: (id) => {
        if (id === "push_to") openPushTo(anchor);
        else if (id === "force_push") void openForcePush();
      },
    });
  }

  async function finishOperation(step: () => Promise<"completed" | "conflicts">): Promise<void> {
    setOperationBusy(true);
    let outcome: "completed" | "conflicts" | undefined;
    try {
      outcome = await step();
      if (outcome === "conflicts") session.inform("The next step stopped on conflicts.");
    } catch (failure) {
      fail(failure);
    } finally {
      setOperationBusy(false);
    }
    await session.refresh();
    if (outcome === "completed") await restorePullStash();
  }

  const continueOperation = (message: string | null) => finishOperation(() => client.operationContinue(path, message));

  const skipOperation = () => finishOperation(() => client.operationSkip(path));

  function abortOperation(): void {
    const copy = abortCopy(snapshot());
    if (copy !== undefined) confirm(copy, () => void abortAndRestore());
  }

  async function abortAndRestore(): Promise<void> {
    if (await session.mutate(() => client.operationAbort(path))) await restorePullStash();
  }

  const stageAll = () => session.mutate(() => client.stageAll(path));

  const unstageAll = () => session.mutate(() => client.unstageAll(path));

  const files = createFileOps(session, { confirm, fail, showFile: deps.showFile });

  async function maintain(): Promise<void> {
    if (busy()) return;
    const result = await runSync("Maintain", (id) => client.maintenanceRun(path, id));
    if ("value" in result) session.inform("Repository maintenance finished");
  }

  const maintainReason = () => (busy() ? "Another operation is running" : undefined);

  const createPatchReason = () => (changeTotal(snapshot().counts) === 0 ? "There are no changes to put in a patch" : undefined);

  const markResolved = (files: string[]) => session.mutate(() => client.markResolved(path, files));

  return {
    menu,
    closeMenu: () => setMenu(undefined),
    history,
    closeHistory: () => setHistory(undefined),
    openRebaseEditor,
    openAuthorEdit: (shas: readonly string[]) => setHistory({ kind: "author", shas }),
    openSquash: (shas: readonly string[]) => setHistory({ kind: "squash", shas }),
    openRecompose: (base: string | undefined) => setHistory({ kind: "recompose", base }),
    popover,
    closePopover: () => setPopover(undefined),
    dialog,
    closeDialog: () => setDialog(undefined),
    sync,
    dismissSync: () => setSync({ kind: "idle" }),
    runNextStep,
    runLocal,
    incoming,
    seeIncoming,
    notices,
    dismissNotice,
    retrySync: () => retry?.(),
    operationBusy,
    checkout,
    checkoutRef,
    activateRef,
    openRefMenu,
    graphVisibility,
    openCreateWorktree,
    editHeadMessage,
    copyRefName,
    copyCommitSha,
    hideRef,
    showRef,
    openCreateBranch,
    submitCreateBranch,
    openCommitMenu,
    commitEntries,
    runCommitItem,
    openDropMenu,
    submitMerge,
    submitCreateTag,
    renameBranch,
    openStashForm,
    stashChanges,
    openStashMenu,
    openRenameStash,
    renameStash,
    inspectStash: (stash: Pick<StashEntry, "sha">) => deps.inspectStash(stash.sha),
    openFetchMenu,
    openPullMenu,
    openPushMenu,
    openBranchPicker,
    openSetUpstream,
    setUpstream,
    unsetUpstream,
    openPushTo,
    pushTo,
    deleteRemoteBranch,
    deleteRemoteBranches,
    deleteBranchAndRemote,
    offerSwitchStashes,
    fetchAll,
    pull,
    pullDefault,
    push,
    publish,
    autoFetch,
    autoFetchPause,
    undo,
    openMerge,
    startRebase,
    fastForward,
    openApplyCommit,
    startReset,
    openCreateTag,
    pushTag,
    deleteBranch,
    deleteBranches,
    deleteTags,
    openRenameBranch,
    openCreateBranchAt,
    openCreateBranchFromIssue,
    deleteLocalTag,
    moveTag,
    deleteTagOnRemote,
    dropStash,
    dropStashes,
    restoreStash,
    confirmForcePush,
    cancelSync,
    onProgress,
    continueOperation,
    skipOperation,
    abortOperation,
    markResolved,
    stageAll,
    unstageAll,
    files,
    createFile: files.createFile,
    deleteFile: files.deleteFile,
    viewFile: files.viewFile,
    editFile: (file?: string): void => void files.editFile(file),
    discardAll: files.discardAll,
    discardAllReason: files.discardAllReason,
    createPatch: (selected?: string[]): void => void files.createPatch(selected),
    createPatchReason,
    applyPatch: (): void => void files.applyPatch(),
    maintain,
    maintainReason,
    refresh: () => session.refresh(),
  };
}

export type RepoActions = ReturnType<typeof createRepoActions>;
