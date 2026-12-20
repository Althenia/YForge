import type { JiraAuthMethod } from "../ipc/bindings/JiraAuthMethod";
import type { JiraBoardSnapshot } from "../ipc/bindings/JiraBoardSnapshot";
import type { JiraConnection } from "../ipc/bindings/JiraConnection";
import type { JiraIssue } from "../ipc/bindings/JiraIssue";
import type { JiraIssueDetail } from "../ipc/bindings/JiraIssueDetail";
import type { JiraIssueLookup } from "../ipc/bindings/JiraIssueLookup";
import type { JiraKind } from "../ipc/bindings/JiraKind";
import type { JiraOutboxOp } from "../ipc/bindings/JiraOutboxOp";
import type { JiraStatusCategory } from "../ipc/bindings/JiraStatusCategory";
import type { PullRequest } from "../ipc/bindings/PullRequest";
import { relativeAge } from "../format";
import { client } from "../ipc/client";
import { boundedList } from "./fileList";

export type JiraKindCard = { kind: JiraKind; title: string; tokenLabel: string; sitePlaceholder: string; tokenPlaceholder: string; tokenHint: string };

export const JIRA_KINDS: readonly JiraKindCard[] = [
  {
    kind: "cloud",
    title: "Jira Cloud",
    tokenLabel: "API token",
    sitePlaceholder: "https://your-site.atlassian.net",
    tokenPlaceholder: "Paste the token from id.atlassian.com → Security → API tokens",
    tokenHint: "Stored unencrypted in the YForge database and never shown again. Data Center asks for a personal access token instead of an email and API token.",
  },
  {
    kind: "data_center",
    title: "Jira Data Center",
    tokenLabel: "Personal access token",
    sitePlaceholder: "https://jira.example.com",
    tokenPlaceholder: "Paste a personal access token from your Jira profile",
    tokenHint: "Stored unencrypted in the YForge database and never shown again.",
  },
];

export const jiraKindCard = (kind: JiraKind): JiraKindCard => JIRA_KINDS.find((card) => card.kind === kind) as JiraKindCard;

export type JiraField = "site" | "email" | "token";

export type JiraDraft = { kind: JiraKind; site: string; email: string; token: string };

export type JiraProblems = Partial<Record<JiraField, string>>;

export const jiraFields = (kind: JiraKind): readonly JiraField[] => (kind === "cloud" ? ["site", "email", "token"] : ["site", "token"]);

/// Asks the core which field of the draft has a problem, so the form and the save agree.
export async function jiraProblems(draft: JiraDraft): Promise<JiraProblems> {
  const entries = await Promise.all(jiraFields(draft.kind).map(async (field) => [field, (await client.jiraFieldProblem(field, draft[field])) ?? undefined] as const));
  return Object.fromEntries(entries.filter(([, problem]) => problem !== undefined)) as JiraProblems;
}

export type StatusTone = "neutral" | "info" | "ok";

export function statusTone(category: JiraStatusCategory): StatusTone {
  switch (category) {
    case "todo":
      return "neutral";
    case "in_progress":
      return "info";
    case "done":
      return "ok";
  }
}

export const issueRowLabel = (issue: Pick<JiraIssue, "key" | "summary" | "status">): string => `${issue.key} ${issue.summary}, ${issue.status}`;

export function chipTitle(key: string, lookup: JiraIssueLookup | undefined): string {
  if (lookup === undefined) return key;
  if (lookup.issue !== null) return `${key} · ${lookup.issue.summary} · ${lookup.issue.status}`;
  return lookup.failure === null ? `${key} · issue details unavailable` : `${key} · issue details unavailable: ${lookup.failure}`;
}

export function filterIssues(issues: readonly JiraIssue[], query: string): JiraIssue[] {
  const needle = query.trim().toLowerCase();
  if (needle === "") return [...issues];
  return issues.filter((issue) => [issue.key, issue.summary, issue.status, issue.project].some((text) => text.toLowerCase().includes(needle)));
}

