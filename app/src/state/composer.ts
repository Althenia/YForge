import { nextStepOf, type OperationResult } from "./syncModel";
import type { AmendInfo } from "../ipc/bindings/AmendInfo";
import type { FileChange } from "../ipc/bindings/FileChange";
import type { OptionalHook } from "../ipc/bindings/OptionalHook";
import type { ProfileList } from "../ipc/bindings/ProfileList";
import type { RepoSnapshot } from "../ipc/bindings/RepoSnapshot";
import { createEffect, createMemo, on, type Accessor } from "solid-js";
import { client, IpcError } from "../ipc/client";
import { createStoreFields } from "./clientStore";
import type { RepoSession } from "./repoSession";

export const SUMMARY_GUIDE = 72;

export const summaryRemaining = (summary: string): number => SUMMARY_GUIDE - Array.from(summary).length;

export type CommitButton = { label: string; disabledReason: string | undefined };

export function commitButton(input: { staged: number; summary: string; amend: boolean; busy: boolean; emptyFirstCommit: boolean }): CommitButton {
  if (input.busy) return { label: "Committing…", disabledReason: "Committing…" };
  const label = input.amend ? "Amend commit" : input.staged > 0 ? `Commit ${input.staged} ${input.staged === 1 ? "file" : "files"}` : "Commit";
  if (!input.amend && input.staged === 0 && !input.emptyFirstCommit) return { label, disabledReason: "Stage files to commit" };
  if (input.summary.trim() === "") return { label, disabledReason: "Write a summary to commit" };
  return { label, disabledReason: undefined };
}

export function stashButton(input: { files: ReadonlyArray<Pick<FileChange, "path" | "area">>; untracked: boolean; busy: boolean }): CommitButton {
  if (input.busy) return { label: "Stashing…", disabledReason: "Stashing…" };
  if (input.files.length === 0) return { label: "Stash", disabledReason: "No local changes to stash" };
  const taken = new Set(input.files.filter((file) => input.untracked || file.area !== "untracked").map((file) => file.path)).size;
  if (taken === 0) return { label: "Stash", disabledReason: "Only untracked files changed; include them to stash" };
  return { label: `Stash ${taken} ${taken === 1 ? "file" : "files"}`, disabledReason: undefined };
}

export const stashMessage = (title: string, description: string): string =>
  [title.trim(), description.trim()].filter((part) => part !== "").join("\n\n");

export function commitIdentityLabel(list: ProfileList | undefined): string | undefined {
  const profile = list?.profiles.find((candidate) => candidate.id === list.active);
  if (profile === undefined || (profile.author_name === "" && profile.author_email === "")) return undefined;
  return `Committing as ${profile.author_name} ${profile.author_email}`.trim();
}

export type ComposerTab = "commit" | "stash";

export function commitPushReason(input: {
  button: CommitButton;
  snapshot: Pick<RepoSnapshot, "head" | "remotes" | "operation">;
  amend: boolean;
  amendPushed: boolean;
  syncing: boolean;
}): string | undefined {
  if (input.button.disabledReason !== undefined) return input.button.disabledReason;
  if (input.snapshot.head.kind === "detached") return "Check out a branch to push";
  if (input.snapshot.remotes.length === 0) return "This repository has no remotes";
  if (input.snapshot.operation !== null) return "Finish the operation in progress first";
  if (input.syncing) return "Another sync is running";
  if (input.amend && input.amendPushed) return "This amend rewrites a pushed commit. Amend first, then use Force push";
  return undefined;
}

export function amendWarning(pushed: boolean, upstream: string | undefined): string | undefined {
  if (!pushed) return undefined;
  return `This commit is already on ${upstream ?? "its upstream"}. Amending rewrites it, and the next push needs a force push.`;
}

export type Draft = { summary: string; description: string };

export const amendDraft = (current: Draft, info: Pick<AmendInfo, "summary" | "description">): Draft =>
  current.summary.trim() === "" && current.description.trim() === ""
    ? { summary: info.summary, description: info.description }
    : current;

export function createComposer() {
  const field = createStoreFields<{
    commitSummary: string;
    commitDescription: string;
    amendSummary: string;
    amendDescription: string;
    amendSha: string | undefined;
    amend: boolean;
    pushed: boolean;
    prefill: Draft | undefined;
    busy: boolean;
    failure: IpcError | undefined;
    tab: ComposerTab;
    stashTitle: string;
    stashDescription: string;
    stashUntracked: boolean;
    stashing: boolean;
    skipHooks: readonly OptionalHook[];
  }>({
    commitSummary: "",
    commitDescription: "",
    amendSummary: "",
    amendDescription: "",
    amendSha: undefined,
    amend: false,
    pushed: false,
    prefill: undefined,
    busy: false,
    failure: undefined,
    tab: "commit",
    stashTitle: "",
    stashDescription: "",
    stashUntracked: false,
    stashing: false,
    skipHooks: [],
  });
  const [commitSummary, setCommitSummary] = field("commitSummary");
  const [commitDescription, setCommitDescription] = field("commitDescription");
  const [amendSummary, setAmendSummary] = field("amendSummary");
  const [amendDescription, setAmendDescription] = field("amendDescription");
  const [amendSha, setAmendSha] = field("amendSha");
  const [amend, setAmend] = field("amend");
  const [pushed, setPushed] = field("pushed");
  const [prefill, setPrefill] = field("prefill");
  const [busy, setBusy] = field("busy");
  const [failure, setFailure] = field("failure");
  const [tab, setTab] = field("tab");
  const [stashTitle, setStashTitle] = field("stashTitle");
  const [stashDescription, setStashDescription] = field("stashDescription");
  const [stashUntracked, setStashUntracked] = field("stashUntracked");
  const [stashing, setStashing] = field("stashing");
  const [skipHooks, setSkipHooks] = field("skipHooks");
  const summary = () => (amend() ? amendSummary() : commitSummary());
  const setSummary = (value: string) => (amend() ? setAmendSummary(value) : setCommitSummary(value));
  const description = () => (amend() ? amendDescription() : commitDescription());
  const setDescription = (value: string) => (amend() ? setAmendDescription(value) : setCommitDescription(value));
  return {
    summary,
    setSummary,
    description,
    setDescription,
    commitSummary,
    setCommitSummary,
    commitDescription,
    setCommitDescription,
    amendSummary,
    setAmendSummary,
    amendDescription,
    setAmendDescription,
    amendSha,
    setAmendSha,
    amend,
    setAmend,
    pushed,
    setPushed,
    prefill,
    setPrefill,
    busy,
    setBusy,
    failure,
    setFailure,
    tab,
    setTab,
    stashTitle,
    setStashTitle,
    stashDescription,
    setStashDescription,
    stashUntracked,
    setStashUntracked,
    stashing,
    setStashing,
    skipHooks,
    setSkipHooks,
  };
}

