import { keepPreviousData } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, on, onMount, Show } from "solid-js";
import type { BlameRun } from "../ipc/bindings/BlameRun";
import type { DiffHunk } from "../ipc/bindings/DiffHunk";
import type { FileRevision } from "../ipc/bindings/FileRevision";
import { client } from "../ipc/client";
import { relativeAge } from "../format";
import { useNow } from "../state/clock";
import { createDiffController } from "../state/diffController";
import { diffModes, type DiffTarget } from "../state/diffModel";
import type { DiffPrefs } from "../state/diffPrefs";
import { blameLineInfo, blameRows, clampLine, createFileHistory, deletedNotice, historyViews, revertedNotice, revertReason, stepLine, type FileHistoryState } from "../state/fileHistory";
import type { FileHistoryRequest } from "../state/fileHistoryRequest";
import { fileViewError, type FileViewTarget } from "../state/fileView";
import { useQuery } from "../state/query";
import { repoKeys } from "../state/queryKeys";
import type { RepoSession } from "../state/repoSession";
import { createDiffStep, DiffBody } from "./DiffView";
import { FileBody, FileLines } from "./FileView";
import { Icon } from "./Icon";
import { Switch } from "./Switch";
import { PendingLine } from "./PendingLine";
import { tip } from "./Tooltip";

const optionId = (sha: string) => `file-history-${sha}`;

function ViewSwitch(props: { state: FileHistoryState }) {
  return (
    <span class="seg" role="group" aria-label="View">
      <For each={historyViews}>
        {(entry) => (
          <button type="button" classList={{ on: props.state.view() === entry.view }} aria-pressed={props.state.view() === entry.view} onClick={() => props.state.setView(entry.view)}>
            {entry.label}
          </button>
        )}
      </For>
    </span>
  );
}

function HistoryDiff(props: { session: RepoSession; state: FileHistoryState; revision: () => FileRevision; prefs: DiffPrefs }) {
  const target = (): DiffTarget => ({ source: "commit", sha: props.revision().sha, file: props.revision().path });
  const diff = createDiffController({ session: props.session, target, prefs: props.prefs, commitWhitespace: true });
  const mode = () => props.prefs.mode();
  let pane: HTMLDivElement | undefined;
  const { step, unit, track } = createDiffStep(diff, mode, () => pane);
  const reason = () => revertReason(props.prefs.ignoreWhitespace());
  const shownRevision = createMemo<FileRevision | undefined>((previous) => (diff.shown() === undefined || diff.diff.isPlaceholderData ? previous : props.revision()));

  const revert = (index: number) => {
    const shown = shownRevision();
    if (reason() !== undefined || shown === undefined) return;
    const { sha, short, path } = shown;
    void props.session.mutate(() => client.revertHunk(props.session.path, sha, path, index)).then((ok) => {
      if (ok) props.session.inform(revertedNotice(path, short));
    });
  };

  const revertButton = (_: DiffHunk, index: number) => (
    <button
      type="button"
      class="btn sm"
      {...tip(reason() ?? "Undo this hunk in your working tree", undefined, "Revert hunk")}
      aria-disabled={reason() === undefined ? undefined : "true"}
      onClick={() => revert(index)}
    >
      <Icon name="undo" size={14} />
      Revert hunk
    </button>
  );

  return (
    <div class="hpane" ref={pane} aria-busy={diff.diff.isFetching} onFocusIn={track}>
      <PendingLine pending={diff.diff.isFetching} label="Loading diff" />
      <div class="dtool" role="toolbar" aria-label="History options">
        <ViewSwitch state={props.state} />
        <span class="seg" role="group" aria-label="Diff mode">
          <For each={diffModes}>
            {(entry) => (
              <button type="button" classList={{ on: mode() === entry.mode }} aria-pressed={mode() === entry.mode} onClick={() => props.prefs.setMode(entry.mode)}>
                {entry.label}
              </button>
            )}
          </For>
        </span>
        <span class="dws">
          <Switch label="Ignore whitespace" checked={props.prefs.ignoreWhitespace()} onChange={props.prefs.setIgnoreWhitespace} />
          <span>Ignore whitespace</span>
        </span>
        <span class="dnav" role="group" aria-label="Change navigation">
          <button type="button" class="icon-btn dense" {...tip(`Previous ${unit()}`, "P")} onClick={() => step(-1)}>
            <Icon name="previous" />
          </button>
          <button type="button" class="icon-btn dense" {...tip(`Next ${unit()}`, "N")} onClick={() => step(1)}>
            <Icon name="next" />
          </button>
        </span>
      </div>
      <DiffBody diff={diff} target={target()} mode={mode()} hunkActions={revertButton} />
    </div>
  );
}