/// The text a pull request is searched for issue keys in: its title and its source branch.
export const pullText = (pull: { title: string; source_ref: string }): string => `${pull.title}\n${pull.source_ref}`;

export const uniqueKeys = (lists: readonly (readonly string[])[]): string[] => [...new Set(lists.flat())];

export const connectionSubtitle = (connection: JiraConnection): string => `${jiraKindCard(connection.kind).title} · Connected as ${connection.display_name}`;

export function authMethodLabel(method: JiraAuthMethod): string {
  switch (method) {
    case "oauth_cloud":
      return "Atlassian OAuth";
    case "oauth_dc":
      return "Data Center OAuth";
    case "api_token":
      return "API token";
    case "pat":
      return "Personal access token";
  }
}

export function tokenNote(connection: JiraConnection): string {
  if (connection.auth_method === "oauth_cloud") {
    return connection.email
      ? `Signed in with Atlassian OAuth as ${connection.email} (refresh token in secure platform storage)`
      : "Signed in with Atlassian OAuth (refresh token in secure platform storage)";
  }
  if (connection.auth_method === "oauth_dc") {
    return "Signed in with Jira Data Center OAuth (refresh token in secure platform storage)";
  }
  if (connection.auth_method === "pat" || connection.kind === "data_center") {
    return "Personal access token, stored in the YForge database (unencrypted)";
  }
  return `API token for ${connection.email ?? "the account"}, stored in the YForge database (unencrypted)`;
}

export const projectsText = (connection: JiraConnection): string =>
  connection.projects.length === 0 ? "No projects visible to this account" : boundedList(connection.projects.map((project) => `${project.key} ${project.name}`), "projects", " · ");

export function loadingIssuesText(connections: readonly JiraConnection[]): string {
  const hosts = connections.map((connection) => connection.host);
  const named = hosts.length > 1 ? `${hosts.slice(0, -1).join(", ")} and ${hosts.at(-1)}` : (hosts[0] ?? "Jira");
  return `Loading issues from ${named}…`;
}

/// The host a typed site address points at, as the form shows it while connecting.
export const siteHost = (site: string): string => (site.trim().split("://").at(-1) ?? "").split("/")[0] ?? "";

export type JiraCloudSiteUrlResult = { ok: true; origin: string } | { ok: false; error: string };

const ATLASSIAN_CLOUD_HOST_RE = /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.atlassian\.net$/;
const UNSAFE_URL_CHARS_RE = /[\s\\\u0000-\u001f\u007f]/;

export function normalizeJiraCloudSiteUrl(raw: string): JiraCloudSiteUrlResult {
  const trimmed = raw.trim();
  if (trimmed === "") {
    return { ok: false, error: "Enter your Jira Cloud site URL, such as https://your-site.atlassian.net" };
  }
  if (UNSAFE_URL_CHARS_RE.test(trimmed)) {
    return { ok: false, error: "Enter a valid https://*.atlassian.net site URL" };
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, error: "Enter a valid https://*.atlassian.net site URL" };
  }
  if (parsed.protocol !== "https:") {
    return { ok: false, error: "Jira Cloud OAuth requires an https:// site URL" };
  }
  if (parsed.username !== "" || parsed.password !== "") {
    return { ok: false, error: "Site URL must not include a username or password" };
  }
  if (parsed.port !== "" && parsed.port !== "443") {
    return { ok: false, error: "Enter an https://*.atlassian.net site URL without a custom port" };
  }
  const host = parsed.hostname.toLowerCase();
  if (!ATLASSIAN_CLOUD_HOST_RE.test(host)) {
    return { ok: false, error: "Enter a Jira Cloud site URL like https://your-site.atlassian.net" };
  }
  return { ok: true, origin: parsed.origin };
}

