import { useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, on, Show } from "solid-js";
import type { JiraBoard as JiraBoardModel } from "../ipc/bindings/JiraBoard";
import type { JiraConnection } from "../ipc/bindings/JiraConnection";
import type { JiraIssue } from "../ipc/bindings/JiraIssue";
import type { JiraIssueDetail } from "../ipc/bindings/JiraIssueDetail";
import type { JiraOutboxItem } from "../ipc/bindings/JiraOutboxItem";
import type { JiraTransition } from "../ipc/bindings/JiraTransition";
import type { PullRequest } from "../ipc/bindings/PullRequest";
import { client } from "../ipc/client";
import { useNow } from "../state/clock";
import {
  detailToIssue,
  groupBoardIssues,
  linkedBranchesForIssue,
  linkedPullsForIssue,
  statusTone,
  syncAgeText,
  type BoardColumnGroup,
} from "../state/jiraModel";
import {
  jiraBoardSnapshotOptions,
  jiraBoardsOptions,
  jiraRepoBindingOptions,
} from "../state/jiraQueries";
import { platformFailure } from "../state/platformModel";
import { useQuery } from "../state/query";
import { jiraKeys } from "../state/queryKeys";
import { Icon } from "./Icon";
import { Select, type SelectOption } from "./Select";

export type JiraBoardProps = {
  scope?: object;
  repoPath: string;
  connections: readonly JiraConnection[];
  branches: readonly string[];
  remoteBranches?: readonly string[];
  currentBranch?: string;
  pulls: readonly PullRequest[];
  selectedIssueKey?: string;
  onSelectIssue: (key: string, connectionId: string) => void;
  onCreateBranch: (issue: JiraIssue) => void;
  onCheckoutBranch: (branch: string) => void;
  onCheckoutRemoteBranch?: (branch: string) => void;
  onSelectPull: (number: number) => void;
  onOpenInBrowser: (issue: Pick<JiraIssue, "web_url">) => void;
  onOpenSettings: () => void;
  onClose: () => void;
};

const SPRINT_ACTIVE = "active";
const SPRINT_BACKLOG = "backlog";

function findMatchingTransition(
  transitions: readonly JiraTransition[],
  targetColumn: BoardColumnGroup,
): JiraTransition | undefined {
  if (targetColumn.statusIds.length > 0) {
    const byId = transitions.find((transition) => targetColumn.statusIds.includes(transition.to_status_id));
    if (byId !== undefined) return byId;
  }
  const lowered = targetColumn.name.toLowerCase();
  const byName = transitions.find((transition) => transition.to_status_name.toLowerCase() === lowered);
  if (byName !== undefined) return byName;
  if (lowered.includes("done") || lowered.includes("closed")) {
    return transitions.find((transition) => transition.to_status_category === "done");
  }
  if (lowered.includes("progress") || lowered.includes("review")) {
    return transitions.find((transition) => transition.to_status_category === "in_progress");
  }
  if (lowered.includes("to do") || lowered.includes("todo") || lowered.includes("open") || lowered.includes("backlog")) {
    return transitions.find((transition) => transition.to_status_category === "todo");
  }
  return undefined;
}

type JiraBoardContext = {
  userConnectionId: string | undefined;
  userBoardId: number | undefined;
  sprintChoice: string | undefined;
  assignedToMe: boolean;
  linkedToRepo: boolean;
  query: string;
};

const jiraBoardContext = new WeakMap<object, Map<string, JiraBoardContext>>();

function readBoardContext(clientKey: object, repoPath: string): JiraBoardContext | undefined {
  return jiraBoardContext.get(clientKey)?.get(repoPath);
}

function writeBoardContext(clientKey: object, repoPath: string, value: JiraBoardContext): void {
  let byRepo = jiraBoardContext.get(clientKey);
  if (byRepo === undefined) {
    byRepo = new Map();
    jiraBoardContext.set(clientKey, byRepo);
  }
  byRepo.set(repoPath, value);
}

