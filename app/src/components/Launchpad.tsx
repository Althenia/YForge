import { createEffect, createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { relativeAge } from "../format";
import type { JiraConnection } from "../ipc/bindings/JiraConnection";
import type { LaunchpadPull } from "../ipc/bindings/LaunchpadPull";
import type { Wip } from "../ipc/bindings/Wip";
import { client } from "../ipc/client";
import { useApp } from "../state/app";
import { failureNotice } from "../state/errorNotice";
import { useNow } from "../state/clock";
import { requestConnectKind, requestPullInspector } from "../state/connectRequest";
import { createIssueChips } from "../state/jiraIssues";
import { issueRowLabel, pullText, statusTone } from "../state/jiraModel";
import { createLaunchpad } from "../state/launchpad";
import {
  ALL_SOURCES,
  countText,
  groupPulls,
  issueSourceLines,
  LAUNCHPAD_TABS,
  MISSING_PULL_SERVICES,
  pullBadge,
  pullRowLabel,
  pullSourceLines,
  sourceChoices,
  sourceName,
  visibleIssues,
  visiblePulls,
  visibleWips,
  wipSourceLine,
  wipSummary,
  type LaunchpadTab,
  type SourceLine,
} from "../state/launchpadModel";
import { countOf } from "../state/listCount";
import { epochSeconds } from "../state/platformModel";
import { Icon } from "./Icon";
import { IssueChips } from "./IssueChip";
import { Select } from "./Select";
import { RepositoriesTab } from "./RepositoriesTab";
import { ScanFolderDialog } from "./ScanFolderDialog";
import { tip } from "./Tooltip";
import { createRepositories } from "../state/repositories";

function jiraAuthLabel(method: JiraConnection["auth_method"]): string {
  switch (method) {
    case "mcp_oauth":
    case "oauth_cloud":
    case "oauth":
      return "Atlassian OAuth";
    case "oauth_dc":
      return "OAuth 2.0";
    case "pat":
      return "PAT";
    case "api_token":
      return "API token";
  }
}

function SourceLines(props: { lines: readonly SourceLine[] }) {
  return (
    <div class="lp-sources" role="status" aria-busy={props.lines.some((line) => line.state === "loading")}>
      <For each={props.lines}>
        {(line) => (
          <div class="status-line" classList={{ failed: line.state === "failed" }}>
            <Icon name={line.state === "loading" ? "sync" : line.state === "failed" ? "warning" : "check"} size={14} />
            {line.text}
          </div>
        )}
      </For>
    </div>
  );
}

type LaunchpadViewContext = { tab: LaunchpadTab; query: string; source: string };
const launchpadContext = new WeakMap<object, LaunchpadViewContext>();

export function Launchpad() {
  const app = useApp();
  const saved = launchpadContext.get(app.profileScope());
  const launchpad = createLaunchpad();
  const repos = createRepositories();
  const [scanning, setScanning] = createSignal(false);
  const [tab, setTab] = createSignal<LaunchpadTab>(saved?.tab ?? "repos");
  const [query, setQuery] = createSignal(saved?.query ?? "");
  const [source, setSource] = createSignal(saved?.source ?? ALL_SOURCES);
  const now = useNow();

  createEffect(() => {
    launchpadContext.set(app.profileScope(), { tab: tab(), query: query(), source: source() });
  });

  const pulls = createMemo(() => visiblePulls(launchpad.pullSources(), query(), source()));
  const enabledJiraConnections = () => launchpad.jira.connections().filter((connection) => connection.enabled !== false);
  const disabledJiraConnections = () => launchpad.jira.connections().filter((connection) => connection.enabled === false);
  const enabledIssueSources = () => launchpad.jira.sources().filter((entry) => entry.connection.enabled !== false);
  const issues = createMemo(() => visibleIssues(enabledIssueSources(), query(), source()));
  const wips = createMemo(() => visibleWips(launchpad.wips(), query()));
  const chips = createIssueChips(() => pulls().map((row) => pullText(row.pull)));
  const allPulls = createMemo(() => launchpad.pullSources().flatMap((entry) => entry.pulls));
  const pullTotal = () => launchpad.pullSources().reduce((sum, entry) => sum + countOf(entry.pulls.length, entry), 0);
  const counts = (): Record<LaunchpadTab, string> => ({
    repos: countText(repos.repos().length, repos.loading()),
    pulls: countText(pullTotal(), launchpad.pullSources().some((entry) => entry.loading)),
    issues: countText(launchpad.jira.total(), launchpad.jira.loading()),
    wips: countText(launchpad.wips().length, launchpad.wipsLoading()),
  });
  const choices = () => sourceChoices(tab(), launchpad.platformConnections(), enabledJiraConnections());
  const failedPullSources = () => launchpad.pullSources().filter((entry) => entry.failure !== undefined);
  const failedIssueSources = () => enabledIssueSources().filter((entry) => entry.failure !== undefined);
  const syncErrorSites = () =>
    enabledJiraConnections().filter(
      (connection) =>
        connection.sync_error != null &&
        connection.sync_error !== "" &&
        !failedIssueSources().some((entry) => entry.connection.id === connection.id),
    );

  const choose = (next: LaunchpadTab) => {
    setTab(next);
    setSource(ALL_SOURCES);
  };

  const [dropping, setDropping] = createSignal(false);
  onMount(() => {
    const unlisten = client.onFolderDrop((paths) => {
      setDropping(false);
      const first = paths[0];
      if (first !== undefined) void app.openRepository(first);
    });
    onCleanup(() => void unlisten.then((stop) => stop()));
  });
  const openFolder = async () => {
    const picked = await client.pickFolder("Open a repository");
    if (picked !== undefined) await app.openRepository(picked);
  };

  const browse = async (url: string) => {
    try {
      await client.openUrl(url);
    } catch (failure) {
      app.setNotice(failureNotice(failure, "Open link"));
    }
  };

  async function openPull(row: LaunchpadPull): Promise<void> {
    if (row.local_path === null) {
      browse(row.pull.web_url);
      return;
    }
    if (await app.openRepository(row.local_path)) requestPullInspector({ path: row.local_path, number: row.pull.number });
  }

  const connect = (kind: Parameters<typeof requestConnectKind>[0]) => {
    requestConnectKind(kind);
    app.addPlatformConnection();
  };

  const PullRow = (row: { pull: LaunchpadPull }) => {
    const badge = () => pullBadge(row.pull);
    return (
      <div class="lp-row">
        <button type="button" class="lp-open" aria-label={pullRowLabel(row.pull)} onClick={() => void openPull(row.pull)}>
          <Icon name="pullrequest" />
          <span class="lp-text">
            <span class="title">
              #{row.pull.pull.number} {row.pull.pull.title}
            </span>
            <span class="meta">
              <span>
                {row.pull.repo.owner}/{row.pull.repo.repo}
              </span>
              <span class="mono">
                {row.pull.pull.source_ref} → {row.pull.pull.target_ref}
              </span>
              <span>
                by {row.pull.pull.author} · {relativeAge(epochSeconds(row.pull.pull.updated_at), now())} ago
              </span>
              <Show when={row.pull.local_path === null}>
                <span>not cloned here</span>
              </Show>
            </span>
          </span>
        </button>
        <IssueChips keys={chips.keysFor(pullText(row.pull.pull))} lookup={chips.lookup} />
        <span class="chip" classList={{ "chip-attention": badge().tone === "attention", "chip-success": badge().tone === "ok" }}>
          <Show when={badge().icon}>{(icon) => <Icon name={icon()} size={14} />}</Show>
          {badge().label}
        </span>
        <button type="button" class="icon-btn dense" {...tip("Open in browser", undefined, `Open #${row.pull.pull.number} in browser`)} onClick={() => browse(row.pull.pull.web_url)}>
          <Icon name="open" size={14} />
        </button>
      </div>
    );
  };

  const WipRow = (row: { wip: Wip }) => (
    <div class="lp-row">
      <button type="button" class="lp-open" aria-label={`Open ${row.wip.name}, ${wipSummary(row.wip)}`} onClick={() => void app.openRepository(row.wip.path)}>
        <Icon name="folder" />
        <span class="lp-text">
          <span class="title">{row.wip.name}</span>
          <span class="meta">
            <Show when={row.wip.branch}>{(branch) => <span class="mono">{branch()}</span>}</Show>
            <span>{wipSummary(row.wip)}</span>
            <span class="path-line" title={row.wip.path}>
              {row.wip.path}
            </span>
          </span>
        </span>
      </button>
    </div>
  );

  return (
    <main class="launchpad" classList={{ dropping: dropping() }} aria-label="Launchpad" onDragEnter={() => setDropping(true)} onDragLeave={() => setDropping(false)}>
      <div class="lp">
        <div class="lp-head">
          <Icon name="launchpad" size={20} />
          <h1>Launchpad</h1>
          <span class="spacer" />
          <button type="button" class="btn primary" onClick={() => void openFolder()}>
            <Icon name="folder" />
            Open…
          </button>
          <button type="button" class="btn" onClick={() => app.setEntryDialog("clone")}>
            <Icon name="remote" />
            Clone…
          </button>
          <button type="button" class="btn" onClick={() => app.setEntryDialog("create")}>
            <Icon name="plus" />
            Create…
          </button>
          <button
            type="button"
            class="icon-btn"
            aria-busy={launchpad.loading()}
            {...tip("Refresh")}
            onClick={() => {
              launchpad.refresh();
              repos.refresh();
            }}
          >
            <Icon name="sync" />
          </button>
        </div>
        <Show when={launchpad.loading() || repos.loading()}>
          <div class="connected-pending-bar" aria-hidden="true" />
        </Show>
        <div
          class="lp-tabs"
          role="tablist"
          aria-label="Launchpad lists"
          onKeyDown={(event) => {
            const index = LAUNCHPAD_TABS.findIndex((entry) => entry.id === tab());
            if (index < 0) return;
            let next: number | undefined;
            if (event.key === "ArrowRight") next = (index + 1) % LAUNCHPAD_TABS.length;
            else if (event.key === "ArrowLeft") next = (index - 1 + LAUNCHPAD_TABS.length) % LAUNCHPAD_TABS.length;
            else if (event.key === "Home") next = 0;
            else if (event.key === "End") next = LAUNCHPAD_TABS.length - 1;
            if (next === undefined) return;
            event.preventDefault();
            const target = LAUNCHPAD_TABS[next];
            if (target === undefined) return;
            choose(target.id);
            const buttons = event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]');
            buttons[next]?.focus();
          }}
        >
          <For each={LAUNCHPAD_TABS}>
            {(entry) => (
              <button
                type="button"
                role="tab"
                aria-selected={tab() === entry.id}
                tabIndex={tab() === entry.id ? 0 : -1}
                classList={{ on: tab() === entry.id }}
                onClick={() => choose(entry.id)}
              >
                {entry.label} <b class="count">{counts()[entry.id]}</b>
              </button>
            )}
          </For>
        </div>
        <Show when={tab() === "repos"}>
          <RepositoriesTab repos={repos} onAddFolder={() => setScanning(true)} />
        </Show>
        <Show when={tab() !== "repos"}>
          <div class="lp-tools">
            <label class="input">
              <Icon name="search" />
              <input
                type="text"
                aria-label="Search Launchpad"
                placeholder="Search title, number, key, or repository"
                spellcheck={false}
                value={query()}
                onInput={(event) => setQuery(event.currentTarget.value)}
                onKeyDown={(event) => {
                  if (event.key === "Escape" && query() !== "") {
                    event.preventDefault();
                    setQuery("");
                  }
                }}
              />
            </label>
            <Show when={tab() !== "wips"}>
              <Select label="Source" value={source()} options={choices()} onChange={setSource} />
            </Show>
          </div>
        </Show>

        <Show when={tab() === "pulls"}>
          <Show
            when={launchpad.platformConnections().length > 0 || launchpad.platformPending()}
            fallback={
              <div class="lp-connect">
                <h2>No pull request service is connected</h2>
                <p class="setting-note">Pull requests appear here when YForge can read them from GitHub, GitLab, or Bitbucket, including self-managed servers. Each connection keeps its token in the YForge database (unencrypted).</p>
                <div class="hrow">
                  <For each={MISSING_PULL_SERVICES}>
                    {(service) => (
                      <button type="button" class="btn" onClick={() => connect(service.kind)}>
                        <Icon name="plug" />
                        {service.label}
                      </button>
                    )}
                  </For>
                </div>
                <p class="field-note">My issues needs a Jira site (Settings → Jira). WIPs needs no connection.</p>
              </div>
            }
          >
            <SourceLines lines={pullSourceLines(launchpad.pullSources(), now())} />
            <Show when={failedPullSources().length > 0}>
              <div class="alert" role="alert">
                <For each={failedPullSources()}>
                  {(entry) => (
                    <p>
                      <strong>{sourceName(entry.connection)} could not be read</strong> {entry.failure?.message}
                    </p>
                  )}
                </For>
                <p class="field-note">The list shows the pull requests from the sources that answered; nothing was changed.</p>
                <div class="acts">
                  <button type="button" class="btn sm" onClick={launchpad.retryPulls}>
                    Retry
                  </button>
                  <Show when={failedPullSources().some((entry) => entry.failure?.action !== undefined)}>
                    <button type="button" class="btn sm" onClick={() => app.openSettings("platforms")}>
                      Edit connection
                    </button>
                  </Show>
                </div>
              </div>
            </Show>
            <For each={groupPulls(pulls())}>
              {(group) => (
                <div class="lp-group" role="group" aria-label={group.heading}>
                  <span class="sub">{group.heading}</span>
                  <For each={group.pulls}>{(row) => <PullRow pull={row} />}</For>
                </div>
              )}
            </For>
            <Show when={launchpad.pullSources().every((entry) => !entry.loading) && pulls().length === 0}>
              <p class="lp-empty" role="status">
                {allPulls().length === 0 ? "No open pull requests are authored by you or waiting for your review." : "No pull request matches the search."}
              </p>
            </Show>
          </Show>
        </Show>

        <Show when={tab() === "issues"}>
          <Show
            when={launchpad.jira.connections().length > 0 || launchpad.jira.loading()}
            fallback={
              <div class="lp-connect">
                <h2>No Jira site is connected</h2>
                <p class="setting-note">Issues assigned to you that are not done appear here. The token stays in the YForge database (unencrypted) and YForge only reads from Jira.</p>
                <div class="hrow">
                  <button type="button" class="btn" onClick={() => app.openSettings("jira")}>
                    <Icon name="plug" />
                    Connect Jira
                  </button>
                </div>
              </div>
            }
          >
            <SourceLines lines={issueSourceLines(enabledIssueSources(), now())} />
            <Show when={enabledJiraConnections().length > 0}>
              <p class="field-note">
                {enabledJiraConnections()
                  .map((connection) => {
                    const synced = connection.last_synced_at != null && connection.last_synced_at > 0 ? ` · synced ${relativeAge(connection.last_synced_at, now())} ago` : "";
                    return `${connection.host} (${jiraAuthLabel(connection.auth_method)}${synced})`;
                  })
                  .join(" · ")}
              </p>
            </Show>
            <Show when={disabledJiraConnections().length > 0}>
              <div class="hrow">
                <p class="field-note" role="status">
                  {disabledJiraConnections().length === 1
                    ? `${disabledJiraConnections()[0]!.host} is disabled in Settings → Jira.`
                    : `${disabledJiraConnections().length} Jira sites are disabled in Settings → Jira.`}
                </p>
                <Show when={enabledJiraConnections().length === 0}>
                  <button type="button" class="btn sm" onClick={() => app.openSettings("jira")}>
                    Open Jira settings
                  </button>
                </Show>
              </div>
            </Show>
            <Show when={failedIssueSources().length > 0}>
              <div class="alert" role="alert">
                <For each={failedIssueSources()}>
                  {(entry) => (
                    <p>
                      <strong>{entry.connection.host} could not be read</strong> {entry.failure?.message}
                    </p>
                  )}
                </For>
                <div class="acts">
                  <button type="button" class="btn sm" onClick={launchpad.jira.refresh}>
                    Retry
                  </button>
                  <button type="button" class="btn sm" onClick={() => app.openSettings("jira")}>
                    Edit connection
                  </button>
                </div>
              </div>
            </Show>
            <Show when={syncErrorSites().length > 0}>
              <div class="alert" role="alert">
                <For each={syncErrorSites()}>
                  {(connection) => (
                    <p>
                      <strong>{connection.host} sync error</strong> {connection.sync_error}
                    </p>
                  )}
                </For>
                <div class="acts">
                  <button type="button" class="btn sm" onClick={launchpad.jira.refresh}>
                    Retry
                  </button>
                  <button type="button" class="btn sm" onClick={() => app.openSettings("jira")}>
                    Edit connection
                  </button>
                </div>
              </div>
            </Show>
            <div class="lp-group">
              <For each={issues()}>
                {(issue) => (
                  <div class="lp-row">
                    <button type="button" class="lp-open" aria-label={issueRowLabel(issue)} onClick={() => browse(issue.web_url)}>
                      <Icon name="issue" />
                      <span class="lp-text">
                        <span class="title">
                          <span class="mono">{issue.key}</span> {issue.summary}
                        </span>
                        <span class="meta">
                          <span>{issue.issue_type}</span>
                          <span>{issue.project}</span>
                        </span>
                      </span>
                    </button>
                    <span class="chip" classList={{ "chip-info": statusTone(issue.status_category) === "info", "chip-success": statusTone(issue.status_category) === "ok" }}>
                      {issue.status}
                    </span>
                    <button type="button" class="icon-btn dense" {...tip("Open in browser", undefined, `Open ${issue.key} in browser`)} onClick={() => browse(issue.web_url)}>
                      <Icon name="open" size={14} />
                    </button>
                  </div>
                )}
              </For>
            </div>
            <Show when={!launchpad.jira.loading() && issues().length === 0 && failedIssueSources().length === 0 && enabledJiraConnections().length > 0}>
              <p class="lp-empty" role="status">
                {launchpad.jira.issues().length === 0 ? "No open issues assigned to you" : "No issue matches the search."}
              </p>
            </Show>
          </Show>
        </Show>

        <Show when={tab() === "wips"}>
          <SourceLines lines={[wipSourceLine({ count: launchpad.wips().length, loading: launchpad.wipsLoading(), failure: launchpad.wipsFailure(), updatedAt: launchpad.wipsUpdatedAt() }, now())]} />
          <Show when={launchpad.wipsFailure()}>
            {(failure) => (
              <div class="alert" role="alert">
                <strong>Recent repositories could not be read</strong>
                <p>{failure().message}</p>
                <div class="acts">
                  <button type="button" class="btn sm" onClick={launchpad.refresh}>
                    Retry
                  </button>
                </div>
              </div>
            )}
          </Show>
          <Show when={launchpad.wipsLoading() && launchpad.wips().length === 0}>
            <p class="lp-empty" role="status" aria-busy="true">
              Reading recent repositories …
            </p>
          </Show>
          <div class="lp-group">
            <For each={wips()}>{(wip) => <WipRow wip={wip} />}</For>
          </div>
          <Show when={!launchpad.wipsLoading() && wips().length === 0 && launchpad.wipsFailure() === undefined}>
            <p class="lp-empty" role="status">
              {launchpad.wips().length === 0 ? "No recent repository has uncommitted changes or unpushed commits." : "No repository matches the search."}
            </p>
          </Show>
        </Show>
        <p class="field-note">The Launchpad only reads. It never changes a pull request, an issue, or a repository; Add folder, Remove from list, and Stop scanning change only this list.</p>
        <Show when={scanning()}>
          <ScanFolderDialog onClose={() => setScanning(false)} onAdded={repos.added} />
        </Show>
      </div>
    </main>
  );
}
