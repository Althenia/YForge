import { keepPreviousData } from "@tanstack/solid-query";
import { client } from "../ipc/client";
import { jiraKeys } from "./queryKeys";

const FRESH_MS = 60_000;

export const jiraConnectionsOptions = () => ({ queryKey: jiraKeys.connections, queryFn: () => client.jiraConnectionsList() });

export const jiraIssuesOptions = (id: string) => ({ queryKey: jiraKeys.issues(id), queryFn: () => client.jiraMyIssues(id), staleTime: FRESH_MS });

export const issueKeysOptions = (texts: readonly string[], enabled: boolean) => ({
  queryKey: jiraKeys.keys(texts),
  queryFn: async (): Promise<Array<[string, string[]]>> => {
    const found = await client.jiraIssueKeys([...texts]);
    return texts.map((text, index) => [text, found[index] ?? []]);
  },
  enabled: enabled && texts.length > 0,
  staleTime: FRESH_MS,
  placeholderData: keepPreviousData,
});

export const issueLookupOptions = (keys: readonly string[]) => ({
  queryKey: jiraKeys.lookup(keys),
  queryFn: () => client.jiraIssuesLookup([...keys]),
  enabled: keys.length > 0,
  staleTime: FRESH_MS,
  placeholderData: keepPreviousData,
});

export const atlassianAccountsOptions = () => ({
  queryKey: jiraKeys.atlassianAccounts,
  queryFn: () => client.atlassianAccountsList(),
});

export const jiraOAuthOptions = () => ({
  queryKey: jiraKeys.oauthOptions,
  queryFn: () => client.atlassianOAuthOptions(),
  staleTime: FRESH_MS,
});

export const jiraRepoBindingOptions = (repoPath: string, enabled = true) => ({
  queryKey: jiraKeys.repoBinding(repoPath),
  queryFn: () => client.jiraRepoBindingGet(repoPath),
  enabled: enabled && repoPath.length > 0,
  staleTime: FRESH_MS,
});

export const jiraBoardsOptions = (connectionId: string, projectKey?: string | null, enabled = true) => ({
  queryKey: jiraKeys.boards(connectionId, projectKey),
  queryFn: () => client.jiraBoardsList(connectionId, projectKey ?? null, false),
  enabled: enabled && connectionId.length > 0,
  staleTime: FRESH_MS,
});

export const jiraBoardSnapshotOptions = (
  connectionId: string,
  boardId: number | null,
  sprintId?: number | null,
  enabled = true,
) => ({
  queryKey: jiraKeys.boardSnapshot(connectionId, boardId, sprintId),
  queryFn: () => client.jiraBoardSnapshot(connectionId, boardId, sprintId ?? null),
  enabled: enabled && connectionId.length > 0,
  staleTime: FRESH_MS,
  placeholderData: keepPreviousData,
});

export const jiraIssueDetailOptions = (connectionId: string, issueKey: string, enabled = true) => ({
  queryKey: jiraKeys.issueDetail(connectionId, issueKey),
  queryFn: () => client.jiraIssueGet(connectionId, issueKey, false),
  enabled: enabled && connectionId.length > 0 && issueKey.length > 0,
  staleTime: FRESH_MS,
});

export const jiraTransitionsOptions = (connectionId: string, issueKey: string, enabled = true) => ({
  queryKey: jiraKeys.transitions(connectionId, issueKey),
  queryFn: () => client.jiraIssueTransitions(connectionId, issueKey),
  enabled: enabled && connectionId.length > 0 && issueKey.length > 0,
  staleTime: FRESH_MS,
});

export const jiraAssignableUsersOptions = (connectionId: string, projectKey: string, enabled = true) => ({
  queryKey: jiraKeys.assignableUsers(connectionId, projectKey),
  queryFn: () => client.jiraAssignableUsers(connectionId, projectKey),
  enabled: enabled && connectionId.length > 0 && projectKey.length > 0,
  staleTime: FRESH_MS,
});

export const jiraOutboxOptions = (connectionId: string, issueKey?: string | null, enabled = true) => ({
  queryKey: jiraKeys.outbox(connectionId, issueKey),
  queryFn: () => client.jiraOutboxList(connectionId, issueKey ?? null),
  enabled: enabled && connectionId.length > 0,
});

export const jiraAccountsOptions = () => ({
  queryKey: jiraKeys.accounts,
  queryFn: () => client.jiraAccountsList(),
});

export const jiraIssueBranchesOptions = (repoPath: string, issueKey: string, enabled = true) => ({
  queryKey: jiraKeys.issueBranches(repoPath, issueKey),
  queryFn: () => client.jiraIssueBranches(repoPath, issueKey),
  enabled: enabled && repoPath.length > 0 && issueKey.length > 0,
  staleTime: FRESH_MS,
});

export const jiraDraftOptions = (connectionId: string, issueKey: string, kind: string, enabled = true) => ({
  queryKey: jiraKeys.draft(connectionId, issueKey, kind),
  queryFn: () => client.jiraDraftGet(connectionId, issueKey, kind),
  enabled: enabled && connectionId.length > 0 && issueKey.length > 0,
});