function HistoryFile(props: { session: RepoSession; state: FileHistoryState; revision: () => FileRevision; onViewFile: (target: FileViewTarget) => void }) {
  return (
    <div class="hpane">
      <div class="dtool" role="toolbar" aria-label="History options">
        <ViewSwitch state={props.state} />
      </div>
      <Show
        when={props.revision().status === "deleted"}
        fallback={<FileBody session={props.session} file={props.revision().path} rev={props.revision().sha} onOpenFile={(file, fragment) => props.onViewFile({ file, rev: props.revision().sha, source: props.revision().short, fragment })} />}
      >
        <div class="dbody">
          <div class="empty">{deletedNotice(props.revision().path, props.revision().short)}</div>
        </div>
      </Show>
    </div>
  );
}

function HistoryBlame(props: {
  session: RepoSession;
  state: FileHistoryState;
  revision: () => FileRevision;
  initialLine?: number;
  onPick: (sha: string) => void;
  onViewFile: (target: FileViewTarget) => void;
  onEditFile?: (target: FileViewTarget) => void;
}) {
  const path = props.session.path;
  const now = useNow();
  const deleted = () => props.revision().status === "deleted";
  const blame = useQuery(() => ({
    queryKey: repoKeys.read(path, "file-blame", props.revision().path, props.revision().sha),
    queryFn: () => client.fileBlame(path, props.revision().path, props.revision().sha),
    placeholderData: keepPreviousData,
    enabled: !deleted(),
  }));
  const runs = (): BlameRun[] => (blame.error == null && !deleted() ? (blame.data ?? []) : []);
  const rows = createMemo(() => blameRows(runs()));
  const lines = createMemo(() => rows().map((row) => row.text));
  const [selectedLine, setSelectedLine] = createSignal<number | undefined>(props.initialLine);
  let body: HTMLDivElement | undefined;

  createEffect(() => {
    const total = rows().length;
    const current = selectedLine();
    if (total === 0 || current === undefined) return;
    const clamped = clampLine(current, total);
    if (clamped !== current) setSelectedLine(clamped);
  });

  const activeInfo = createMemo(() => blameLineInfo(runs(), rows(), selectedLine()));

  const sourceAt = (run: BlameRun): FileViewTarget => ({
    file: props.state.revisions().find((revision) => revision.sha === run.sha)?.path ?? props.revision().path,
    rev: run.sha,
    source: run.short,
  });
  const [reveal, setReveal] = createSignal<{ index: number; nonce: number }>();
  const selectLine = (line: number) => {
    const next = clampLine(line, rows().length);
    if (next === undefined) return;
    setSelectedLine(next);
    setReveal((previous) => ({ index: next - 1, nonce: (previous?.nonce ?? 0) + 1 }));
  };

  const stepBlameLine = (key: string) => {
    const next = stepLine(selectedLine(), rows().length, key);
    if (next === undefined) return false;
    selectLine(next);
    return true;
  };

  const gutter = (index: number) => {
    const row = rows()[index];
    const run = row === undefined ? undefined : runs()[row.run];
    return (
      <span class="bgut" classList={{ alt: (row?.run ?? 0) % 2 === 1 }} data-find-skip>
        <Show when={row?.first === true && run}>
          {(entry) => (
            <button
              type="button"
              {...tip(`${entry().summary} · ${entry().short}`, undefined, `Select ${entry().short} by ${entry().author}`)}
              onClick={(event) => {
                event.stopPropagation();
                props.onPick(entry().sha);
              }}
            >
              <span class="mono">{entry().short}</span>
              <span class="bauthor">{entry().author}</span>
              <span class="bage">{relativeAge(entry().time, now())} ago</span>
            </button>
          )}
        </Show>
      </span>
    );
  };

  return (
    <div class="hpane" aria-busy={blame.isFetching}>
      <div class="dtool" role="toolbar" aria-label="History options">
        <ViewSwitch state={props.state} />
        <Show when={rows().length > 0}>
          <span class="blame-nav" role="group" aria-label="Line navigation">
            <button type="button" class="icon-btn dense" {...tip("Previous line", "↑")} onClick={() => stepBlameLine("ArrowUp")}>
              <Icon name="previous" />
            </button>
            <button type="button" class="icon-btn dense" {...tip("Next line", "↓")} onClick={() => stepBlameLine("ArrowDown")}>
              <Icon name="next" />
            </button>
            <input
              type="number"
              class="blame-jump"
              min={1}
              max={rows().length}
              aria-label="Go to line"
              placeholder="Line"
              value={selectedLine() ?? ""}
              onChange={(event) => {
                const parsed = Number.parseInt(event.currentTarget.value, 10);
                if (Number.isFinite(parsed)) selectLine(parsed);
              }}
            />
          </span>
        </Show>
      </div>
      <Show when={activeInfo()}>
        {(info) => (
          <div class="blame-line-bar" role="region" aria-label="Blame line details">
            <span class="mono">Line {info().line}</span>
            <span class="mono">{info().run.short}</span>
            <span class="blame-line-meta">
              {info().run.author} · {relativeAge(info().run.time, now())} ago · {info().run.summary}
            </span>
            <span class="blame-line-actions">
              <button type="button" class="btn sm" onClick={() => props.onPick(info().run.sha)}>
                Blame at {info().run.short}
              </button>
              <button
                type="button"
                class="btn sm"
                onClick={() => {
                  props.onPick(info().run.sha);
                  props.state.setView("diff");
                }}
              >
                View diff
              </button>
              <button
                type="button"
                class="btn sm"
                onClick={() => props.onViewFile(sourceAt(info().run))}
              >
                View file
              </button>
              <Show when={props.onEditFile !== undefined}>
                <button
                  type="button"
                  class="btn sm"
                  onClick={() => props.onEditFile?.(sourceAt(info().run))}
                >
                  Edit draft
                </button>
              </Show>
            </span>
          </div>
        )}
      </Show>
      <div
        class="dbody blame"
        ref={body}
        tabindex="0"
        onKeyDown={(event) => {
          if (event.metaKey || event.ctrlKey || event.altKey) return;
          if (stepBlameLine(event.key)) event.preventDefault();
        }}
      >
        <Show when={deleted()}>
          <div class="empty">{deletedNotice(props.revision().path, props.revision().short)}</div>
        </Show>
        <Show when={!deleted() && blame.error}>
          {(error) => (
            <div class="graph-error" role="alert">
              {fileViewError(error())}
            </div>
          )}
        </Show>
        <Show when={lines().length > 0}>
          <FileLines
            file={props.revision().path}
            lines={lines()}
            report={props.session.report}
            scroller={() => body}
            gutter={gutter}
            highlight={(index) => runs()[rows()[index]?.run ?? -1]?.sha === props.state.selected()?.sha}
            activeLine={(index) => selectedLine() === index + 1}
            reveal={reveal()}
            onSelectLine={selectLine}
          />
        </Show>
      </div>
    </div>
  );
}

