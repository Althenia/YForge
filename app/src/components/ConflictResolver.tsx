import { keepPreviousData } from "@tanstack/solid-query";
import { useQuery } from "../state/query";
import { createEffect, createMemo, createSignal, For, Index, on, onCleanup, onMount, Show } from "solid-js";
import type { ConflictFile } from "../ipc/bindings/ConflictFile";
import type { ConflictRegionProposal } from "../ipc/bindings/ConflictRegionProposal";
import type { ConflictSide } from "../ipc/bindings/ConflictSide";
import type { Operation } from "../ipc/bindings/Operation";
import { client, IpcError } from "../ipc/client";
import { featureAvailable, featuresOptions } from "../state/aiFeatures";
import { createAiRun } from "../state/aiRun";
import { createExternalTools } from "../state/externalTools";
import { filesIn } from "../state/changes";
import type { DiffTarget } from "../state/diffModel";
import { conflictDescription, conflictSides, operationButtons, stepLabel } from "../state/operationModel";
import { repoKeys } from "../state/queryKeys";
import type { RepoActions } from "../state/repoActions";
import type { RepoSession } from "../state/repoSession";
import {
  anchorAtScroll,
  editedBoundaries,
  scrollTopAtAnchor,
  assemble,
  choose,
  hasPick,
  initialState,
  markResolvedReason,
  markerCount,
  mergeProgress,
  regionSideState,
  regionsOf,
  resolverCommand,
  savedContent,
  sideState,
  step,
  toggleAll,
  toggleLinePick,
  toggleSide,
  type Region,
  type ResolverState,
} from "../state/resolverModel";
import { MenuLabel } from "./ContextMenu";
import { Icon } from "./Icon";
import { TextArea } from "./TextArea";
import { tip } from "./Tooltip";
import { ToolButton } from "./ToolButton";

const OUTPUT_ROWS = 12;

type OutputState = { text: string; boundaries: number[]; edited: boolean };

type SavedDraft = {
  contentKey: string;
  state: ResolverState;
  output: OutputState;
  undo: { output: OutputState; state: ResolverState } | undefined;
  restore: OutputState | undefined;
  rationales: ConflictRegionProposal[];
};

const resolverDrafts = new WeakMap<object, Map<string, SavedDraft>>();

function draftsFor(session: RepoSession): Map<string, SavedDraft> {
  let map = resolverDrafts.get(session.scope);
  if (map === undefined) {
    map = new Map();
    resolverDrafts.set(session.scope, map);
  }
  return map;
}

type PaneKind = "current" | "incoming" | "output";

const sideNames: Record<ConflictSide, { title: string; word: string }> = {
  current: { title: "Yours", word: "yours" },
  incoming: { title: "Theirs", word: "theirs" },
};

const operationNoun: Partial<Record<Operation, string>> = {
  merge: "merge",
  rebase: "rebase",
  cherry_pick: "cherry-pick",
  revert: "revert",
  cherry_pick_sequence: "cherry-pick",
  revert_sequence: "revert",
};

