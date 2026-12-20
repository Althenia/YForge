import { keepPreviousData } from "@tanstack/solid-query";
import { createEffect, For, on, Show } from "solid-js";
import { formatAbsolute, relativeAge, splitPath } from "../format";
import { client, IpcError } from "../ipc/client";
import { handleMarkdownClick, renderMarkdown } from "../state/markdown";
import { useNow } from "../state/clock";
import type { PlatformActions } from "../state/platformActions";
import { countOf, partialFilesNote } from "../state/listCount";
import { changeTotals, epochSeconds, fileBadgeClass, fileStatus, fileWord, mergeabilityView, platformFailure, prStateView } from "../state/platformModel";
import { statusIcon } from "../state/changes";
import { platformKeys } from "../state/queryKeys";
import { useQuery } from "../state/query";
import { createSettled } from "../state/settled";
import type { RepoSession } from "../state/repoSession";
import { createIssueChips } from "../state/jiraIssues";
import { pullText } from "../state/jiraModel";
import { Delta } from "./CommitInspector";
import { IssueChips } from "./IssueChip";
import { Icon } from "./Icon";
import { tip } from "./Tooltip";

const MERGE_REASON = "Only an open pull request can be merged";

function When(props: { label: string; timestamp: string; now: number }) {
  const seconds = () => epochSeconds(props.timestamp);
  return (
    <div class="mrow">
      <span class="k">{props.label}</span>
      <span class="v" title={formatAbsolute(seconds())}>
        {formatAbsolute(seconds())} <span class="ago">· {relativeAge(seconds(), props.now)} ago</span>
      </span>
    </div>
  );
}

const pullScrollPositions = new WeakMap<object, Map<number, number>>();

function readPullScroll(sessionKey: object, number: number): number | undefined {
  return pullScrollPositions.get(sessionKey)?.get(number);
}

function writePullScroll(sessionKey: object, number: number, top: number): void {
  let byNumber = pullScrollPositions.get(sessionKey);
  if (byNumber === undefined) {
    byNumber = new Map();
    pullScrollPositions.set(sessionKey, byNumber);
  }
  byNumber.set(number, top);
}