export function JiraBoard(props: JiraBoardProps) {
  const queryClient = useQueryClient();
  const now = useNow();
  const saved = readBoardContext(props.scope ?? queryClient, props.repoPath);

  const [userConnectionId, setUserConnectionId] = createSignal<string | undefined>(saved?.userConnectionId);
  const [userBoardId, setUserBoardId] = createSignal<number | undefined>(saved?.userBoardId);
  const [sprintChoice, setSprintChoice] = createSignal<string | undefined>(saved?.sprintChoice);
  const [assignedToMe, setAssignedToMe] = createSignal(saved?.assignedToMe ?? false);
  const [linkedToRepo, setLinkedToRepo] = createSignal(saved?.linkedToRepo ?? false);
  const [query, setQuery] = createSignal(saved?.query ?? "");
  const [syncing, setSyncing] = createSignal(false);
  const [outboxBusy, setOutboxBusy] = createSignal(false);
  const [movingKey, setMovingKey] = createSignal<string | undefined>();
  const [draggingKey, setDraggingKey] = createSignal<string | undefined>();
  const [dragOverColumn, setDragOverColumn] = createSignal<string | undefined>();
  const [boardError, setBoardError] = createSignal<string | undefined>();
  const [searchingJira, setSearchingJira] = createSignal(false);
  const [searchResults, setSearchResults] = createSignal<JiraIssue[] | undefined>();
  const allBranches = createMemo(() => [...props.branches, ...(props.remoteBranches ?? [])]);
  const remoteBranchSet = createMemo(() => new Set(props.remoteBranches ?? []));

  createEffect(() => {
    writeBoardContext(props.scope ?? queryClient, props.repoPath, {
      userConnectionId: userConnectionId(),
      userBoardId: userBoardId(),
      sprintChoice: sprintChoice(),
      assignedToMe: assignedToMe(),
      linkedToRepo: linkedToRepo(),
      query: query(),
    });
  });

  const enabledConnections = createMemo(() => props.connections.filter((connection) => connection.enabled !== false));

  const bindingQuery = useQuery(() => jiraRepoBindingOptions(props.repoPath, enabledConnections().length > 0));

  const selectedConnectionId = createMemo(() => {
    const list = enabledConnections();
    if (list.length === 0) return "";
    const explicit = userConnectionId();
    if (explicit !== undefined && list.some((connection) => connection.id === explicit)) return explicit;
    const bound = bindingQuery.data?.connection_id;
    if (bound !== undefined && list.some((connection) => connection.id === bound)) return bound;
    return list[0]!.id;
  });

  const selectedConnection = createMemo(() => enabledConnections().find((connection) => connection.id === selectedConnectionId()));

  const boundProjectKey = createMemo(() => {
    const binding = bindingQuery.data;
    if (binding === null || binding === undefined || binding.connection_id !== selectedConnectionId()) return null;
    return binding.project_keys[0] ?? null;
  });

  const boardsQuery = useQuery(() => jiraBoardsOptions(selectedConnectionId(), boundProjectKey(), selectedConnectionId() !== "" && !bindingQuery.isPending));

  const effectiveBoardId = createMemo<number | null>(() => {
    const explicit = userBoardId();
    if (explicit !== undefined) return explicit;
    const binding = bindingQuery.data;
    if (binding !== null && binding !== undefined && binding.connection_id === selectedConnectionId() && binding.default_board_id !== null) {
      return binding.default_board_id;
    }
    const fetched = boardsQuery.data ?? [];
    return fetched[0]?.board_id ?? null;
  });

  const requestedSprintId = createMemo<number | null>(() => {
    const choice = sprintChoice();
    if (choice === undefined || choice === SPRINT_ACTIVE || choice === SPRINT_BACKLOG) return null;
    const parsed = Number(choice);
    return Number.isFinite(parsed) ? parsed : null;
  });

  const snapshotQuery = useQuery(() =>
    jiraBoardSnapshotOptions(selectedConnectionId(), effectiveBoardId(), requestedSprintId(), selectedConnectionId() !== "" && !bindingQuery.isPending && !boardsQuery.isPending),
  );

  createEffect(
    on(
      () => selectedConnectionId(),
      () => {
        setBoardError(undefined);
      },
      { defer: true },
    ),
  );

  const boardsList = createMemo<readonly JiraBoardModel[]>(() => {
    const fromBoards = boardsQuery.data ?? [];
    if (fromBoards.length > 0) return fromBoards;
    return snapshotQuery.data?.boards ?? [];
  });

  const activeBoard = createMemo<JiraBoardModel | null>(() => {
    if (snapshotQuery.data?.selected_board) return snapshotQuery.data.selected_board;
    const id = effectiveBoardId();
    return boardsList().find((board) => board.board_id === id) ?? boardsList()[0] ?? null;
  });

  const sprints = createMemo(() => snapshotQuery.data?.sprints ?? []);
  const activeSprint = createMemo(() => sprints().find((sprint) => sprint.state === "active"));
  const isScrumBoard = createMemo(() => activeBoard()?.board_type === "scrum" || sprints().length > 0);

  const siteOptions = createMemo<SelectOption[]>(() =>
    enabledConnections().map((connection) => ({
      value: connection.id,
      label: connection.host,
      hint: connection.display_name,
    })),
  );

  const boardOptions = createMemo<SelectOption[]>(() =>
    boardsList().map((board) => ({
      value: String(board.board_id),
      label: board.name,
      hint: board.board_type,
    })),
  );

  const selectedBoardValue = createMemo(() => {
    const board = activeBoard();
    if (board !== null) return String(board.board_id);
    const id = effectiveBoardId();
    return id === null ? "" : String(id);
  });

  const sprintOptions = createMemo<SelectOption[]>(() => {
    const options: SelectOption[] = [
      {
        value: SPRINT_ACTIVE,
        label: "Active sprint",
        ...(activeSprint() !== undefined ? { hint: activeSprint()!.name } : {}),
      },
      { value: SPRINT_BACKLOG, label: "Backlog" },
    ];
    for (const sprint of sprints()) {
      options.push({
        value: String(sprint.sprint_id),
        label: sprint.name,
        hint: sprint.state,
      });
    }
    return options;
  });

  const currentSprintValue = createMemo(() => {
    const choice = sprintChoice();
    if (choice !== undefined) return choice;
    const snapSprintId = snapshotQuery.data?.selected_sprint_id;
    if (snapSprintId !== null && snapSprintId !== undefined) return String(snapSprintId);
    return SPRINT_ACTIVE;
  });

  const columns = createMemo<BoardColumnGroup[]>(() => {
    const snapshot = snapshotQuery.data;
    if (snapshot === undefined) return [];
    return groupBoardIssues(snapshot, {
      query: query(),
      assignedToMe: assignedToMe(),
      linkedToRepo: linkedToRepo(),
      backlogOnly: sprintChoice() === SPRINT_BACKLOG,
      currentUserName: selectedConnection()?.display_name,
      currentAccountId: selectedConnection()?.account_id,
      branches: allBranches(),
      pulls: props.pulls,
    });
  });

  const outboxItems = createMemo<readonly JiraOutboxItem[]>(() => snapshotQuery.data?.pending_outbox ?? []);
  const pendingOutboxCount = createMemo(() => outboxItems().filter((item) => item.status === "pending" || item.status === "in_flight").length);
  const failedOutboxItems = createMemo(() => outboxItems().filter((item) => item.status === "failed" || item.status === "dead_letter"));
  const failedOutboxCount = createMemo(() => failedOutboxItems().length);
  const firstOutboxError = createMemo(() => failedOutboxItems().find((item) => item.last_error)?.last_error ?? snapshotQuery.data?.sync_state?.last_error ?? null);

  const lastSyncedAt = createMemo(() => snapshotQuery.data?.sync_state?.last_synced_at ?? selectedConnection()?.last_synced_at ?? null);

  const handleSiteChange = (connectionId: string) => {
    setUserConnectionId(connectionId);
    setUserBoardId(undefined);
    setSprintChoice(undefined);
    setBoardError(undefined);
  };

  const handleBoardChange = (value: string) => {
    const parsed = Number(value);
    if (!Number.isFinite(parsed)) return;
    setUserBoardId(parsed);
    setSprintChoice(undefined);
    setBoardError(undefined);
  };

  const handleSprintChange = (value: string) => {
    setSprintChoice(value);
    setBoardError(undefined);
  };

  const handleSync = () => {
    const connId = selectedConnectionId();
    if (connId === "" || syncing()) return;
    setSyncing(true);
    setBoardError(undefined);
    const boardId = activeBoard()?.board_id ?? effectiveBoardId();
    const sprintId =
      sprintChoice() === SPRINT_ACTIVE
        ? (activeSprint()?.sprint_id ?? snapshotQuery.data?.selected_sprint_id ?? null)
        : requestedSprintId();
    void client
      .jiraBoardSync(connId, boardId, sprintId, false)
      .then((snapshot) => {
        queryClient.setQueryData(jiraKeys.boardSnapshot(connId, effectiveBoardId(), requestedSprintId()), snapshot);
        void queryClient.invalidateQueries({ queryKey: jiraKeys.all });
      })
      .catch((error) => {
        setBoardError(platformFailure(error).message);
      })
      .finally(() => {
        setSyncing(false);
      });
  };

  const handleFlushOutbox = () => {
    const connId = selectedConnectionId();
    if (connId === "" || outboxBusy()) return;
    setOutboxBusy(true);
    setBoardError(undefined);
    void client
      .jiraOutboxFlush(connId)
      .then(() => {
        void queryClient.invalidateQueries({ queryKey: jiraKeys.all });
      })
      .catch((error) => {
        setBoardError(platformFailure(error).message);
      })
      .finally(() => {
        setOutboxBusy(false);
      });
  };

  const handleRetryFailedOutbox = () => {
    const connId = selectedConnectionId();
    const failed = failedOutboxItems();
    if (connId === "" || failed.length === 0 || outboxBusy()) return;
    setOutboxBusy(true);
    setBoardError(undefined);
    void Promise.all(failed.map((item) => client.jiraOutboxRetry(connId, item.id)))
      .then(() => {
        void queryClient.invalidateQueries({ queryKey: jiraKeys.all });
      })
      .catch((error) => {
        setBoardError(platformFailure(error).message);
      })
      .finally(() => {
        setOutboxBusy(false);
      });
  };

  const moveIssueToColumn = async (issue: JiraIssueDetail, targetColumn: BoardColumnGroup) => {
    const connId = selectedConnectionId();
    if (connId === "") return;
    setMovingKey(issue.key);
    setBoardError(undefined);
    try {
      const transitions = await client.jiraIssueTransitions(connId, issue.key);
      const match = findMatchingTransition(transitions, targetColumn);
      if (match === undefined) {
        setBoardError(`Cannot move ${issue.key} to ${targetColumn.name}: no valid Jira transition is available.`);
        return;
      }
      if (match.has_required_fields) {
        setBoardError(`Cannot move ${issue.key} to ${targetColumn.name}: transition "${match.name}" requires fields in Jira.`);
        return;
      }
      await client.jiraIssueTransition(
        connId,
        issue.key,
        match.id,
        match.to_status_id,
        match.to_status_name,
        match.to_status_category,
      );
      void queryClient.invalidateQueries({ queryKey: jiraKeys.all });
    } catch (error) {
      setBoardError(platformFailure(error).message);
    } finally {
      setMovingKey(undefined);
    }
  };

  const handleDropOnColumn = (targetColumn: BoardColumnGroup, droppedKey: string) => {
    setDragOverColumn(undefined);
    setDraggingKey(undefined);
    if (droppedKey === "") return;
    const issue = snapshotQuery.data?.issues.find((entry) => entry.key === droppedKey);
    if (issue === undefined) return;
    if (targetColumn.issues.some((entry) => entry.key === issue.key)) return;
    void moveIssueToColumn(issue, targetColumn);
  };

  const handleSearchJira = () => {
    const connId = selectedConnectionId();
    const needle = query().trim();
    if (connId === "" || needle === "" || searchingJira()) return;
    setSearchingJira(true);
    setBoardError(undefined);
    void client
      .jiraIssuesSearch(connId, needle, null, null, 25)
      .then((res) => {
        setSearchResults(res.issues);
      })
      .catch((error) => {
        setBoardError(platformFailure(error).message);
      })
      .finally(() => {
        setSearchingJira(false);
      });
  };

  const hasActiveFilters = () => query().trim() !== "" || assignedToMe() || linkedToRepo();
  const clearFilters = () => {
    setQuery("");
    setAssignedToMe(false);
    setLinkedToRepo(false);
    setSearchResults(undefined);
  };
  const visibleIssueCount = createMemo(() => columns().reduce((sum, col) => sum + col.issues.length, 0));
  const snapshotFailure = () => (snapshotQuery.error == null ? undefined : platformFailure(snapshotQuery.error).message);

  return (
    <section class="panel jira-board" aria-label="Jira board">
      <Show
        when={enabledConnections().length > 0}
        fallback={
          <div class="jira-board-empty">
            <Icon name="issue" size={32} />
            <h2>No Jira site connected</h2>
            <p class="field-note">Connect a Jira Cloud or Data Center site in Settings to view boards, sprints, and linked branches.</p>
            <div class="jira-board-empty-actions">
              <button type="button" class="btn primary" onClick={props.onOpenSettings}>
                Open Jira settings
              </button>
              <button type="button" class="btn" onClick={props.onClose}>
                Back to graph
              </button>
            </div>
          </div>
        }
      >
        <header class="jira-board-toolbar" role="toolbar" aria-label="Jira board controls">
          <div class="jira-toolbar-group">
            <Select label="Jira site" value={selectedConnectionId()} options={siteOptions()} onChange={handleSiteChange} />
            <Select
              label="Board"
              value={selectedBoardValue()}
              options={boardOptions()}
              placeholder="Select board…"
              disabled={boardsList().length === 0}
              disabledReason={boardsList().length === 0 ? "No boards available for this site" : undefined}
              onChange={handleBoardChange}
            />
            <Show when={isScrumBoard()}>
              <Select label="Sprint" value={currentSprintValue()} options={sprintOptions()} onChange={handleSprintChange} />
            </Show>
          </div>

          <div class="jira-toolbar-group jira-toolbar-filters">
            <label class="input jira-search">
              <Icon name="search" size={14} />
              <input
                type="text"
                aria-label="Filter board issues"
                placeholder="Filter issues…"
                value={query()}
                onInput={(event) => {
                  setQuery(event.currentTarget.value);
                  if (event.currentTarget.value.trim() === "") setSearchResults(undefined);
                }}
                onKeyDown={(event) => {
                  if (event.key === "Escape" && query() !== "") {
                    event.preventDefault();
                    setQuery("");
                    setSearchResults(undefined);
                  } else if (event.key === "Enter" && query().trim() !== "") {
                    event.preventDefault();
                    handleSearchJira();
                  }
                }}
              />
            </label>
            <button
              type="button"
              class="btn sm"
              disabled={searchingJira() || query().trim() === ""}
              aria-busy={searchingJira()}
              onClick={handleSearchJira}
            >
              {searchingJira() ? "Searching…" : "Search Jira"}
            </button>
            <button
              type="button"
              class="btn sm jira-filter-pill"
              classList={{ active: assignedToMe() }}
              aria-pressed={assignedToMe()}
              onClick={() => setAssignedToMe((current) => !current)}
            >
              Assigned to me
            </button>
            <button
              type="button"
              class="btn sm jira-filter-pill"
              classList={{ active: linkedToRepo() }}
              aria-pressed={linkedToRepo()}
              onClick={() => setLinkedToRepo((current) => !current)}
            >
              Linked to repo
            </button>
          </div>

          <div class="jira-toolbar-group jira-toolbar-right">
            <span class="jira-sync-age">{syncAgeText(lastSyncedAt(), now())}</span>
            <button
              type="button"
              class="btn sm"
              aria-busy={syncing()}
              disabled={syncing()}
              onClick={handleSync}
            >
              <Icon name="sync" size={14} />
              {syncing() ? "Syncing…" : "Sync now"}
            </button>
            <button
              type="button"
              class="icon-btn"
              aria-label="Close Jira board"
              title="Close Jira board"
              onClick={props.onClose}
            >
              <Icon name="close" size={16} />
            </button>
          </div>
        </header>

        <Show when={syncing() || snapshotQuery.isFetching || outboxBusy()}>
          <div class="connected-pending-bar" aria-hidden="true" />
        </Show>

        <Show when={pendingOutboxCount() > 0 || failedOutboxCount() > 0 || firstOutboxError() !== null}>
          <div
            class="jira-board-outbox-banner"
            classList={{ "jira-banner-danger": failedOutboxCount() > 0 || firstOutboxError() !== null, "jira-banner-attention": failedOutboxCount() === 0 && firstOutboxError() === null }}
            role={failedOutboxCount() > 0 || firstOutboxError() !== null ? "alert" : "status"}
          >
            <Icon name="warning" size={14} />
            <div class="jira-board-outbox-text">
              <span>
                {[
                  pendingOutboxCount() > 0 ? `${pendingOutboxCount()} pending` : undefined,
                  failedOutboxCount() > 0 ? `${failedOutboxCount()} failed` : undefined,
                ]
                  .filter((part): part is string => part !== undefined)
                  .join(" · ") || "Sync issue"}
              </span>
              <Show when={firstOutboxError()}>{(err) => <span class="jira-outbox-error">{err()}</span>}</Show>
            </div>
            <div class="jira-outbox-actions">
              <Show when={pendingOutboxCount() > 0 || failedOutboxCount() > 0}>
                <button type="button" class="btn sm" disabled={outboxBusy()} onClick={handleFlushOutbox}>
                  Flush queue
                </button>
              </Show>
              <Show when={failedOutboxCount() > 0}>
                <button type="button" class="btn sm" disabled={outboxBusy()} onClick={handleRetryFailedOutbox}>
                  Retry failed
                </button>
              </Show>
            </div>
          </div>
        </Show>

        <Show when={boardError()}>
          {(message) => (
            <div class="jira-board-error jira-banner-danger" role="alert">
              <Icon name="warning" size={14} />
              <span>{message()}</span>
            </div>
          )}
        </Show>

        <Show when={snapshotFailure()}>
          {(message) => (
            <div class="jira-board-error jira-banner-danger" role="alert">
              <Icon name="warning" size={14} />
              <span class="jira-board-outbox-text">{message()}</span>
              <div class="jira-outbox-actions">
                <button type="button" class="btn sm" onClick={() => void snapshotQuery.refetch()}>
                  Retry
                </button>
                <button type="button" class="btn sm" onClick={props.onOpenSettings}>
                  Open Jira settings
                </button>
              </div>
            </div>
          )}
        </Show>

        <Show when={searchResults()}>
          {(results) => (
            <section class="jira-search-results" aria-label="Jira search results">
              <div class="jira-search-results-head">
                <strong>
                  Search results ({results().length})
                </strong>
                <button type="button" class="btn sm" onClick={() => setSearchResults(undefined)}>
                  Clear search
                </button>
              </div>
              <Show when={results().length > 0} fallback={<p class="field-note">No Jira issues matched your search.</p>}>
                <div class="jira-search-results-list">
                  <For each={results()}>
                    {(item) => (
                      <button
                        type="button"
                        class="jira-search-result"
                        data-search-issue-key={item.key}
                        onClick={() => props.onSelectIssue(item.key, item.connection_id || selectedConnectionId())}
                      >
                        <span class="mono">{item.key}</span>
                        <span class="jira-search-result-summary">{item.summary}</span>
                        <span
                          class="chip"
                          classList={{
                            "chip-info": statusTone(item.status_category) === "info",
                            "chip-success": statusTone(item.status_category) === "ok",
                          }}
                        >
                          {item.status}
                        </span>
                      </button>
                    )}
                  </For>
                </div>
              </Show>
            </section>
          )}
        </Show>

        <Show
          when={!snapshotQuery.isPending || snapshotQuery.data !== undefined || snapshotFailure() !== undefined}
          fallback={
            <div class="jira-board-loading" role="status" aria-busy="true">
              Loading board…
            </div>
          }
        >
          <Show
            when={columns().length > 0}
            fallback={
              <Show when={snapshotFailure() === undefined}>
                <div class="jira-board-empty">
                  <p class="field-note">No board columns synced yet. Run Sync now to load this board.</p>
                </div>
              </Show>
            }
          >
            <Show when={hasActiveFilters() && visibleIssueCount() === 0}>
              <div class="jira-filter-empty" role="status">
                <span>No issues match the current filters.</span>
                <button type="button" class="btn sm" onClick={clearFilters}>
                  Clear filters
                </button>
              </div>
            </Show>
            <div class="jira-board-columns">
              <For each={columns()}>
                {(column, colIndex) => (
                  <section
                    class="jira-column"
                    classList={{ "drag-over": dragOverColumn() === column.name }}
                    data-column-name={column.name}
                    aria-label={`${column.name} (${column.issues.length})`}
                    onDragOver={(event) => {
                      event.preventDefault();
                      setDragOverColumn(column.name);
                    }}
                    onDragLeave={() => {
                      if (dragOverColumn() === column.name) setDragOverColumn(undefined);
                    }}
                    onDrop={(event) => {
                      event.preventDefault();
                      const key = event.dataTransfer?.getData("text/plain") || draggingKey() || "";
                      handleDropOnColumn(column, key);
                    }}
                  >
                    <header class="jira-column-head">
                      <h3>{column.name}</h3>
                      <span class="jira-column-count">{column.issues.length}</span>
                    </header>

                    <div class="jira-column-list" role="list">
                      <For each={column.issues}>
                        {(issue) => {
                          const tone = () => statusTone(issue.status_category);
                          const branches = () => linkedBranchesForIssue(issue.key, allBranches());
                          const pulls = () => linkedPullsForIssue(issue.key, props.pulls);
                          const prevColumn = () => (colIndex() > 0 ? columns()[colIndex() - 1] : undefined);
                          const nextColumn = () => (colIndex() < columns().length - 1 ? columns()[colIndex() + 1] : undefined);
                          return (
                            <article
                              class="jira-card"
                              classList={{
                                selected: props.selectedIssueKey === issue.key,
                                dragging: draggingKey() === issue.key,
                                moving: movingKey() === issue.key,
                              }}
                              data-issue-key={issue.key}
                              data-tone={tone()}
                              role="listitem"
                              tabIndex={0}
                              draggable={true}
                              onClick={() => props.onSelectIssue(issue.key, selectedConnectionId())}
                              onDragStart={(event) => {
                                setDraggingKey(issue.key);
                                event.dataTransfer?.setData("text/plain", issue.key);
                              }}
                              onDragEnd={() => {
                                setDraggingKey(undefined);
                                setDragOverColumn(undefined);
                              }}
                              onKeyDown={(event) => {
                                if (event.key === "[") {
                                  const target = prevColumn();
                                  if (target !== undefined) {
                                    event.preventDefault();
                                    void moveIssueToColumn(issue, target);
                                  }
                                } else if (event.key === "]") {
                                  const target = nextColumn();
                                  if (target !== undefined) {
                                    event.preventDefault();
                                    void moveIssueToColumn(issue, target);
                                  }
                                } else if ((event.key === "Enter" || event.key === " ") && event.target === event.currentTarget) {
                                  event.preventDefault();
                                  props.onSelectIssue(issue.key, selectedConnectionId());
                                } else if ((event.key === "ArrowDown" || event.key === "ArrowUp") && event.target === event.currentTarget) {
                                  const columnEl = event.currentTarget.closest(".jira-column-list");
                                  const cards = columnEl ? [...columnEl.querySelectorAll<HTMLElement>(".jira-card")] : [];
                                  const idx = cards.indexOf(event.currentTarget);
                                  const nextCard = cards[idx + (event.key === "ArrowDown" ? 1 : -1)];
                                  if (nextCard !== undefined) {
                                    event.preventDefault();
                                    nextCard.focus();
                                  }
                                } else if ((event.key === "ArrowLeft" || event.key === "ArrowRight") && event.target === event.currentTarget) {
                                  const boardEl = event.currentTarget.closest(".jira-board-columns");
                                  const cols = boardEl ? [...boardEl.querySelectorAll<HTMLElement>(".jira-column")] : [];
                                  const currentCol = event.currentTarget.closest<HTMLElement>(".jira-column");
                                  const colIdx = currentCol ? cols.indexOf(currentCol) : -1;
                                  const targetCol = cols[colIdx + (event.key === "ArrowRight" ? 1 : -1)];
                                  const targetCard = targetCol?.querySelector<HTMLElement>(".jira-card");
                                  if (targetCard !== undefined && targetCard !== null) {
                                    event.preventDefault();
                                    targetCard.focus();
                                  }
                                }
                              }}
                            >
                              <div class="jira-card-top">
                                <span class="mono jira-card-key">{issue.key}</span>
                                <span
                                  class="chip jira-card-status"
                                  classList={{ "chip-info": tone() === "info", "chip-success": tone() === "ok" }}
                                >
                                  {issue.status}
                                </span>
                                <span class="jira-card-type">{issue.issue_type}</span>
                                <Show when={issue.priority}>{(priority) => <span class="jira-priority">{priority()}</span>}</Show>
                              </div>

                              <p class="jira-card-summary">{issue.summary}</p>

                              <div class="jira-card-meta">
                                <span class="field-note">{issue.assignee ?? "Unassigned"}</span>
                              </div>

                              <div class="jira-card-git">
                                <Show
                                  when={branches().length > 0}
                                  fallback={
                                    <button
                                      type="button"
                                      class="btn sm"
                                      onClick={(event) => {
                                        event.stopPropagation();
                                        props.onCreateBranch(detailToIssue(issue));
                                      }}
                                    >
                                      <Icon name="branch" size={14} />
                                      Create branch
                                    </button>
                                  }
                                >
                                  <For each={branches()}>
                                    {(branch) => (
                                      <div class="jira-card-branch">
                                        <span class="jira-git-ref">
                                          <Icon name="branch" size={14} />
                                          <span class="mono">{branch}</span>
                                        </span>
                                        <Show
                                          when={branch === props.currentBranch}
                                          fallback={
                                            <button
                                              type="button"
                                              class="btn sm"
                                              onClick={(event) => {
                                                event.stopPropagation();
                                                if (remoteBranchSet().has(branch) && props.onCheckoutRemoteBranch) {
                                                  props.onCheckoutRemoteBranch(branch);
                                                } else {
                                                  props.onCheckoutBranch(branch);
                                                }
                                              }}
                                            >
                                              Checkout
                                            </button>
                                          }
                                        >
                                          <span class="jira-current-tag">Current</span>
                                        </Show>
                                      </div>
                                    )}
                                  </For>
                                </Show>

                                <For each={pulls()}>
                                  {(pull) => (
                                    <button
                                      type="button"
                                      class="chip jira-pr-pill"
                                      onClick={(event) => {
                                        event.stopPropagation();
                                        props.onSelectPull(pull.number);
                                      }}
                                    >
                                      <Icon name="pullrequest" size={14} />
                                      <span>#{pull.number}</span>
                                    </button>
                                  )}
                                </For>
                              </div>

                              <div class="jira-card-footer">
                                <div class="jira-card-moves">
                                  <Show when={prevColumn()}>
                                    {(target) => (
                                      <button
                                        type="button"
                                        class="btn sm"
                                        aria-label={`Move ${issue.key} to ${target().name}`}
                                        disabled={movingKey() === issue.key}
                                        onClick={(event) => {
                                          event.stopPropagation();
                                          void moveIssueToColumn(issue, target());
                                        }}
                                      >
                                        ← {target().name}
                                      </button>
                                    )}
                                  </Show>
                                  <Show when={nextColumn()}>
                                    {(target) => (
                                      <button
                                        type="button"
                                        class="btn sm"
                                        aria-label={`Move ${issue.key} to ${target().name}`}
                                        disabled={movingKey() === issue.key}
                                        onClick={(event) => {
                                          event.stopPropagation();
                                          void moveIssueToColumn(issue, target());
                                        }}
                                      >
                                        {target().name} →
                                      </button>
                                    )}
                                  </Show>
                                </div>
                                <button
                                  type="button"
                                  class="icon-btn dense"
                                  aria-label={`Open ${issue.key} in browser`}
                                  title="Open in browser"
                                  onClick={(event) => {
                                    event.stopPropagation();
                                    props.onOpenInBrowser(issue);
                                  }}
                                >
                                  <Icon name="open" size={14} />
                                </button>
                              </div>
                            </article>
                          );
                        }}
                      </For>
                    </div>
                  </section>
                )}
              </For>
            </div>
          </Show>
        </Show>
      </Show>
    </section>
  );
}