export const DEFAULT_ATLASSIAN_OAUTH_PORT = 17492;

export function parseOAuthCallbackPort(raw: string): number | undefined {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) return undefined;
  const value = Number(trimmed);
  return Number.isInteger(value) && value >= 1024 && value <= 65535 ? value : undefined;
}

export function safeOAuthCallbackPort(port: number | null | undefined, fallback = DEFAULT_ATLASSIAN_OAUTH_PORT): number {
  return typeof port === "number" && Number.isInteger(port) && port >= 1024 && port <= 65535 ? port : fallback;
}

export const oauthCallbackUrl = (port: number): string => `http://127.0.0.1:${port}/oauth/callback`;

/// Jira writes its offset as +0000, which not every browser engine parses; add the colon first.
export function jiraEpochSeconds(timestamp: string): number | undefined {
  const parsed = Date.parse(timestamp.replace(/([+-]\d{2})(\d{2})$/, "$1:$2"));
  return Number.isNaN(parsed) ? undefined : Math.floor(parsed / 1000);
}

export function syncAgeText(epochSeconds: number | null | undefined, now: number): string {
  if (epochSeconds === null || epochSeconds === undefined || epochSeconds <= 0) return "Never synced";
  const delta = Math.max(0, now - epochSeconds);
  if (delta < 5) return "Synced just now";
  return `Synced ${relativeAge(epochSeconds, now)} ago`;
}

export type IssueFacts = { origin: string; assignee: string; updated: string };

export function issueFacts(issue: JiraIssue, connection: JiraConnection | undefined, now: number): IssueFacts {
  const project = connection?.projects.find((entry) => entry.key === issue.project)?.name;
  const updated = jiraEpochSeconds(issue.updated_at);
  const assignee = issue.assignee === null ? "Unassigned" : issue.assignee === connection?.display_name ? "Assigned to you" : `Assigned to ${issue.assignee}`;
  return {
    origin: [connection?.host, project ?? issue.project].filter((part) => part !== undefined).join(" · "),
    assignee,
    updated: updated === undefined ? "Update time unknown" : `Updated ${relativeAge(updated, now)} ago`,
  };
}

export function detailToIssue(detail: JiraIssueDetail): JiraIssue {
  return {
    key: detail.key,
    summary: detail.summary,
    status: detail.status,
    status_category: detail.status_category,
    issue_type: detail.issue_type,
    project: detail.project,
    assignee: detail.assignee,
    updated_at: detail.updated_at,
    web_url: detail.web_url,
    connection_id: detail.connection_id,
  };
}

export function outboxOpLabel(op: JiraOutboxOp): string {
  switch (op) {
    case "transition":
      return "Status change";
    case "add_comment":
      return "Add comment";
    case "edit_comment":
      return "Edit comment";
    case "delete_comment":
      return "Delete comment";
    case "assign":
      return "Assignee change";
  }
}

const escapeRegExp = (value: string): string => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

function issueKeyMatcher(issueKey: string): RegExp | undefined {
  const trimmed = issueKey.trim();
  if (trimmed === "") return undefined;
  return new RegExp(`(^|[^A-Za-z0-9])${escapeRegExp(trimmed)}(?![A-Za-z0-9])`, "i");
}

export function linkedBranchesForIssue(issueKey: string, branches: readonly string[]): string[] {
  const matcher = issueKeyMatcher(issueKey);
  if (matcher === undefined) return [];
  const seen = new Set<string>();
  const matched: string[] = [];
  for (const branch of branches) {
    if (!seen.has(branch) && matcher.test(branch)) {
      seen.add(branch);
      matched.push(branch);
    }
  }
  return matched;
}

export function linkedPullsForIssue(issueKey: string, pulls: readonly PullRequest[]): PullRequest[] {
  const matcher = issueKeyMatcher(issueKey);
  if (matcher === undefined) return [];
  return pulls.filter((pull) => matcher.test(pullText(pull)));
}

