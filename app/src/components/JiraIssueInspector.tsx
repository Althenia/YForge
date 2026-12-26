import { useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, Match, on, Show, Switch } from "solid-js";
import type { JiraAttachment } from "../ipc/bindings/JiraAttachment";
import type { JiraConnection } from "../ipc/bindings/JiraConnection";
import type { JiraIssue } from "../ipc/bindings/JiraIssue";
import type { JiraIssueFull } from "../ipc/bindings/JiraIssueFull";
import type { JiraOutboxItem } from "../ipc/bindings/JiraOutboxItem";
import type { JiraRelatedBranch } from "../ipc/bindings/JiraRelatedBranch";
import type { JiraTransition } from "../ipc/bindings/JiraTransition";
import type { PullRequest } from "../ipc/bindings/PullRequest";
import { client } from "../ipc/client";
import { relativeAge } from "../format";
import { useNow } from "../state/clock";
import {
  adfBlocks,
  detailToIssue,
  friendlyJiraError,
  issueFacts,
  jiraEpochSeconds,
  linkedBranchesForIssue,
  linkedPullsForIssue,
  outboxOpLabel,
  statusTone,
  type AdfBlock,
  type AdfInline,
} from "../state/jiraModel";
import {
  jiraAssignableUsersOptions,
  jiraDraftOptions,
  jiraIssueBranchesOptions,
  jiraIssueDetailOptions,
  jiraOutboxOptions,
  jiraTransitionsOptions,
} from "../state/jiraQueries";
import { useQuery } from "../state/query";
import { jiraKeys } from "../state/queryKeys";
import { Icon } from "./Icon";
import { Select, type SelectOption } from "./Select";

export type JiraIssueInspectorProps = {
  scope?: object;
  issueKey: string;
  issue: JiraIssue | undefined;
  connection: JiraConnection | undefined;
  onOpen: (issue: JiraIssue) => void;
  repoPath?: string;
  branches?: readonly string[];
  remoteBranches?: readonly string[];
  currentBranch?: string;
  pulls?: readonly PullRequest[];
  onCreateBranch?: (issue: JiraIssue) => void;
  onCheckoutBranch?: (branch: string) => void;
  onCheckoutRemoteBranch?: (branch: string) => void;
  onSelectPull?: (number: number) => void;
};

const CURRENT_STATUS_VALUE = "__current__";
const CURRENT_ASSIGNEE_PREFIX = "__current_assignee__:";

let opSequence = 0;
const nextClientOpId = (prefix: string): string => `${prefix}-${Date.now()}-${(opSequence += 1)}`;

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function renderFormattedText(inline: Extract<AdfInline, { type: "text" }>) {
  let content: unknown = inline.text;
  if (inline.code) content = <code class="jira-inline-code">{content as string}</code>;
  if (inline.strike) content = <s>{content as string}</s>;
  if (inline.em) content = <em>{content as string}</em>;
  if (inline.strong) content = <strong>{content as string}</strong>;
  if (inline.href !== undefined) {
    const href = inline.href;
    return (
      <a
        class="jira-link"
        href={href}
        onClick={(event) => {
          event.preventDefault();
          void client.openUrl(href);
        }}
      >
        {content as string}
      </a>
    );
  }
  return <>{content as string}</>;
}

function AdfInlines(props: { inlines: readonly AdfInline[] }) {
  return (
    <For each={props.inlines}>
      {(inline) => (
        <Switch>
          <Match when={inline.type === "text"}>{renderFormattedText(inline as Extract<AdfInline, { type: "text" }>)}</Match>
          <Match when={inline.type === "hardBreak"}>
            <br />
          </Match>
          <Match when={inline.type === "mention"}>
            <span class="jira-mention">{(inline as Extract<AdfInline, { type: "mention" }>).text}</span>
          </Match>
          <Match when={inline.type === "inlineCard"}>
            {(() => {
              const card = inline as Extract<AdfInline, { type: "inlineCard" }>;
              return (
                <a
                  class="jira-link"
                  href={card.url}
                  onClick={(event) => {
                    event.preventDefault();
                    void client.openUrl(card.url);
                  }}
                >
                  {card.label}
                </a>
              );
            })()}
          </Match>
        </Switch>
      )}
    </For>
  );
}