export function ConflictResolver(props: {
  session: RepoSession;
  actions?: Pick<RepoActions, "operationBusy" | "continueOperation" | "skipOperation" | "abortOperation">;
  file: string;
  onClose?: () => void;
  onBack?: () => void;
  onOpenDiff?: (target: DiffTarget) => void;
  onOpenAiSettings?: () => void;
}) {
  const path = props.session.path;
  const [resolvedHere, setResolvedHere] = createSignal(false);
  const conflict = useQuery(() => ({
    queryKey: repoKeys.conflict(path, props.file),
    queryFn: () => client.conflictFile(path, props.file),
    placeholderData: keepPreviousData,
    gcTime: 0,
    enabled: !resolvedHere(),
  }));
  const [state, setState] = createSignal<ResolverState>({ picks: [], active: 0 });
  const [output, setOutput] = createSignal<OutputState>({ text: "", boundaries: [], edited: false });
  const [undo, setUndo] = createSignal<{ output: OutputState; state: ResolverState } | undefined>();
  const [restore, setRestore] = createSignal<OutputState | undefined>();
  const [rationales, setRationales] = createSignal<ConflictRegionProposal[]>([]);
  const [baseOpen, setBaseOpen] = createSignal(false);
  const [mergeMessage, setMergeMessage] = createSignal(props.session.snapshot().operation_detail?.message ?? "");
  const proposer = createAiRun(props.session.queryClient, (id) => client.aiProposeConflict(path, id, props.file));
  const features = useQuery(featuresOptions, () => props.session.queryClient);
  const tools = createExternalTools(props.session);
  const reloadConflict = () => void props.session.queryClient.invalidateQueries({ queryKey: repoKeys.conflict(path, props.file) });
  const panes: Partial<Record<ConflictSide, HTMLDivElement>> = {};
  let outBody: HTMLDivElement | undefined;
  let gutter: HTMLDivElement | undefined;
  let scrollSource: PaneKind = "current";
  const followers = new WeakMap<HTMLElement, { top: number; left: number }>();

  const back = () => (props.onBack ?? props.onClose)?.();
  const sides = () => conflictSides(props.session.snapshot());
  const labels = () => ({ current: sides().current.name, incoming: sides().incoming.name });
  const held = () => (conflict.error == null ? conflict.data : undefined);
  const loaded = () => (conflict.isPlaceholderData ? undefined : held());
  const failure = () => (resolvedHere() ? undefined : conflict.error instanceof IpcError ? conflict.error.message : conflict.error == null ? undefined : String(conflict.error));
  const regions = () => {
    const file = held();
    return file === undefined ? [] : regionsOf(file);
  };
  const active = () => regions()[state().active];
  const position = () => `Conflict ${state().active + 1} of ${regions().length}`;
  const reason = () => (regions().length === 0 ? undefined : markResolvedReason(output().text));
  const stageOnly = () => {
    const file = loaded();
    return file !== undefined && regions().length === 0 && !file.binary && file.sides.current && file.sides.incoming;
  };
  const left = () => markerCount(output().text);
  const outputLines = createMemo(() => output().text.split("\n"));
  const conflictedFiles = () => filesIn(props.session.snapshot().files, "conflicted").map((file) => file.path);
  const operation = () => props.session.snapshot().operation;
  const busy = () => props.actions?.operationBusy() ?? false;
  const remainingConflicts = () => conflictedFiles().filter((file) => !(resolvedHere() && file === props.file)).length;
  const progress = () =>
    mergeProgress({
      conflicted: remainingConflicts(),
      resolved: (props.session.snapshot().operation_detail?.resolved.length ?? 0) + (resolvedHere() && !(props.session.snapshot().operation_detail?.resolved ?? []).includes(props.file) ? 1 : 0),
      busy: busy(),
    });

  const derived = (file: ConflictFile, next: ResolverState): OutputState => {
    const built = assemble(file, next, labels());
    return { text: built.text, boundaries: built.boundaries, edited: false };
  };

  const load = (file: ConflictFile) => {
    const contentKey = loadedContent();
    const saved = draftsFor(props.session).get(props.file);
    if (saved !== undefined && saved.contentKey === contentKey) {
      setState(saved.state);
      setOutput(saved.output);
      setUndo(saved.undo);
      setRestore(saved.restore);
      setRationales(saved.rationales);
      setBaseOpen(false);
      return;
    }
    const start = initialState(file);
    setState(start);
    setOutput(derived(file, start));
    setUndo(undefined);
    setRestore(saved?.restore ?? (saved?.output.edited ? saved.output : saved?.undo?.output));
    setRationales([]);
    setBaseOpen(false);
  };

  const loadedContent = createMemo(() => {
    const file = loaded();
    return file === undefined ? undefined : JSON.stringify([props.file, file]);
  });
  createEffect(
    on(loadedContent, (content) => {
      const file = loaded();
      if (content !== undefined && file !== undefined) load(file);
    }),
  );
  createEffect(
    on(
      [state, output, undo, restore, rationales],
      ([nextState, nextOutput, nextUndo, nextRestore, nextRationales]) => {
        const file = loaded();
        if (file === undefined || file.file !== props.file) return;
        const contentKey = loadedContent();
        if (contentKey === undefined) return;
        const drafts = draftsFor(props.session);
        const hasWork =
          nextOutput.edited ||
          nextState.picks.some((picks) => picks.length > 0) ||
          nextUndo !== undefined ||
          nextRestore !== undefined ||
          nextRationales.length > 0;
        if (!hasWork) {
          drafts.delete(props.file);
          return;
        }
        drafts.set(props.file, {
          contentKey,
          state: nextState,
          output: nextOutput,
          undo: nextUndo,
          restore: nextRestore,
          rationales: nextRationales,
        });
      },
      { defer: true },
    ),
  );
  createEffect(
    on(
      () => props.file,
      () => {
        setResolvedHere(false);
        proposer.cancel();
        proposer.dismiss();
      },
      { defer: true },
    ),
  );

  const rebuild = (next: ResolverState, source: PaneKind = scrollSource) => {
    scrollSource = source;
    const file = loaded();
    if (file === undefined) return;
    const previous = output();
    if (previous.edited) setUndo({ output: previous, state: state() });
    setState(next);
    setOutput(derived(file, next));
    if (rationales().length > 0) setRestore(undefined);
    setRationales([]);
  };

  const undoRebuild = () => {
    const saved = undo();
    if (saved === undefined) return;
    setState(saved.state);
    setOutput(saved.output);
    setUndo(undefined);
  };

  const edit = (text: string) => {
    scrollSource = "output";
    setOutput({ text, boundaries: editedBoundaries(output().text, text, output().boundaries), edited: true });
    setUndo(undefined);
  };

  const propose = async () => {
    const file = loaded();
    const result = await proposer.start();
    if (file === undefined || loaded() !== file || result === undefined || result.regions.length === 0) return;
    const built = assemble(file, state(), labels(), Object.fromEntries(result.regions.map((region) => [region.index, region.text])));
    setRestore(output());
    setOutput({ text: built.text, boundaries: built.boundaries, edited: true });
    setUndo(undefined);
    setRationales([...result.regions].sort((a, b) => a.index - b.index));
  };

  const restoreMine = () => {
    const saved = restore();
    if (saved === undefined) return;
    const file = loaded();
    if (file) setState(initialState(file));
    setOutput(saved);
    setUndo(undefined);
    setRestore(undefined);
    setRationales([]);
  };

  const outputArea = () => outBody?.querySelector<HTMLTextAreaElement>("textarea") ?? undefined;
  const paneElement = (kind: PaneKind): HTMLElement | undefined => (kind === "output" ? outputArea() : panes[kind]);

  // Every context row and every conflict block is a shared anchor. Source
  // offsets include controls and wrapping. Output offsets come from its gutter,
  // whose rows wrap at the same width as the editable text.
  const offset = (kind: PaneKind, index: number): number => {
    const element = paneElement(kind);
    if (!element) return 0;
    if (kind === "output") {
      const line = output().boundaries[index] ?? outputLines().length;
      const row = gutter?.children[line] as HTMLElement | undefined;
      const last = gutter?.lastElementChild as HTMLElement | null;
      return row?.offsetTop ?? (last ? last.offsetTop + last.offsetHeight : 0);
    }
    return (element.children[index] as HTMLElement | undefined)?.offsetTop ?? element.scrollHeight;
  };

  const writeScroll = (element: HTMLElement, top: number, left: number) => {
    element.scrollTop = Math.max(0, Math.min(top, element.scrollHeight - element.clientHeight));
    element.scrollLeft = left;
    // Browser scroll events are asynchronous. Remember the actual, clamped
    // coordinates until an event reports a different (user-driven) position.
    followers.set(element, { top: element.scrollTop, left: element.scrollLeft });
    if (element === outputArea() && gutter) gutter.scrollTop = element.scrollTop;
  };

  const syncFrom = (source: PaneKind, element: HTMLElement) => {
    const expected = followers.get(element);
    if (expected?.top === element.scrollTop && expected.left === element.scrollLeft) return;
    scrollSource = source;
    followers.delete(element);
    const count = output().boundaries.length - 1;
    if (count <= 0) return;
    const anchor = anchorAtScroll(count, (index) => offset(source, index), element.scrollTop);
    for (const kind of ["current", "incoming", "output"] as const) {
      const target = paneElement(kind);
      if (kind === source || !target) continue;
      const top = element.scrollTop === 0 ? 0 : scrollTopAtAnchor((index) => offset(kind, index), anchor);
      writeScroll(target, top, element.scrollLeft);
    }
  };

  const alignAfterLayout = () => {
    const source = paneElement(scrollSource);
    if (!source?.isConnected) return;
    followers.delete(source);
    syncFrom(scrollSource, source);
  };
  createEffect(on(output, () => queueMicrotask(alignAfterLayout), { defer: true }));

  const navigate = (delta: 1 | -1) => {
    const next = step(state(), delta);
    setState(next);
    const hunk = panes.current?.querySelector(`.mt-hunk[data-region="${next.active}"]`);
    if (!hunk || !panes.current) return;
    const index = Array.prototype.indexOf.call(panes.current.children, hunk);
    for (const kind of ["current", "incoming", "output"] as const) {
      const pane = paneElement(kind);
      if (pane) writeScroll(pane, offset(kind, index) - pane.clientHeight / 2, pane.scrollLeft);
    }
  };

  const syncGutter = (event: Event) => {
    const area = event.target;
    if (area instanceof HTMLTextAreaElement) {
      if (gutter !== undefined && gutter.scrollTop !== area.scrollTop) gutter.scrollTop = area.scrollTop;
      syncFrom("output", area);
    }
  };

  const resolve = async () => {
    const file = loaded();
    if (file === undefined || reason() !== undefined) return;
    if (regions().length === 0 && !stageOnly()) return;
    const content = regions().length === 0 ? undefined : savedContent(file, output().text);
    const name = file.file;
    const ok = await props.session.mutate(() => (content === undefined ? client.markResolved(path, [name]) : client.conflictResolve(path, name, content)));
    if (!ok) return;
    draftsFor(props.session).delete(name);
    if (props.file !== name) return;
    setResolvedHere(true);
    const next = conflictedFiles().find((candidate) => candidate !== props.file);
    if (next !== undefined && props.onOpenDiff !== undefined) props.onOpenDiff({ source: "working", area: "conflicted", file: next });
    else if (operation() === null) back();
  };

  const useSide = (side: ConflictSide) => {
    if (loaded() === undefined) return;
    const name = props.file;
    void props.session.mutate(() => client.conflictTakeSide(path, name, side)).then((ok) => {
      if (ok) draftsFor(props.session).delete(name);
    });
  };

  const resetFile = async () => {
    const name = props.file;
    if (!(await props.session.mutate(() => client.conflictReset(path, name)))) return;
    draftsFor(props.session).delete(name);
    if (props.file !== name) return;
    const { data: file } = await conflict.refetch();
    if (file !== undefined) load(file);
  };

  const continueOp = () => {
    const message = mergeMessage().trim() === "" ? null : mergeMessage();
    if (props.actions !== undefined) void props.actions.continueOperation(operation() === "merge" ? message : null);
    else void props.session.mutate(() => client.operationContinue(path, operation() === "merge" ? message : null));
  };
  const skipOp = () => {
    if (props.actions !== undefined) void props.actions.skipOperation();
    else void props.session.mutate(() => client.operationSkip(path));
  };
  const abortOp = () => {
    if (props.actions !== undefined) props.actions.abortOperation();
    else void props.session.mutate(() => client.operationAbort(path));
  };

  const onKeyDown = (event: KeyboardEvent) => {
    const command = resolverCommand(event);
    if (command === undefined) return;
    const typing = event.target instanceof HTMLTextAreaElement || event.target instanceof HTMLInputElement;
    if (typing && command.kind !== "save") return;
    event.preventDefault();
    if (command.kind === "save") void resolve();
    else if (regions().length === 0) return;
    else if (command.kind === "choose") rebuild(choose(state(), state().active, command.choice, regions()));
    else navigate(command.kind === "next" ? 1 : -1);
  };

  const wholeFileNote = () => {
    const file = held();
    if (file === undefined) return undefined;
    if (file.binary) return "This is a binary file. Choose which version to keep.";
    if (!file.sides.current) return `${sides().current.name} deleted this file while the other side changed it. Keep the change or accept the deletion.`;
    if (!file.sides.incoming) return `${sides().incoming.name} deleted this file while the other side changed it. Keep the change or accept the deletion.`;
    return "No conflict markers remain in this file. Mark it resolved to stage its current content.";
  };

  const openConflictedFile = (offset: number) => {
    const files = conflictedFiles();
    const current = files.indexOf(props.file);
    const target = files[current + offset];
    if (target !== undefined && props.onOpenDiff !== undefined) props.onOpenDiff({ source: "working", area: "conflicted", file: target });
  };

  const Pane = (paneProps: { side: ConflictSide; file: ConflictFile }) => {
    const names = sideNames[paneProps.side];
    const allState = () => sideState(state(), paneProps.side, regions());
    const segments = () => {
      let index = 0;
      let nextLine = 1;
      return paneProps.file.segments.map((segment) => {
        const lines = segment.kind === "text" ? segment.lines : segment[paneProps.side];
        const first = nextLine;
        nextLine += lines.length;
        return { lines, first, region: segment.kind === "text" ? undefined : index++ };
      });
    };
    return (
      <section class="mt-pane" classList={{ [`side-${paneProps.side}`]: true }} aria-label={names.title}>
        <div class="mt-h">
          <span class="mt-title">
            <strong>{names.title}</strong> · <span class="mono">{sides()[paneProps.side].name}</span> · <span class="role">{sides()[paneProps.side].role}</span>
          </span>
          <button
            type="button"
            role="checkbox"
            class="mt-all"
            aria-checked={allState()}
            {...tip(allState() === "true" ? `Clear every ${names.word} block in this file` : `Use every ${names.word} block in this file`, undefined, "Select all")}
            onClick={() => rebuild(toggleAll(state(), paneProps.side, regions()), paneProps.side)}
          >
            <span class="mt-box" aria-hidden="true">
              <Show when={allState() !== "false"}>
                <Icon name={allState() === "true" ? "check" : "minus"} />
              </Show>
            </span>
            Select all
          </button>
          <span class="mt-nav" role="group" aria-label={`Conflict navigation in ${names.title}`}>
            <span class="mt-pos">{position()}</span>
            <button type="button" class="icon-btn dense" {...tip("Previous conflict", "P")} onClick={() => navigate(-1)}>
              <Icon name="previous" />
            </button>
            <button type="button" class="icon-btn dense" {...tip("Next conflict", "N")} onClick={() => navigate(1)}>
              <Icon name="next" />
            </button>
          </span>
        </div>
        <div
          class="mt-code"
          onScroll={(event) => syncFrom(paneProps.side, event.currentTarget)}
          ref={(element) => (panes[paneProps.side] = element)}
        >
          <Index each={segments()}>
            {(segment) => (
              <Show
                when={segment().region !== undefined}
                fallback={
                  <Index each={segment().lines}>{(line, i) => (
                    <div class="mt-line-row mt-ctx"><span class="mt-number" aria-hidden="true">{segment().first + i}</span><pre class="mt-line">{line() || "\u00a0"}</pre></div>
                  )}</Index>
                }
              >
                {(() => {
                  const region = () => segment().region ?? 0;
                  const regionObject = (): Region => regions()[region()] ?? { current: [], incoming: [], base: null };
                  const picks = () => state().picks[region()] ?? [];
                  const sideCheck = () => regionSideState(regionObject(), picks(), paneProps.side);
                  return (
                    <div class="mt-hunk" classList={{ "is-cur": state().active === region(), "is-on": sideCheck() !== "false" }} data-region={region()}>
                      <button
                        type="button"
                        role="checkbox"
                        class="mt-check"
                        aria-checked={sideCheck()}
                        aria-label={`Use ${names.word} for conflict ${region() + 1}`}
                        data-region={region()}
                        onClick={() => rebuild(toggleSide(state(), region(), paneProps.side, regionObject()), paneProps.side)}
                      >
                        <span class="mt-box" aria-hidden="true">
                          <Show when={sideCheck() !== "false"}>
                            <Icon name={sideCheck() === "true" ? "check" : "minus"} />
                          </Show>
                        </span>
                        Use {names.word}
                      </button>
                      <Show
                        when={segment().lines.length > 0}
                        fallback={
                          <button
                            type="button"
                            class="mt-number mt-empty"
                            aria-pressed={hasPick(picks(), paneProps.side, -1)}
                            aria-label={`Select empty ${names.word} side for conflict ${region() + 1}`}
                            data-line={-1}
                            onClick={() => rebuild(toggleLinePick(state(), region(), { side: paneProps.side, lineIndex: -1 }), paneProps.side)}
                          >
                            <span class="mt-line-text">(no lines)</span>
                          </button>
                        }
                      >
                        <div class="mt-lines">
                          <For each={segment().lines}>
                            {(line, lineIndex) => (
                              <div class="mt-line-row">
                                <button
                                  type="button"
                                  class="mt-number"
                                  aria-pressed={hasPick(picks(), paneProps.side, lineIndex())}
                                  aria-label={`${names.title} line ${segment().first + lineIndex()}, conflict ${region() + 1}`}
                                  data-line={lineIndex()}
                                  onClick={() => rebuild(toggleLinePick(state(), region(), { side: paneProps.side, lineIndex: lineIndex() }), paneProps.side)}
                                >
                                  {segment().first + lineIndex()}
                                </button>
                                <pre class="mt-line">{line}</pre>
                              </div>
                            )}
                          </For>
                        </div>
                      </Show>
                    </div>
                  );
                })()}
              </Show>
            )}
          </Index>
        </div>
      </section>
    );
  };

  const barOperation = () => {
    const current = operation();
    return current !== null && operationNoun[current] !== undefined ? current : null;
  };
  const barButtons = () => {
    const current = barOperation();
    return current === null ? undefined : operationButtons(current, remainingConflicts(), busy(), props.session.snapshot().operation_detail?.stopped_edit != null);
  };
  const barReason = () => (barOperation() === "merge" ? progress().commitReason : barButtons()?.continue.disabledReason);
  const showSkip = () => {
    const current = barOperation();
    return current === "rebase" || current === "cherry_pick" || current === "revert" || current === "cherry_pick_sequence" || current === "revert_sequence";
  };

  return (
    <section
      class="panel rpanel merge-tool"
      aria-label="Conflict resolver"
      aria-busy={conflict.isFetching}
      tabindex="-1"
      ref={(element) => queueMicrotask(() => element.focus())}
      onKeyDown={onKeyDown}
    >
      <div class="rhead">
        <span class="mono">{props.file}</span>
        <span class="dim">·</span>
        <span class="dim">
          <MenuLabel parts={conflictDescription(props.session.snapshot())} />
        </span>
        <Show when={conflictedFiles().length > 1 && props.onOpenDiff !== undefined}>
          <span class="rfile-pos">{`${conflictedFiles().indexOf(props.file) + 1} of ${conflictedFiles().length} files`}</span>
          <button type="button" class="icon-btn dense" {...tip("Previous conflicted file")} disabled={conflictedFiles().indexOf(props.file) <= 0} onClick={() => openConflictedFile(-1)}>
            <Icon name="previous" />
          </button>
          <button
            type="button"
            class="icon-btn dense"
            {...tip("Next conflicted file")}
            disabled={conflictedFiles().indexOf(props.file) >= conflictedFiles().length - 1}
            onClick={() => openConflictedFile(1)}
          >
            <Icon name="next" />
          </button>
        </Show>
        <span class="spacer" />
        <Show when={regions().length > 0 && (featureAvailable(features.data, "conflict_fix") || proposer.running())}>
          <Show
            when={proposer.running()}
            fallback={
              <button type="button" class="icon-btn dense ai-btn" {...tip("Propose a resolution for every conflict in this file")} onClick={() => void propose()}>
                <Icon name="wand" />
              </button>
            }
          >
            <button type="button" class="icon-btn dense ai-btn" aria-busy="true" disabled {...tip("Proposing a resolution…")}>
              <Icon name="wand" />
            </button>
            <button type="button" class="icon-btn dense" {...tip("Cancel proposing")} onClick={proposer.cancel}>
              <Icon name="close" />
            </button>
          </Show>
        </Show>
        <ToolButton
          action="Open in external merge tool"
          icon="merge"
          reason={tools.mergeReason()}
          onRun={() => void tools.openMerge(props.file, reloadConflict)}
        />
        <button type="button" class="btn sm" onClick={back}>
          Back to graph
        </button>
      </div>
      <div class="rbody">
        <Show when={resolvedHere() && barOperation() !== null}>
          <div class="note" role="status">{`All conflicts resolved. Finish the ${operationNoun[barOperation()!] ?? "operation"} below.`}</div>
        </Show>
        <Show when={failure()}>{(message) => <div class="graph-error" role="alert">{message()}</div>}</Show>
        <Show when={held()}>
          {(file) => (
            <Show
              when={regions().length > 0}
              fallback={
                <>
                  <div class="note attention" role="status">{wholeFileNote()}</div>
                  <div class="actions" role="group" aria-label="Choose a version">
                    <button type="button" class="btn sm" onClick={() => useSide("current")}>
                      {file().sides.current ? "Use current version" : "Accept current deletion"}
                    </button>
                    <button type="button" class="btn sm" onClick={() => useSide("incoming")}>
                      {file().sides.incoming ? "Use incoming version" : "Accept incoming deletion"}
                    </button>
                  </div>
                </>
              }
            >
              <Show when={proposer.failure()}>
                {(error) => (
                  <div class="note danger" role="alert">
                    <strong>{error().message}</strong>
                    <Show when={error().detail}>{(detail) => <span class="hint-text">{detail()}</span>}</Show>
                    <Show when={error().action}>
                      {(action) => (
                        <button type="button" class="btn sm" onClick={() => props.onOpenAiSettings?.()}>
                          <Icon name={action() === "sign_in" ? "key" : "settings"} />
                          {action() === "sign_in" ? "Sign in" : "Open AI settings"}
                        </button>
                      )}
                    </Show>
                  </div>
                )}
              </Show>
              <div class="mt-sides">
                <Pane side="current" file={file()} />
                <Pane side="incoming" file={file()} />
              </div>
              <Show when={active()?.base}>
                {(base) => (
                  <div class="cbase">
                    <button type="button" class="cbase-toggle" aria-expanded={baseOpen()} onClick={() => setBaseOpen(!baseOpen())}>
                      <Icon name="chevron" />
                      {`Show base of conflict ${state().active + 1}`}
                    </button>
                    <Show when={baseOpen()}>
                      <pre>{base().join("\n")}</pre>
                    </Show>
                  </div>
                )}
              </Show>
              <section class="mt-out" aria-label="Output">
                <div class="out-h">
                  <span class="out-title">
                    <strong>Output</strong> <span class="dim">Exactly what will be saved. Type to edit; unresolved parts show Git's conflict markers.</span>
                  </span>
                  <span class="out-state" classList={{ warn: left() > 0, ok: left() === 0 }} role="status">
                    <Icon name={left() > 0 ? "warning" : "check"} />
                    {left() > 0 ? `${left()} ${left() === 1 ? "conflict marker" : "conflict markers"} left` : "No conflicts left"}
                  </span>
                </div>
                <Show when={undo()}>
                  <div class="note attention" role="status">
                    <span>Rebuilt the Output from your choices, replacing your edits.</span>
                    <button type="button" class="btn sm" onClick={undoRebuild}>
                      <Icon name="undo" />
                      Undo
                    </button>
                  </div>
                </Show>
                <Show when={rationales().length > 0 || restore() !== undefined}>
                  <div class="note attention" role="status">
                    <Show
                      when={rationales().length > 0}
                      fallback={<span>This file changed on disk. Your previous manual edits can be restored.</span>}
                    >
                      <span>Draft from your AI provider. Review and edit it; nothing changes in Git until you mark the file resolved.</span>
                      <For each={rationales()}>{(proposal) => <span>Conflict {proposal.index + 1}: {proposal.rationale}</span>}</For>
                    </Show>
                    <Show when={restore() !== undefined}>
                      <button type="button" class="btn sm" onClick={restoreMine}>
                        <Icon name="undo" />
                        Restore my text
                      </button>
                    </Show>
                  </div>
                </Show>
                <div
                  class="out-body"
                  ref={(element) => {
                    outBody = element;
                    element.addEventListener("scroll", syncGutter, true);
                    onMount(() => {
                      const area = outputArea();
                      if (!area || !gutter) return;
                      const updateSize = () => {
                        if (!gutter) return;
                        gutter.style.setProperty("--output-text-width", area.clientWidth + "px");
                        gutter.style.height = area.clientHeight + "px";
                        alignAfterLayout();
                      };
                      const observer = new ResizeObserver(updateSize);
                      observer.observe(area);
                      updateSize();
                      onCleanup(() => observer.disconnect());
                    });
                  }}
                >
                  <div class="out-ln" aria-hidden="true" ref={gutter} style={{ width: outputLines().length.toString().length + "ch" }}>
                    <Index each={outputLines()}>{(line, i) => (
                      <div class="out-line"><span>{i + 1}</span><span class="out-measure">{line() || "\u00a0"}</span></div>
                    )}</Index>
                  </div>
                  <TextArea label="Output" value={output().text} minRows={OUTPUT_ROWS} maxRows={OUTPUT_ROWS} onInput={edit} />
                </div>
              </section>
            </Show>
          )}
        </Show>
      </div>
      <div class="rfoot">
        <button type="button" class="btn primary" disabled={loaded() === undefined || reason() !== undefined || (regions().length === 0 && !stageOnly())} onClick={() => void resolve()}>
          <Icon name="check" />
          Mark resolved <span class="hint">⌘S</span>
        </button>
        <Show when={regions().length > 0}>
          <button type="button" class="btn" onClick={() => void resetFile()}>
            Reset file
          </button>
        </Show>
        <Show when={reason()}>{(text) => <span class="reason">{text()}</span>}</Show>
      </div>
      <Show when={barOperation()}>
        {(current) => (
          <section class="mergebar" aria-label={`Finish the ${operationNoun[current()]}`}>
            <span class="mb-progress">
              <Icon name={barReason() === undefined ? "check" : "merge"} />
              <strong>{current() === "merge" ? progress().label : current() === "rebase" ? (stepLabel(props.session.snapshot()) ?? progress().label) : progress().label}</strong>
            </span>
            <Show when={current() === "rebase" && stepLabel(props.session.snapshot())}>
              <span class="reason">{stepLabel(props.session.snapshot())}</span>
            </Show>
            <Show when={barReason()}>{(text) => <span class="reason" id="merge-commit-reason">{text()}</span>}</Show>
            <span class="spacer" />
            <Show when={current() === "merge"}>
              <TextArea label="Merge message" value={mergeMessage()} minRows={1} maxRows={3} onInput={setMergeMessage} />
            </Show>
            <button type="button" class="btn danger" disabled={busy()} onClick={abortOp}>
              {barButtons()?.abortLabel ?? `Abort ${operationNoun[current()]}`}
            </button>
            <Show when={showSkip()}>
              <button type="button" class="btn" disabled={busy()} onClick={skipOp}>
                Skip
              </button>
            </Show>
            <button
              type="button"
              class="btn primary"
              disabled={barReason() !== undefined}
              aria-describedby={barReason() === undefined ? undefined : "merge-commit-reason"}
              {...(barReason() === undefined ? {} : tip(barReason()!))}
              onClick={continueOp}
            >
              <Icon name="commit" />
              {current() === "merge" ? "Commit merge" : "Continue"}
            </button>
          </section>
        )}
      </Show>
    </section>
  );
}