function slugifySummary(summary: string): string {
  const normalized = summary
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  if (normalized.length <= 48) return normalized;
  return normalized.slice(0, 48).replace(/-+$/g, "");
}

export function expandBranchTemplate(template: string, issue: Pick<JiraIssue, "key" | "summary">): string {
  const rawTemplate = template.trim() === "" ? "{key}-{slug}" : template.trim();
  const project = issue.key.split("-")[0] ?? issue.key;
  const slug = slugifySummary(issue.summary);
  const replaced = rawTemplate
    .replaceAll("{key}", issue.key)
    .replaceAll("{key_lower}", issue.key.toLowerCase())
    .replaceAll("{project}", project)
    .replaceAll("{project_lower}", project.toLowerCase())
    .replaceAll("{slug}", slug)
    .replaceAll("{summary}", slug);
  return replaced
    .replace(/\s+/g, "-")
    .replace(/\.{2,}/g, "-")
    .replace(/-{2,}/g, "-")
    .replace(/\/{2,}/g, "/")
    .replace(/\/-/g, "/")
    .replace(/-\//g, "/")
    .replace(/^[-/.]+|[-/.]+$/g, "");
}

export type BoardFilters = {
  query?: string;
  assignedToMe?: boolean;
  linkedToRepo?: boolean;
  backlogOnly?: boolean;
  currentUserName?: string | null;
  currentAccountId?: string | null;
  branches?: readonly string[];
  pulls?: readonly PullRequest[];
};

export type BoardColumnGroup = {
  name: string;
  statusIds: string[];
  issues: JiraIssueDetail[];
};

function matchesCurrentUser(
  issue: JiraIssueDetail,
  accountId: string | null | undefined,
  displayName: string | null | undefined,
): boolean {
  if (accountId && issue.assignee_id && issue.assignee_id === accountId) return true;
  if (displayName && issue.assignee && issue.assignee.toLowerCase() === displayName.toLowerCase()) return true;
  return false;
}

export function groupBoardIssues(snapshot: JiraBoardSnapshot, filters: BoardFilters): BoardColumnGroup[] {
  const needle = (filters.query ?? "").trim().toLowerCase();
  const branches = filters.branches ?? [];
  const pulls = filters.pulls ?? [];
  const accountId = filters.currentAccountId ?? snapshot.connection.account_id;
  const displayName = filters.currentUserName ?? snapshot.connection.display_name;

  const filtered = snapshot.issues.filter((issue) => {
    if (filters.backlogOnly === true && issue.sprint_id !== null) return false;
    if (filters.assignedToMe === true && !matchesCurrentUser(issue, accountId, displayName)) return false;
    if (
      filters.linkedToRepo === true &&
      linkedBranchesForIssue(issue.key, branches).length === 0 &&
      linkedPullsForIssue(issue.key, pulls).length === 0
    ) {
      return false;
    }
    if (needle !== "") {
      const haystack = [
        issue.key,
        issue.summary,
        issue.status,
        issue.project,
        issue.issue_type,
        issue.priority ?? "",
        issue.assignee ?? "",
        ...issue.labels,
      ];
      if (!haystack.some((text) => text.toLowerCase().includes(needle))) return false;
    }
    return true;
  });

  const configured = snapshot.selected_board?.columns ?? [];
  if (configured.length === 0) {
    const defaults: Array<{ name: string; category: JiraStatusCategory }> = [
      { name: "To Do", category: "todo" },
      { name: "In Progress", category: "in_progress" },
      { name: "Done", category: "done" },
    ];
    return defaults.map((column) => ({
      name: column.name,
      statusIds: [],
      issues: filtered.filter((issue) => issue.status_category === column.category),
    }));
  }

  const groups: BoardColumnGroup[] = configured.map((column) => ({
    name: column.name,
    statusIds: [...column.status_ids],
    issues: [],
  }));
  const unmatched: JiraIssueDetail[] = [];

  for (const issue of filtered) {
    const target =
      groups.find((group) => group.statusIds.includes(issue.status_id)) ??
      groups.find((group) => group.name.toLowerCase() === issue.status.toLowerCase());
    if (target !== undefined) target.issues.push(issue);
    else unmatched.push(issue);
  }

  if (unmatched.length > 0) {
    groups.push({ name: "Other", statusIds: [], issues: unmatched });
  }
  return groups;
}

export type AdfInline =
  | { type: "text"; text: string; strong?: boolean; em?: boolean; code?: boolean; strike?: boolean; href?: string }
  | { type: "hardBreak" }
  | { type: "mention"; text: string }
  | { type: "inlineCard"; url: string; label: string };

export type AdfBlock =
  | { type: "heading"; level: 1 | 2 | 3 | 4 | 5 | 6; inlines: AdfInline[] }
  | { type: "paragraph"; inlines: AdfInline[] }
  | { type: "bulletList"; items: AdfBlock[][] }
  | { type: "orderedList"; items: AdfBlock[][] }
  | { type: "codeBlock"; language?: string; text: string }
  | { type: "blockquote"; blocks: AdfBlock[] }
  | { type: "rule" };

type RawAdfMark = { type?: unknown; attrs?: Record<string, unknown> };
type RawAdfNode = { type?: unknown; text?: unknown; attrs?: Record<string, unknown>; marks?: unknown; content?: unknown };

const SAFE_URL = /^https?:\/\//i;

function safeHref(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return SAFE_URL.test(trimmed) ? trimmed : undefined;
}

function asNodeList(value: unknown): RawAdfNode[] {
  return Array.isArray(value) ? value.filter((item): item is RawAdfNode => typeof item === "object" && item !== null) : [];
}

function parseAdfInlines(nodes: RawAdfNode[]): AdfInline[] {
  const out: AdfInline[] = [];
  for (const node of nodes) {
    const type = typeof node.type === "string" ? node.type : "";
    if (type === "text" && typeof node.text === "string") {
      const marks = Array.isArray(node.marks) ? (node.marks as RawAdfMark[]) : [];
      const inline: Extract<AdfInline, { type: "text" }> = { type: "text", text: node.text };
      for (const mark of marks) {
        if (mark?.type === "strong") inline.strong = true;
        else if (mark?.type === "em") inline.em = true;
        else if (mark?.type === "code") inline.code = true;
        else if (mark?.type === "strike") inline.strike = true;
        else if (mark?.type === "link") {
          const href = safeHref(mark.attrs?.href);
          if (href !== undefined) inline.href = href;
        }
      }
      out.push(inline);
    } else if (type === "hardBreak") {
      out.push({ type: "hardBreak" });
    } else if (type === "mention") {
      const raw = typeof node.attrs?.text === "string" ? node.attrs.text : typeof node.attrs?.id === "string" ? node.attrs.id : "";
      if (raw !== "") out.push({ type: "mention", text: raw.startsWith("@") ? raw : `@${raw}` });
    } else if (type === "inlineCard") {
      const url = safeHref(node.attrs?.url);
      if (url !== undefined) out.push({ type: "inlineCard", url, label: url });
      else if (typeof node.attrs?.url === "string" && node.attrs.url.trim() !== "") {
        out.push({ type: "text", text: node.attrs.url.trim() });
      }
    } else if (type === "emoji") {
      const label = typeof node.attrs?.text === "string" ? node.attrs.text : typeof node.attrs?.shortName === "string" ? node.attrs.shortName : "";
      if (label !== "") out.push({ type: "text", text: label });
    } else if (type === "status") {
      const label = typeof node.attrs?.text === "string" ? node.attrs.text : "";
      if (label !== "") out.push({ type: "text", text: label, code: true });
    } else if (Array.isArray(node.content)) {
      out.push(...parseAdfInlines(asNodeList(node.content)));
    }
  }
  return out;
}

function collectPlainText(nodes: RawAdfNode[]): string {
  const parts: string[] = [];
  for (const node of nodes) {
    if (typeof node.text === "string") parts.push(node.text);
    else if (node.type === "hardBreak") parts.push("\n");
    else if (Array.isArray(node.content)) parts.push(collectPlainText(asNodeList(node.content)));
  }
  return parts.join("");
}

function parseAdfBlocks(nodes: RawAdfNode[]): AdfBlock[] {
  const blocks: AdfBlock[] = [];
  for (const node of nodes) {
    const type = typeof node.type === "string" ? node.type : "";
    const children = asNodeList(node.content);
    if (type === "paragraph") {
      const inlines = parseAdfInlines(children);
      if (inlines.length > 0) blocks.push({ type: "paragraph", inlines });
    } else if (type === "heading") {
      const rawLevel = typeof node.attrs?.level === "number" ? Math.round(node.attrs.level) : 2;
      const level = Math.min(6, Math.max(1, rawLevel)) as 1 | 2 | 3 | 4 | 5 | 6;
      const inlines = parseAdfInlines(children);
      if (inlines.length > 0) blocks.push({ type: "heading", level, inlines });
    } else if (type === "bulletList" || type === "orderedList") {
      const items = children
        .filter((child) => child.type === "listItem")
        .map((item) => parseAdfBlocks(asNodeList(item.content)))
        .filter((itemBlocks) => itemBlocks.length > 0);
      if (items.length > 0) blocks.push({ type, items });
    } else if (type === "codeBlock") {
      const language = typeof node.attrs?.language === "string" && node.attrs.language.trim() !== "" ? node.attrs.language.trim() : undefined;
      blocks.push({ type: "codeBlock", ...(language === undefined ? {} : { language }), text: collectPlainText(children) });
    } else if (type === "blockquote" || type === "panel") {
      const inner = parseAdfBlocks(children);
      if (inner.length > 0) blocks.push({ type: "blockquote", blocks: inner });
    } else if (type === "rule") {
      blocks.push({ type: "rule" });
    } else if (type === "table") {
      for (const row of children) {
        const cells = asNodeList(row.content);
        const rowText = cells.map((cell) => collectPlainText(asNodeList(cell.content)).trim()).filter((cell) => cell !== "").join(" | ");
        if (rowText !== "") blocks.push({ type: "paragraph", inlines: [{ type: "text", text: rowText }] });
      }
    } else if (children.length > 0) {
      blocks.push(...parseAdfBlocks(children));
    }
  }
  return blocks;
}

function fallbackParagraphs(fallbackText: string | null | undefined): AdfBlock[] {
  if (fallbackText === null || fallbackText === undefined) return [];
  const trimmed = fallbackText.trim();
  if (trimmed === "") return [];
  return trimmed
    .split(/\r?\n\s*\r?\n/)
    .map((chunk): AdfBlock => {
      const lines = chunk.split(/\r?\n/);
      const inlines: AdfInline[] = [];
      lines.forEach((line, index) => {
        if (index > 0) inlines.push({ type: "hardBreak" });
        inlines.push({ type: "text", text: line });
      });
      return { type: "paragraph", inlines };
    });
}

export function adfBlocks(adfJson: string | null | undefined, fallbackText: string | null | undefined): AdfBlock[] {
  if (typeof adfJson === "string" && adfJson.trim() !== "") {
    try {
      const parsed = JSON.parse(adfJson) as RawAdfNode;
      if (typeof parsed === "object" && parsed !== null && Array.isArray(parsed.content)) {
        const blocks = parseAdfBlocks(asNodeList(parsed.content));
        if (blocks.length > 0) return blocks;
      }
    } catch {
      // Malformed ADF falls back to plain text below.
    }
  }
  return fallbackParagraphs(fallbackText);
}