export function PullRequestInspector(props: { session: RepoSession; platform: PlatformActions; number: number }) {
  const path = props.session.path;
  const details = useQuery(() => ({
    queryKey: platformKeys.pr(path, props.number),
    queryFn: () => client.platformPrDetail(path, props.number),
    placeholderData: keepPreviousData,
  }));
  const chips = createIssueChips(() => (details.data === undefined ? [] : [pullText(details.data.pull)]));
  const now = useNow();
  const shown = () => (details.error == null ? details.data : undefined);
  const markdown = createSettled(
    () => shown()?.pull.body || false,
    async (text) => {
      try {
        return { html: await renderMarkdown(text), failure: undefined };
      } catch (error) {
        props.session.report(error);
        return { html: "", failure: error instanceof Error ? error.message : String(error) };
      }
    },
  );
  let scroller: HTMLDivElement | undefined;
  createEffect(
    on(
      () => shown()?.pull.number,
      (number, previous) => {
        if (number === undefined || scroller === undefined) return;
        const savedTop = readPullScroll(props.session.scope, number);
        if (savedTop !== undefined) scroller.scrollTop = savedTop;
        else if (previous !== undefined && number !== previous) scroller.scrollTop = 0;
      },
    ),
  );
  const failure = () => (details.error == null ? undefined : platformFailure(details.error instanceof IpcError ? details.error : new IpcError({ kind: "internal", message: String(details.error) })));

  return (
    <aside class="panel inspector" aria-label="Pull request" aria-busy={details.isFetching}>
      <Show when={details.isFetching}>
        <div class="connected-pending-bar" aria-hidden="true" />
      </Show>
      <Show
        when={shown()}
        fallback={
          <div class="ihead">
            <h2>{failure() === undefined ? "Loading pull request…" : "Pull request unavailable"}</h2>
            <p class="ref">#{props.number}</p>
            <Show when={failure()}>
              {(problem) => (
                <div class="connected-inline-error" role="alert">
                  <span>{problem().message}</span>
                  <div class="hrow">
                    <button type="button" class="btn sm" onClick={() => void details.refetch()}>
                      Retry
                    </button>
                    <Show when={problem().action}>
                      <button type="button" class="btn sm" onClick={props.platform.editConnection}>
                        Edit connection
                      </button>
                    </Show>
                  </div>
                </div>
              )}
            </Show>
          </div>
        }
      >
        {(detail) => {
          const pull = () => detail().pull;
          const state = () => prStateView(pull().state);
          const merge = () => mergeabilityView(pull());
          const totals = () => changeTotals(detail().files);
          const filesPaging = () => ({ total: detail().files_total, capped: detail().files_capped });
          return (
            <>
              <div class="ihead">
                <h2>
                  #{pull().number} {pull().title}
                </h2>
                <Show when={chips.keysFor(pullText(pull())).length > 0}>
                  <p class="issue-chips">
                    <IssueChips keys={chips.keysFor(pullText(pull()))} lookup={chips.lookup} />
                  </p>
                </Show>
                <p>
                  <span class="pull-state" classList={{ ok: state().tone === "ok", info: state().tone === "info", danger: state().tone === "danger" }}>
                    <Icon name={state().icon} size={14} />
                    {state().label}
                  </span>{" "}
                  {pull().author}
                </p>
                <div class="hrow ihead-actions">
                  <button type="button" class="btn sm" onClick={() => props.platform.openInBrowser(pull())}>
                    <Icon name="open" size={14} />
                    Open in browser
                  </button>
                  <button
                    type="button"
                    class="btn sm"
                    {...tip(pull().state === "open" ? "Merge pull request…" : MERGE_REASON, undefined, "Merge pull request")}
                    aria-disabled={pull().state === "open" ? undefined : "true"}
                    onClick={() => pull().state === "open" && props.platform.requestMerge(pull())}
                  >
                    <Icon name="merge" size={14} />
                    Merge…
                  </button>
                </div>
              </div>
              <div
                class="ilist commit-body"
                ref={scroller}
                onScroll={(event) => writePullScroll(props.session.scope, pull().number, event.currentTarget.scrollTop)}
              >
                <Show when={markdown()?.failure}>{(failure) => <div role="alert">{failure()}</div>}</Show>
                <Show when={pull().body}>
                  <article class="markdown-body commit-message pull-body" innerHTML={markdown()?.html ?? ""} onClick={(event) => handleMarkdownClick(event, event.currentTarget, () => undefined)} />
                </Show>
                <div class="cmeta">
                  <div class="mrow">
                    <span class="k">Branches</span>
                    <span class="v">
                      <span class="ref">{pull().source_ref}</span> → <span class="ref">{pull().target_ref}</span>
                    </span>
                  </div>
                  <div class="mrow">
                    <span class="k">Author</span>
                    <span class="v">{pull().author}</span>
                  </div>
                  <When label="Created" timestamp={pull().created_at} now={now()} />
                  <When label="Updated" timestamp={pull().updated_at} now={now()} />
                  <div class="mrow">
                    <span class="k">Mergeable</span>
                    <span class="v" title={merge().detail}>
                      <span classList={{ "pull-merge-attention": merge().tone === "attention" }}>{merge().label}</span>
                    </span>
                  </div>
                  <div class="mrow">
                    <span class="k">Address</span>
                    <span class="v pull-url">{pull().web_url}</span>
                  </div>
                </div>
                <section aria-label="Files">
                  <div class="lhead">
                    <span class="lhead-title">
                      <Icon name="diff" />
                      Files · {countOf(detail().files.length, filesPaging())}
                    </span>
                    <span class="delta" aria-label={`${totals().additions} added, ${totals().deletions} removed`}>
                      <span class="plus">+{totals().additions}</span> <span class="minus">−{totals().deletions}</span>
                    </span>
                  </div>
                  <Show when={partialFilesNote(detail().files.length, filesPaging())}>{(note) => <p class="field-note note-line" role="status">{note()}</p>}</Show>
                  <Show when={detail().files.length > 0} fallback={<div class="empty">The platform reported no file changes</div>}>
                    <ul class="flist" aria-label="Changed files">
                      <For each={detail().files}>
                        {(file) => (
                          <li class="frow" aria-label={`${fileWord(file.status)} ${file.filename}`} title={file.filename}>
                            <span class={`badge ${fileBadgeClass(file.status)}`} role="img" aria-label={fileWord(file.status)} title={fileWord(file.status)}>
                              <Icon name={statusIcon[fileStatus(file.status)]} />
                            </span>
                            <span class="path">
                              <bdi dir="ltr">
                                <span class="dir">{splitPath(file.filename).directory}</span>
                                <span class="file">{splitPath(file.filename).name}</span>
                              </bdi>
                            </span>
                            <Delta file={file} />
                          </li>
                        )}
                      </For>
                    </ul>
                  </Show>
                </section>
              </div>
              <div class="activity note-line">Files and counts are as the platform reports them.</div>
            </>
          );
        }}
      </Show>
    </aside>
  );
}