function AdfBlocksView(props: { blocks: readonly AdfBlock[] }) {
  return (
    <div class="jira-adf">
      <For each={props.blocks}>
        {(block) => (
          <Switch>
            <Match when={block.type === "heading"}>
              {(() => {
                const heading = block as Extract<AdfBlock, { type: "heading" }>;
                return (
                  <h4 class="jira-adf-heading" data-level={heading.level}>
                    <AdfInlines inlines={heading.inlines} />
                  </h4>
                );
              })()}
            </Match>
            <Match when={block.type === "paragraph"}>
              <p class="jira-adf-p">
                <AdfInlines inlines={(block as Extract<AdfBlock, { type: "paragraph" }>).inlines} />
              </p>
            </Match>
            <Match when={block.type === "bulletList"}>
              <ul class="jira-adf-list">
                <For each={(block as Extract<AdfBlock, { type: "bulletList" }>).items}>
                  {(item) => (
                    <li>
                      <AdfBlocksView blocks={item} />
                    </li>
                  )}
                </For>
              </ul>
            </Match>
            <Match when={block.type === "orderedList"}>
              <ol class="jira-adf-list">
                <For each={(block as Extract<AdfBlock, { type: "orderedList" }>).items}>
                  {(item) => (
                    <li>
                      <AdfBlocksView blocks={item} />
                    </li>
                  )}
                </For>
              </ol>
            </Match>
            <Match when={block.type === "codeBlock"}>
              {(() => {
                const code = block as Extract<AdfBlock, { type: "codeBlock" }>;
                return (
                  <pre class="jira-adf-code" data-language={code.language}>
                    <code>{code.text}</code>
                  </pre>
                );
              })()}
            </Match>
            <Match when={block.type === "blockquote"}>
              <blockquote class="jira-adf-quote">
                <AdfBlocksView blocks={(block as Extract<AdfBlock, { type: "blockquote" }>).blocks} />
              </blockquote>
            </Match>
            <Match when={block.type === "media"}>
              {(() => {
                const media = block as Extract<AdfBlock, { type: "media" }>;
                const label = media.filename ?? media.alt ?? media.id ?? "Attachment";
                return (
                  <figure class="jira-adf-media">
                    <Icon name="file" size={14} />
                    <span>{label}</span>
                    <Show when={media.url}>
                      {(url) => (
                        <a
                          class="jira-link"
                          href={url()}
                          onClick={(event) => {
                            event.preventDefault();
                            void client.openUrl(url());
                          }}
                        >
                          Open
                        </a>
                      )}
                    </Show>
                  </figure>
                );
              })()}
            </Match>
            <Match when={block.type === "table"}>
              {(() => {
                const table = block as Extract<AdfBlock, { type: "table" }>;
                return (
                  <table class="jira-adf-table">
                    <Show when={table.headers.length > 0}>
                      <thead>
                        <tr>
                          <For each={table.headers}>{(cell) => <th>{cell}</th>}</For>
                        </tr>
                      </thead>
                    </Show>
                    <tbody>
                      <For each={table.rows}>
                        {(row) => (
                          <tr>
                            <For each={row}>{(cell) => <td>{cell}</td>}</For>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                );
              })()}
            </Match>
            <Match when={block.type === "rule"}>
              <hr class="jira-adf-rule" />
            </Match>
          </Switch>
        )}
      </For>
    </div>
  );
}

function outboxStatusText(status: JiraOutboxItem["status"]): string {
  switch (status) {
    case "pending":
      return "Pending sync";
    case "in_flight":
      return "Syncing";
    case "failed":
      return "Sync failed";
    case "dead_letter":
      return "Sync failed permanently";
  }
}

type JiraIssueDraftContext = {
  commentDraft: string;
  editingCommentId: string | undefined;
  editDraft: string;
  editingDetails: boolean;
  summaryDraft: string;
  descriptionDraft: string;
  priorityDraft: string;
  labelsDraft: string;
};

const jiraIssueDrafts = new WeakMap<object, Map<string, JiraIssueDraftContext>>();

function issueDraftKey(path: string | undefined, connectionId: string | undefined, issueKey: string): string {
  return JSON.stringify([path, connectionId, issueKey]);
}

function readIssueDraft(clientKey: object, key: string): JiraIssueDraftContext | undefined {
  return jiraIssueDrafts.get(clientKey)?.get(key);
}

function writeIssueDraft(clientKey: object, key: string, value: JiraIssueDraftContext): void {
  let byIssue = jiraIssueDrafts.get(clientKey);
  if (byIssue === undefined) {
    byIssue = new Map();
    jiraIssueDrafts.set(clientKey, byIssue);
  }
  if (value.commentDraft || value.editingCommentId !== undefined || value.editingDetails) byIssue.set(key, value);
  else byIssue.delete(key);
}

export function JiraIssueInspector(props: JiraIssueInspectorProps) {
  const queryClient = useQueryClient();
  const now = useNow();

  const initialDraft = readIssueDraft(props.scope ?? queryClient, issueDraftKey(props.repoPath, props.connection?.id, props.issueKey));
  const [loadAssignees, setLoadAssignees] = createSignal(false);
  const [busyAction, setBusyAction] = createSignal<string | undefined>();
  const [actionError, setActionError] = createSignal<string | undefined>();
  const [attachmentNotice, setAttachmentNotice] = createSignal<string | undefined>();
  const [commentDraft, setCommentDraft] = createSignal(initialDraft?.commentDraft ?? "");
  const [editingCommentId, setEditingCommentId] = createSignal<string | undefined>(initialDraft?.editingCommentId);
  const [editDraft, setEditDraft] = createSignal(initialDraft?.editDraft ?? "");
  const [editingDetails, setEditingDetails] = createSignal(initialDraft?.editingDetails ?? false);
  const [summaryDraft, setSummaryDraft] = createSignal(initialDraft?.summaryDraft ?? "");
  const [descriptionDraft, setDescriptionDraft] = createSignal(initialDraft?.descriptionDraft ?? "");
  const [priorityDraft, setPriorityDraft] = createSignal(initialDraft?.priorityDraft ?? "");
  const [labelsDraft, setLabelsDraft] = createSignal(initialDraft?.labelsDraft ?? "");

  let inFlight = false;

  createEffect(
    on(
      () => [props.connection?.id, props.issueKey] as const,
      ([connId, key]) => {
        const saved = readIssueDraft(props.scope ?? queryClient, issueDraftKey(props.repoPath, connId, key));
        inFlight = false;
        setLoadAssignees(false);
        setBusyAction(undefined);
        setActionError(undefined);
        setAttachmentNotice(undefined);
        setCommentDraft(saved?.commentDraft ?? "");
        setEditingCommentId(saved?.editingCommentId);
        setEditDraft(saved?.editDraft ?? "");
        setEditingDetails(saved?.editingDetails ?? false);
        setSummaryDraft(saved?.summaryDraft ?? "");
        setDescriptionDraft(saved?.descriptionDraft ?? "");
        setPriorityDraft(saved?.priorityDraft ?? "");
        setLabelsDraft(saved?.labelsDraft ?? "");
      },
      { defer: true },
    ),
  );

  createEffect(() => {
    writeIssueDraft(props.scope ?? queryClient, issueDraftKey(props.repoPath, props.connection?.id, props.issueKey), {
      commentDraft: commentDraft(),
      editingCommentId: editingCommentId(),
      editDraft: editDraft(),
      editingDetails: editingDetails(),
      summaryDraft: summaryDraft(),
      descriptionDraft: descriptionDraft(),
      priorityDraft: priorityDraft(),
      labelsDraft: labelsDraft(),
    });
  });

  const connectionId = () => props.connection?.id ?? "";
  const detailQuery = useQuery(() => jiraIssueDetailOptions(connectionId(), props.issueKey, props.connection !== undefined));
  const transitionsQuery = useQuery(() => jiraTransitionsOptions(connectionId(), props.issueKey, props.connection !== undefined));
  const outboxQuery = useQuery(() => jiraOutboxOptions(connectionId(), props.issueKey, props.connection !== undefined));
  const persistedCommentDraft = useQuery(() => jiraDraftOptions(connectionId(), props.issueKey, "comment", props.connection !== undefined));
  const relatedBranchesQuery = useQuery(() =>
    jiraIssueBranchesOptions(props.repoPath ?? "", props.issueKey, Boolean(props.repoPath)),
  );

  createEffect(
    on(
      () => persistedCommentDraft.data,
      (saved) => {
        if (saved && saved.body_text && commentDraft() === "") {
          setCommentDraft(saved.body_text);
        }
      },
    ),
  );

  const detail = () => detailQuery.data?.issue;
  const effectiveIssue = createMemo<JiraIssue | undefined>(() => {
    const loaded = detail();
    if (loaded !== undefined) return detailToIssue(loaded);
    return props.issue;
  });

  const caps = () => detail()?.capabilities ?? props.connection?.capabilities;
  const canTransition = () => caps()?.can_transition ?? true;
  const canAssign = () => caps()?.can_assign ?? true;
  const canComment = () => caps()?.can_comment ?? true;
  const canEditIssue = () => caps()?.can_edit_issue ?? false;
  const canDownloadAttachments = () => caps()?.can_download_attachments ?? true;

  const projectKey = () => effectiveIssue()?.project ?? "";
  const assignableQuery = useQuery(() =>
    jiraAssignableUsersOptions(connectionId(), projectKey(), props.connection !== undefined && loadAssignees() && projectKey() !== ""),
  );

  const transitions = createMemo<readonly JiraTransition[]>(() => {
    const queried = transitionsQuery.data;
    if (queried !== undefined && queried.length > 0) return queried;
    return detailQuery.data?.transitions ?? [];
  });

  const outboxItems = createMemo<readonly JiraOutboxItem[]>(() => outboxQuery.data ?? detailQuery.data?.pending_outbox ?? []);
  const comments = createMemo(() => detailQuery.data?.comments ?? []);
  const attachments = createMemo<readonly JiraAttachment[]>(() => detail()?.attachments ?? []);
  const remoteLinks = createMemo(() => detail()?.remote_links ?? []);

  const relatedBranches = createMemo<readonly JiraRelatedBranch[]>(() => {
    const fromIpc = relatedBranchesQuery.data;
    if (Array.isArray(fromIpc) && fromIpc.length > 0) return fromIpc;
    const local = linkedBranchesForIssue(props.issueKey, props.branches ?? []).map(
      (name): JiraRelatedBranch => ({
        name,
        full_ref: `refs/heads/${name}`,
        is_remote: false,
        remote_name: null,
        is_head: name === props.currentBranch,
        tip_oid: "",
        upstream: null,
      }),
    );
    const seen = new Set(local.map((entry) => entry.name));
    const remote = linkedBranchesForIssue(props.issueKey, props.remoteBranches ?? [])
      .filter((name) => !seen.has(name))
      .map(
        (name): JiraRelatedBranch => ({
          name,
          full_ref: `refs/remotes/${name}`,
          is_remote: true,
          remote_name: name.split("/")[0] ?? null,
          is_head: false,
          tip_oid: "",
          upstream: null,
        }),
      );
    return [...local, ...remote];
  });

  const linkedPulls = createMemo(() => linkedPullsForIssue(props.issueKey, props.pulls ?? []));
  const showGitContext = () =>
    props.branches !== undefined ||
    props.remoteBranches !== undefined ||
    props.pulls !== undefined ||
    props.onCreateBranch !== undefined ||
    props.onCheckoutBranch !== undefined ||
    props.onCheckoutRemoteBranch !== undefined ||
    props.onSelectPull !== undefined;

  const applyFull = (full: JiraIssueFull) => {
    const conn = props.connection;
    if (conn === undefined) return;
    queryClient.setQueryData(jiraKeys.issueDetail(conn.id, props.issueKey), full);
    queryClient.setQueryData(jiraKeys.transitions(conn.id, props.issueKey), full.transitions);
    queryClient.setQueryData(jiraKeys.outbox(conn.id, props.issueKey), full.pending_outbox);
    void queryClient.invalidateQueries({ queryKey: jiraKeys.all });
  };

  const runMutation = async (label: string, work: () => Promise<void>) => {
    if (inFlight || busyAction() !== undefined) return;
    inFlight = true;
    setBusyAction(label);
    setActionError(undefined);
    try {
      await work();
    } catch (error) {
      setActionError(friendlyJiraError(error));
    } finally {
      inFlight = false;
      setBusyAction(undefined);
    }
  };

  const persistCommentDraft = (text: string) => {
    setCommentDraft(text);
    const conn = props.connection;
    if (conn === undefined) return;
    if (text.trim() === "") {
      void client.jiraDraftDelete(conn.id, props.issueKey, "comment").catch(() => undefined);
    } else {
      void client
        .jiraDraftSave({
          connection_id: conn.id,
          issue_key: props.issueKey,
          kind: "comment",
          body_text: text,
          payload_json: null,
          updated_at: Math.floor(Date.now() / 1000),
        })
        .catch(() => undefined);
    }
  };

  const handleRefresh = () => {
    const conn = props.connection;
    if (conn === undefined) return;
    void runMutation("refresh", async () => {
      const full = await client.jiraIssueGet(conn.id, props.issueKey, true);
      applyFull(full);
    });
  };

  const openDetailsEditor = () => {
    const current = detail();
    const issue = effectiveIssue();
    setSummaryDraft(current?.summary ?? issue?.summary ?? "");
    setDescriptionDraft(current?.description_text ?? "");
    setPriorityDraft(current?.priority ?? "");
    setLabelsDraft((current?.labels ?? []).join(", "));
    setEditingDetails(true);
  };

  const handleSaveDetails = (event?: Event) => {
    event?.preventDefault();
    const conn = props.connection;
    if (conn === undefined || !canEditIssue() || inFlight || busyAction() !== undefined) return;
    const summary = summaryDraft().trim();
    if (summary === "") {
      setActionError("Summary cannot be empty.");
      return;
    }
    const labels = labelsDraft()
      .split(",")
      .map((entry) => entry.trim())
      .filter((entry) => entry !== "");
    const priority = priorityDraft().trim();
    const description = descriptionDraft();
    void client
      .jiraDraftSave({
        connection_id: conn.id,
        issue_key: props.issueKey,
        kind: "edit_issue",
        body_text: description,
        payload_json: JSON.stringify({ summary, priority_name: priority || null, labels }),
        updated_at: Math.floor(Date.now() / 1000),
      })
      .catch(() => undefined);

    void runMutation("edit-issue", async () => {
      const full = await client.jiraIssueUpdate(conn.id, props.issueKey, {
        summary,
        description_text: description,
        priority_name: priority === "" ? null : priority,
        labels,
        client_op_id: nextClientOpId("edit"),
      });
      setEditingDetails(false);
      void client.jiraDraftDelete(conn.id, props.issueKey, "edit_issue").catch(() => undefined);
      applyFull(full);
    });
  };

  const handleDownloadAttachment = (attachment: JiraAttachment) => {
    const conn = props.connection;
    if (conn === undefined) return;
    setAttachmentNotice(undefined);
    void runMutation(`attachment-${attachment.id}`, async () => {
      const result = await client.jiraAttachmentDownload(conn.id, props.issueKey, attachment.id);
      if (result.mode === "browser_only" && result.open_url) {
        await client.openUrl(result.open_url);
        setAttachmentNotice(`Opened ${result.filename} in browser.`);
      } else if (result.local_path) {
        setAttachmentNotice(`Saved ${result.filename} to ${result.local_path}.`);
      }
    });
  };

  const statusSelection = createMemo(() => {
    const current = effectiveIssue();
    if (current === undefined) return { value: CURRENT_STATUS_VALUE, options: [] as SelectOption[] };
    const currentStatusId = detail()?.status_id;
    const list = transitions();
    const matched = list.find((item) =>
      currentStatusId !== undefined ? item.to_status_id === currentStatusId : item.to_status_name.toLowerCase() === current.status.toLowerCase(),
    );
    const options: SelectOption[] = [];
    if (matched === undefined) {
      options.push({ value: CURRENT_STATUS_VALUE, label: current.status });
    }
    for (const transition of list) {
      options.push({
        value: transition.id,
        label: transition.to_status_name,
        ...(transition.name !== transition.to_status_name ? { hint: transition.name } : {}),
        ...(transition.has_required_fields ? { disabledReason: "Requires fields in Jira" } : {}),
      });
    }
    return { value: matched?.id ?? CURRENT_STATUS_VALUE, options };
  });

  const handleTransition = (transitionId: string) => {
    const conn = props.connection;
    if (conn === undefined || !canTransition() || transitionId === CURRENT_STATUS_VALUE) return;
    const target = transitions().find((item) => item.id === transitionId);
    if (target === undefined || target.has_required_fields) return;
    void runMutation("transition", async () => {
      const full = await client.jiraIssueTransition(
        conn.id,
        props.issueKey,
        target.id,
        target.to_status_id,
        target.to_status_name,
        target.to_status_category,
        nextClientOpId("tr"),
      );
      applyFull(full);
    });
  };

  const isAssignedToMe = createMemo(() => {
    const current = effectiveIssue();
    const conn = props.connection;
    if (current === undefined || conn === undefined) return false;
    const detailAssigneeId = detail()?.assignee_id;
    if (conn.account_id && detailAssigneeId && conn.account_id === detailAssigneeId) return true;
    return current.assignee !== null && current.assignee === conn.display_name;
  });

  const assigneeSelection = createMemo(() => {
    const current = effectiveIssue();
    const users = assignableQuery.data ?? [];
    const options: SelectOption[] = [{ value: "", label: "Unassigned" }];
    const seen = new Set<string>();
    for (const user of users) {
      if (seen.has(user.account_id)) continue;
      seen.add(user.account_id);
      options.push({
        value: user.account_id,
        label: user.display_name,
        ...(user.email ? { hint: user.email } : {}),
      });
    }

    const currentAccountId = detail()?.assignee_id ?? null;
    const currentName = current?.assignee ?? null;

    if (currentAccountId !== null && currentAccountId !== "") {
      if (!seen.has(currentAccountId)) {
        options.splice(1, 0, { value: currentAccountId, label: currentName ?? currentAccountId });
      }
      return { value: currentAccountId, options };
    }
    if (currentName !== null) {
      const matchedByName = users.find((user) => user.display_name === currentName);
      if (matchedByName !== undefined) return { value: matchedByName.account_id, options };
      const synthetic = `${CURRENT_ASSIGNEE_PREFIX}${currentName}`;
      options.splice(1, 0, { value: synthetic, label: currentName });
      return { value: synthetic, options };
    }
    return { value: "", options };
  });

  const handleAssignSelect = (value: string) => {
    const conn = props.connection;
    if (conn === undefined || !canAssign() || value.startsWith(CURRENT_ASSIGNEE_PREFIX)) return;
    if (value === "") {
      void runMutation("assign", async () => {
        const full = await client.jiraIssueAssign(conn.id, props.issueKey, null, null, nextClientOpId("assign"));
        applyFull(full);
      });
      return;
    }
    const user = (assignableQuery.data ?? []).find((entry) => entry.account_id === value);
    void runMutation("assign", async () => {
      const full = await client.jiraIssueAssign(conn.id, props.issueKey, value, user?.display_name ?? null, nextClientOpId("assign"));
      applyFull(full);
    });
  };

  const handleAssignToMe = () => {
    const conn = props.connection;
    if (conn === undefined || !canAssign()) return;
    void runMutation("assign", async () => {
      const full = await client.jiraIssueAssign(conn.id, props.issueKey, conn.account_id ?? null, conn.display_name, nextClientOpId("assign"));
      applyFull(full);
    });
  };

  const handleAddComment = (event: Event) => {
    event.preventDefault();
    if (inFlight || busyAction() !== undefined || !canComment()) return;
    const conn = props.connection;
    const text = commentDraft().trim();
    if (conn === undefined || text === "") return;
    void runMutation("comment-add", async () => {
      const full = await client.jiraCommentAdd(conn.id, props.issueKey, text, nextClientOpId("comment"));
      queryClient.setQueryData(jiraKeys.draft(conn.id, props.issueKey, "comment"), null);
      setCommentDraft("");
      void client.jiraDraftDelete(conn.id, props.issueKey, "comment").catch(() => undefined);
      applyFull(full);
    });
  };

  const handleSaveComment = (commentId: string) => {
    if (inFlight || busyAction() !== undefined || !canComment()) return;
    const conn = props.connection;
    const text = editDraft().trim();
    if (conn === undefined || text === "") return;
    void runMutation("comment-edit", async () => {
      const full = await client.jiraCommentEdit(conn.id, props.issueKey, commentId, text, nextClientOpId("comment-edit"));
      setEditingCommentId(undefined);
      setEditDraft("");
      applyFull(full);
    });
  };

  const handleDeleteComment = (commentId: string) => {
    if (inFlight || busyAction() !== undefined || !canComment()) return;
    const conn = props.connection;
    if (conn === undefined) return;
    void runMutation("comment-delete", async () => {
      const full = await client.jiraCommentDelete(conn.id, props.issueKey, commentId);
      if (editingCommentId() === commentId) {
        setEditingCommentId(undefined);
        setEditDraft("");
      }
      applyFull(full);
    });
  };

  const handleOutboxRetry = (outboxId: string) => {
    const conn = props.connection;
    if (conn === undefined) return;
    void runMutation("outbox-retry", async () => {
      await client.jiraOutboxRetry(conn.id, outboxId);
      void queryClient.invalidateQueries({ queryKey: jiraKeys.all });
    });
  };

  const handleOutboxDiscard = (outboxId: string) => {
    void runMutation("outbox-discard", async () => {
      await client.jiraOutboxDiscard(outboxId);
      void queryClient.invalidateQueries({ queryKey: jiraKeys.all });
    });
  };

  const descriptionBlocks = createMemo(() => adfBlocks(detail()?.description_adf, detail()?.description_text));
  const detailFailure = () => (detailQuery.error == null ? undefined : friendlyJiraError(detailQuery.error));

  return (
    <aside class="panel inspector" aria-label="Issue" aria-busy={busyAction() !== undefined || detailQuery.isFetching}>
      <Show when={busyAction() !== undefined || detailQuery.isFetching}>
        <div class="connected-pending-bar" aria-hidden="true" />
      </Show>
      <Show
        when={effectiveIssue()}
        fallback={
          <div class="ihead">
            <h2>Issue {props.issueKey}</h2>
            <p>{props.issueKey} is no longer in your open issues assigned to you.</p>
          </div>
        }
      >
        {(issue) => {
          const facts = () => issueFacts(issue(), props.connection, now());
          const tone = () => statusTone(issue().status_category);
          const hasFailedOutbox = () => outboxItems().some((item) => item.status === "failed" || item.status === "dead_letter");
          return (
            <>
              <div class="ihead">
                <h2>Issue {issue().key}</h2>
                <p>{facts().origin}</p>
              </div>
              <div class="ilist commit-body jira-inspector-body">
                <p class="issue-summary">{issue().summary}</p>
                <div class="issue-chips">
                  <span class="chip" classList={{ "chip-info": tone() === "info", "chip-success": tone() === "ok" }}>
                    {issue().status}
                  </span>
                  <span class="chip">{issue().issue_type}</span>
                  <Show when={detail()?.priority}>{(priority) => <span class="jira-priority">{priority()}</span>}</Show>
                  <For each={detail()?.labels ?? []}>{(label) => <span class="chip">{label}</span>}</For>
                </div>
                <p class="field-note">
                  {facts().assignee} · {facts().updated}
                </p>

                <div class="hrow ihead-actions">
                  <button type="button" class="btn sm" onClick={() => props.onOpen(issue())}>
                    <Icon name="open" size={14} />
                    Open in browser
                  </button>
                  <Show when={props.connection !== undefined}>
                    <button
                      type="button"
                      class="btn sm"
                      aria-label="Refresh issue"
                      disabled={busyAction() !== undefined}
                      onClick={handleRefresh}
                    >
                      <Icon name="sync" size={14} />
                      Refresh
                    </button>
                  </Show>
                  <Show when={props.connection !== undefined && canEditIssue() && !editingDetails()}>
                    <button type="button" class="btn sm" disabled={busyAction() !== undefined} onClick={openDetailsEditor}>
                      <Icon name="edit" size={14} />
                      Edit details
                    </button>
                  </Show>
                </div>

                <Show when={actionError()}>
                  {(message) => (
                    <div class="jira-banner jira-banner-danger" role="alert">
                      <Icon name="warning" size={14} />
                      <span>{message()}</span>
                    </div>
                  )}
                </Show>

                <Show when={detailFailure()}>
                  {(message) => (
                    <div class="jira-banner jira-banner-danger" role="alert">
                      <Icon name="warning" size={14} />
                      <span class="jira-board-outbox-text">{message()}</span>
                      <div class="jira-outbox-actions">
                        <button type="button" class="btn sm" onClick={() => void detailQuery.refetch()}>
                          Retry
                        </button>
                      </div>
                    </div>
                  )}
                </Show>

                <Show when={outboxItems().length > 0}>
                  <section
                    class="jira-banner"
                    classList={{ "jira-banner-danger": hasFailedOutbox(), "jira-banner-attention": !hasFailedOutbox() }}
                    role={hasFailedOutbox() ? "alert" : "status"}
                    aria-label="Pending Jira changes"
                  >
                    <div class="jira-outbox-list">
                      <For each={outboxItems()}>
                        {(item) => (
                          <div class="jira-outbox-item">
                            <div class="jira-outbox-copy">
                              <strong>{outboxOpLabel(item.op)}</strong>
                              <span class="field-note">{outboxStatusText(item.status)}</span>
                              <Show when={item.last_error}>{(err) => <span class="jira-outbox-error">{err()}</span>}</Show>
                            </div>
                            <div class="jira-outbox-actions">
                              <button
                                type="button"
                                class="btn sm"
                                disabled={busyAction() !== undefined}
                                onClick={() => handleOutboxRetry(item.id)}
                              >
                                Retry
                              </button>
                              <button
                                type="button"
                                class="btn sm"
                                disabled={busyAction() !== undefined}
                                onClick={() => handleOutboxDiscard(item.id)}
                              >
                                Discard
                              </button>
                            </div>
                          </div>
                        )}
                      </For>
                    </div>
                  </section>
                </Show>

                <Show when={editingDetails()}>
                  <form class="jira-section jira-details-editor" aria-label="Edit issue details" onSubmit={handleSaveDetails}>
                    <h3 class="jira-section-title">Edit details</h3>
                    <label class="field">
                      <span class="field-label">Summary</span>
                      <span class="input">
                        <input
                          type="text"
                          aria-label="Issue summary"
                          value={summaryDraft()}
                          onInput={(event) => setSummaryDraft(event.currentTarget.value)}
                        />
                      </span>
                    </label>
                    <label class="field">
                      <span class="field-label">Description</span>
                      <textarea
                        class="jira-textarea"
                        aria-label="Issue description"
                        rows={4}
                        value={descriptionDraft()}
                        onInput={(event) => setDescriptionDraft(event.currentTarget.value)}
                      />
                    </label>
                    <div class="jira-details-grid">
                      <label class="field">
                        <span class="field-label">Priority</span>
                        <span class="input">
                          <input
                            type="text"
                            aria-label="Issue priority"
                            placeholder="High, Medium, Low…"
                            value={priorityDraft()}
                            onInput={(event) => setPriorityDraft(event.currentTarget.value)}
                          />
                        </span>
                      </label>
                      <label class="field">
                        <span class="field-label">Labels</span>
                        <span class="input">
                          <input
                            type="text"
                            aria-label="Issue labels"
                            placeholder="comma-separated"
                            value={labelsDraft()}
                            onInput={(event) => setLabelsDraft(event.currentTarget.value)}
                          />
                        </span>
                      </label>
                    </div>
                    <div class="jira-comment-editor-actions">
                      <button type="submit" class="btn sm primary" disabled={busyAction() !== undefined || summaryDraft().trim() === ""}>
                        Save details
                      </button>
                      <button type="button" class="btn sm" onClick={() => setEditingDetails(false)}>
                        Cancel
                      </button>
                    </div>
                  </form>
                </Show>

                <Show when={props.connection !== undefined}>
                  <section class="jira-section" aria-label="Issue fields">
                    <div class="jira-control-row">
                      <span class="jira-control-label">Status</span>
                      <Select
                        label="Status"
                        value={statusSelection().value}
                        options={statusSelection().options}
                        disabled={busyAction() !== undefined || !canTransition() || transitions().length === 0}
                        disabledReason={
                          !canTransition()
                            ? "Status changes are not permitted for this issue"
                            : transitions().length === 0
                              ? "No status transitions available"
                              : undefined
                        }
                        onChange={handleTransition}
                      />
                    </div>
                    <div class="jira-control-row">
                      <span class="jira-control-label">Assignee</span>
                      <div
                        class="jira-assignee-controls"
                        onClick={() => setLoadAssignees(true)}
                        onFocusIn={() => setLoadAssignees(true)}
                        onPointerDown={() => setLoadAssignees(true)}
                      >
                        <Select
                          label="Assignee"
                          value={assigneeSelection().value}
                          options={assigneeSelection().options}
                          disabled={busyAction() !== undefined || !canAssign()}
                          disabledReason={!canAssign() ? "Assignee changes are not permitted for this issue" : undefined}
                          onChange={handleAssignSelect}
                        />
                        <Show when={!isAssignedToMe() && canAssign()}>
                          <button
                            type="button"
                            class="btn sm"
                            disabled={busyAction() !== undefined}
                            onClick={(event) => {
                              event.stopPropagation();
                              handleAssignToMe();
                            }}
                          >
                            Assign to me
                          </button>
                        </Show>
                      </div>
                    </div>
                    <Show when={detail()?.reporter_name || detail()?.parent_key || detail()?.created_at}>
                      <dl class="kv jira-meta-kv">
                        <Show when={detail()?.reporter_name}>
                          {(reporter) => (
                            <>
                              <dt>Reporter</dt>
                              <dd>{reporter()}</dd>
                            </>
                          )}
                        </Show>
                        <Show when={detail()?.parent_key}>
                          {(parentKey) => (
                            <>
                              <dt>Parent</dt>
                              <dd>
                                <span class="mono">{parentKey()}</span>
                                <Show when={detail()?.parent_summary}>{(sum) => ` · ${sum()}`}</Show>
                              </dd>
                            </>
                          )}
                        </Show>
                        <Show when={detail()?.created_at}>
                          {(created) => {
                            const epoch = () => jiraEpochSeconds(created());
                            return (
                              <>
                                <dt>Created</dt>
                                <dd>{epoch() === undefined ? created() : `${relativeAge(epoch()!, now())} ago`}</dd>
                              </>
                            );
                          }}
                        </Show>
                      </dl>
                    </Show>
                  </section>
                </Show>

                <Show when={showGitContext()}>
                  <section class="jira-section" aria-label="Linked Git context">
                    <h3 class="jira-section-title">Git</h3>
                    <div class="jira-git-list">
                      <For each={relatedBranches()}>
                        {(branch) => (
                          <div class="jira-git-row">
                            <span class="jira-git-ref">
                              <Icon name={branch.is_remote ? "remote" : "branch"} size={14} />
                              <span class="mono">{branch.name}</span>
                            </span>
                            <Show
                              when={branch.is_head || (!branch.is_remote && branch.name === props.currentBranch)}
                              fallback={
                                <Show when={branch.is_remote ? (props.onCheckoutRemoteBranch ?? props.onCheckoutBranch) : props.onCheckoutBranch}>
                                  {(checkout) => (
                                    <button type="button" class="btn sm" onClick={() => checkout()(branch.name)}>
                                      Checkout
                                    </button>
                                  )}
                                </Show>
                              }
                            >
                              <span class="jira-current-tag">Current</span>
                            </Show>
                          </div>
                        )}
                      </For>
                      <Show when={props.onCreateBranch}>
                        {(createBranch) => (
                          <div class="jira-git-actions">
                            <button type="button" class="btn sm" onClick={() => createBranch()(issue())}>
                              <Icon name="branch" size={14} />
                              Create branch
                            </button>
                          </div>
                        )}
                      </Show>
                      <For each={linkedPulls()}>
                        {(pull) => (
                          <button type="button" class="jira-git-pr-btn" onClick={() => props.onSelectPull?.(pull.number)}>
                            <Icon name="pullrequest" size={14} />
                            <span class="mono">#{pull.number}</span>
                            <span class="jira-git-pr-title">{pull.title}</span>
                            <span class="jira-git-pr-state">{pull.draft ? "Draft" : pull.state}</span>
                          </button>
                        )}
                      </For>
                    </div>
                  </section>
                </Show>

                <Show when={descriptionBlocks().length > 0}>
                  <section class="jira-section" aria-label="Description">
                    <h3 class="jira-section-title">Description</h3>
                    <AdfBlocksView blocks={descriptionBlocks()} />
                  </section>
                </Show>

                <Show when={attachments().length > 0 || remoteLinks().length > 0}>
                  <section class="jira-section" aria-label="Attachments and links">
                    <h3 class="jira-section-title">Attachments &amp; links</h3>
                    <Show when={attachmentNotice()}>
                      {(notice) => (
                        <p class="field-note" role="status">
                          {notice()}
                        </p>
                      )}
                    </Show>
                    <div class="jira-attachments-list">
                      <For each={attachments()}>
                        {(attachment) => (
                          <div class="jira-git-row">
                            <span class="jira-git-ref">
                              <Icon name="file" size={14} />
                              <span>{attachment.filename}</span>
                              <span class="field-note">{formatBytes(attachment.size_bytes)}</span>
                            </span>
                            <Show
                              when={attachment.downloadable && canDownloadAttachments()}
                              fallback={
                                <button
                                  type="button"
                                  class="btn sm"
                                  onClick={() => void client.openUrl(attachment.content_url)}
                                >
                                  Open
                                </button>
                              }
                            >
                              <button
                                type="button"
                                class="btn sm"
                                disabled={busyAction() !== undefined}
                                onClick={() => handleDownloadAttachment(attachment)}
                              >
                                Download
                              </button>
                            </Show>
                          </div>
                        )}
                      </For>
                      <For each={remoteLinks()}>
                        {(link) => (
                          <div class="jira-git-row">
                            <span class="jira-git-ref">
                              <Icon name="open" size={14} />
                              <span>{link.title}</span>
                              <Show when={link.relationship}>{(rel) => <span class="field-note">{rel()}</span>}</Show>
                            </span>
                            <button type="button" class="btn sm" onClick={() => void client.openUrl(link.url)}>
                              Open
                            </button>
                          </div>
                        )}
                      </For>
                    </div>
                  </section>
                </Show>

                <Show when={props.connection !== undefined}>
                  <section class="jira-section" aria-label="Comments">
                    <h3 class="jira-section-title">Comments ({comments().length})</h3>
                    <Show when={comments().length > 0} fallback={<p class="field-note">No comments yet.</p>}>
                      <div class="jira-comments-list">
                        <For each={comments()}>
                          {(comment) => {
                            const ageText = () => {
                              const epoch = jiraEpochSeconds(comment.updated_at || comment.created_at);
                              return epoch === undefined ? "" : `${relativeAge(epoch, now())} ago`;
                            };
                            const isEditing = () => editingCommentId() === comment.comment_id;
                            return (
                              <article class="jira-comment" data-comment-id={comment.comment_id}>
                                <div class="jira-comment-head">
                                  <strong class="jira-comment-author">{comment.author_name}</strong>
                                  <Show when={ageText() !== ""}>
                                    <span class="field-note">{ageText()}</span>
                                  </Show>
                                  <Show when={comment.pending_outbox_id !== null}>
                                    <span class="jira-pending-tag">Pending sync</span>
                                  </Show>
                                  <Show when={comment.is_mine && canComment() && !isEditing()}>
                                    <div class="jira-comment-actions">
                                      <button
                                        type="button"
                                        class="btn sm"
                                        disabled={busyAction() !== undefined}
                                        onClick={() => {
                                          setEditingCommentId(comment.comment_id);
                                          setEditDraft(comment.body_text);
                                        }}
                                      >
                                        Edit
                                      </button>
                                      <button
                                        type="button"
                                        class="btn sm"
                                        disabled={busyAction() !== undefined}
                                        onClick={() => handleDeleteComment(comment.comment_id)}
                                      >
                                        Delete
                                      </button>
                                    </div>
                                  </Show>
                                </div>
                                <Show
                                  when={isEditing()}
                                  fallback={<AdfBlocksView blocks={adfBlocks(comment.body_adf, comment.body_text)} />}
                                >
                                  <div class="jira-comment-editor">
                                    <textarea
                                      class="jira-textarea"
                                      aria-label="Edit comment"
                                      rows={3}
                                      value={editDraft()}
                                      onInput={(event) => setEditDraft(event.currentTarget.value)}
                                      onKeyDown={(event) => {
                                        if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
                                          event.preventDefault();
                                          handleSaveComment(comment.comment_id);
                                        } else if (event.key === "Escape") {
                                          event.preventDefault();
                                          setEditingCommentId(undefined);
                                          setEditDraft("");
                                        }
                                      }}
                                    />
                                    <div class="jira-comment-editor-actions">
                                      <button
                                        type="button"
                                        class="btn sm primary"
                                        disabled={busyAction() !== undefined || editDraft().trim() === ""}
                                        onClick={() => handleSaveComment(comment.comment_id)}
                                      >
                                        Save
                                      </button>
                                      <button
                                        type="button"
                                        class="btn sm"
                                        onClick={() => {
                                          setEditingCommentId(undefined);
                                          setEditDraft("");
                                        }}
                                      >
                                        Cancel
                                      </button>
                                    </div>
                                  </div>
                                </Show>
                              </article>
                            );
                          }}
                        </For>
                      </div>
                    </Show>
                    <Show
                      when={canComment()}
                      fallback={<p class="field-note">Commenting is not permitted for this issue.</p>}
                    >
                      <form class="jira-comment-composer" onSubmit={handleAddComment}>
                        <textarea
                          class="jira-textarea"
                          aria-label="Add comment"
                          placeholder="Add a comment…"
                          rows={3}
                          value={commentDraft()}
                          onInput={(event) => persistCommentDraft(event.currentTarget.value)}
                          onKeyDown={(event) => {
                            if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
                              event.preventDefault();
                              handleAddComment(event);
                            }
                          }}
                        />
                        <div class="jira-comment-composer-actions">
                          <button
                            type="submit"
                            class="btn sm primary"
                            disabled={busyAction() !== undefined || commentDraft().trim() === ""}
                          >
                            Comment
                          </button>
                        </div>
                      </form>
                    </Show>
                  </section>
                </Show>
              </div>
            </>
          );
        }}
      </Show>
    </aside>
  );
}