export type Composer = ReturnType<typeof createComposer>;

export function followHead(composer: Composer, headSha: Accessor<string | undefined>): void {
  const sha = createMemo(headSha);
  createEffect(
    on(
      sha,
      () => {
        if (!composer.amend()) return;
        const prefill = composer.prefill();
        const editedSummary = composer.amendSummary();
        const editedDescription = composer.amendDescription();
        const untouched = prefill !== undefined && editedSummary === prefill.summary && editedDescription === prefill.description;
        if (untouched) {
          composer.setAmendSummary("");
          composer.setAmendDescription("");
        } else if (composer.commitSummary().trim() === "" && composer.commitDescription().trim() === "") {
          composer.setCommitSummary(editedSummary);
          composer.setCommitDescription(editedDescription);
          composer.setAmendSummary("");
          composer.setAmendDescription("");
        }
        composer.setAmendSha(undefined);
        composer.setPrefill(undefined);
        composer.setAmend(false);
        composer.setPushed(false);
      },
      { defer: true },
    ),
  );
}

const asIpcError = (failure: unknown): IpcError =>
  failure instanceof IpcError ? failure : new IpcError({ kind: "internal", message: String(failure) });

export function createCommitAction(deps: {
  session: RepoSession;
  composer: Composer;
  staged: () => number;
  emptyFirstCommit: () => boolean;
  generating: () => boolean;
  onCommitted: (sha: string) => void;
  push: () => Promise<void>;
  track: <T>(label: string, work: () => Promise<T>, settle: (value: T) => OperationResult | undefined) => Promise<T>;
}) {
  const { session, composer } = deps;
  const button = () => deps.generating()
    ? { label: "Generating…", disabledReason: "Generating a commit message…" }
    : commitButton({ staged: deps.staged(), summary: composer.summary(), amend: composer.amend(), busy: composer.busy(), emptyFirstCommit: deps.emptyFirstCommit() });

  async function submit(options: { push: boolean } = { push: false }): Promise<void> {
    if (button().disabledReason !== undefined) return;
    composer.setBusy(true);
    composer.setFailure(undefined);
    const summary = composer.summary();
    const description = composer.description();
    const amend = composer.amend();
    const skipHooks = composer.skipHooks().map((hook) => hook.name);
    let sha: string;
    try {
      sha = await deps.track(
        amend ? "Amending" : "Committing",
        async () => {
          const created = await client.commit(session.path, summary, description, amend, skipHooks);
          await session.refresh();
          return created;
        },
        () => ({ outcome: `${amend ? "Amended" : "Committed"} “${summary}”`, next: nextStepOf(session.snapshot()) }),
      );
    } catch (failure) {
      composer.setFailure(asIpcError(failure));
      return;
    } finally {
      composer.setSkipHooks([]);
      composer.setBusy(false);
    }
    if (amend) {
      composer.setAmendSummary("");
      composer.setAmendDescription("");
      composer.setAmendSha(undefined);
      composer.setAmend(false);
      composer.setPushed(false);
      composer.setPrefill(undefined);
    } else {
      composer.setCommitSummary("");
      composer.setCommitDescription("");
    }
    deps.onCommitted(sha);
    if (!options.push) return;
    try {
      await deps.push();
    } catch (failure) {
      session.report(failure, "Push");
    }
  }

  async function toggleAmend(on: boolean): Promise<void> {
    composer.setFailure(undefined);
    if (!on) {
      composer.setAmend(false);
      composer.setPushed(false);
      composer.setPrefill(undefined);
      return;
    }
    try {
      const info = await session.read(["amend"], () => client.amendInfo(session.path));
      const sameHead = composer.amendSha() === info.sha;
      const current = sameHead
        ? { summary: composer.amendSummary(), description: composer.amendDescription() }
        : { summary: "", description: "" };
      const draft = amendDraft(current, info);
      composer.setAmendSummary(draft.summary);
      composer.setAmendDescription(draft.description);
      composer.setAmendSha(info.sha);
      composer.setPrefill(draft === current && sameHead ? composer.prefill() : draft);
      composer.setPushed(info.pushed);
      composer.setAmend(true);
    } catch (failure) {
      composer.setFailure(asIpcError(failure));
    }
  }

  return { button, submit, toggleAmend };
}