export function FileHistory(props: {
  session: RepoSession;
  request: FileHistoryRequest;
  prefs: DiffPrefs;
  onClose: () => void;
  onSelectCommit: (sha: string) => void;
  onViewFile: (target: FileViewTarget) => void;
  onEditFile?: (target: FileViewTarget) => void;
}) {
  const state = createFileHistory(props.session, props.request);
  const now = useNow();
  let list: HTMLDivElement | undefined;

  createEffect(on(() => state.selected()?.sha, (sha) => sha !== undefined && props.onSelectCommit(sha)));
  onMount(() => list?.focus());

  const onListKey = (event: KeyboardEvent) => {
    if (event.metaKey || event.ctrlKey || event.altKey || !state.step(event.key)) return;
    event.preventDefault();
    const sha = state.selected()?.sha;
    if (sha !== undefined) document.getElementById(optionId(sha))?.scrollIntoView({ block: "nearest" });
  };

  const pick = (sha: string) => {
    state.select(sha);
    list?.focus();
  };

  const loaded = () => state.history.data !== undefined && state.history.error == null;

  return (
    <section
      class="panel dpanel hpanel"
      aria-label="File history"
      aria-busy={state.history.isFetching}
      tabindex="-1"
      onKeyDown={(event) => {
        if (event.key === "Escape" && !event.defaultPrevented) {
          event.preventDefault();
          props.onClose();
        }
      }}
    >
      <div class="dhead">
        <nav class="crumbs" aria-label="Breadcrumb">
          <button type="button" class="link" onClick={props.onClose}>
            Graph
          </button>
          <span aria-hidden="true">›</span>
          <span>File history</span>
          <span aria-hidden="true">›</span>
          <span class="path" aria-current="page">
            {props.request.file}
          </span>
        </nav>
        <span class="spacer" />
        <Show when={props.onEditFile && state.selected()}>{(revision) => (
          <button type="button" class="btn sm" disabled={revision().status === "deleted"} onClick={() => props.onEditFile?.({ file: revision().path, rev: revision().sha, source: revision().short })}>
            <Icon name="edit" />Edit draft
          </button>
        )}</Show>
        <button type="button" class="icon-btn dense" {...tip("Close file history", "Esc")} onClick={props.onClose}>
          <Icon name="close" />
        </button>
      </div>
      <div class="hsplit">
        <div
          ref={list}
          class="hlist"
          role="listbox"
          tabindex="0"
          aria-label={`Commits that changed ${props.request.file}`}
          aria-activedescendant={state.selected() === undefined ? undefined : optionId((state.selected() as FileRevision).sha)}
          onKeyDown={onListKey}
        >
          <For each={state.revisions()}>
            {(revision) => (
              <div
                id={optionId(revision.sha)}
                class="hist-row"
                classList={{ sel: state.selected()?.sha === revision.sha }}
                role="option"
                aria-selected={state.selected()?.sha === revision.sha}
                onClick={() => pick(revision.sha)}
              >
                <span class="htext">
                  <span class="hsum">{revision.summary}</span>
                  <span class="hmeta">
                    {revision.author} · {relativeAge(revision.time, now())} ago
                  </span>
                  <Show when={revision.path !== props.request.file}>
                    <span class="hrename mono">{revision.path}</span>
                  </Show>
                </span>
                <span class="mono hsha">{revision.short}</span>
              </div>
            )}
          </For>
        </div>
        <div class="hmain">
          <Show when={state.history.error}>
            {(error) => (
              <div class="graph-error" role="alert">
                {fileViewError(error())}
              </div>
            )}
          </Show>
          <Show when={loaded() && state.revisions().length === 0}>
            <div class="empty">No commit has changed {props.request.file} yet.</div>
          </Show>
          <Show when={state.selected() !== undefined}>
            <Show when={state.view() === "diff"}>
              <HistoryDiff session={props.session} state={state} revision={() => state.selected() as FileRevision} prefs={props.prefs} />
            </Show>
            <Show when={state.view() === "file"}>
              <HistoryFile session={props.session} state={state} revision={() => state.selected() as FileRevision} onViewFile={props.onViewFile} />
            </Show>
            <Show when={state.view() === "blame"}>
              <HistoryBlame
                session={props.session}
                state={state}
                revision={() => state.selected() as FileRevision}
                initialLine={props.request.line}
                onPick={pick}
                onViewFile={props.onViewFile}
                onEditFile={props.onEditFile}
              />
            </Show>
          </Show>
        </div>
      </div>
    </section>
  );
}
