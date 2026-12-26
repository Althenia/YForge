import { Match, Switch } from "solid-js";
import type { Composer } from "../state/composer";
import type { DiffTarget } from "../state/diffModel";
import type { FileViewTarget } from "../state/fileView";
import type { RepoActions } from "../state/repoActions";
import type { RepoSession } from "../state/repoSession";
import type { Selection } from "../state/selection";
import { ChangesInspector, createChangesView } from "./ChangesInspector";
import { CommitInspector, type MessageEditRequest } from "./CommitInspector";
import { OperationInspector } from "./OperationInspector";
import { JiraIssueInspector } from "./JiraIssueInspector";
import { PullRequestInspector } from "./PullRequestInspector";
import type { JiraSidebar } from "../state/jiraIssues";
import type { PlatformActions } from "../state/platformActions";
import { StashInspector } from "./StashInspector";

export function Inspector(props: {
  session: RepoSession;
  actions: RepoActions;
  platform: PlatformActions;
  jira?: JiraSidebar;
  composer: Composer;
  selection: Selection | undefined;
  editRequest?: MessageEditRequest;
  activeTarget: DiffTarget | undefined;
  onOpenDiff: (target: DiffTarget) => void;
  onViewFile: (target: FileViewTarget) => void;
  onSelectCommit: (sha: string) => void;
  onSelectPull?: (number: number) => void;
  onCommitted: (sha: string) => void;
}) {
  const changes = createChangesView();
  const commitSha = () => (props.selection?.kind === "commit" ? props.selection.sha : undefined);
  const pullNumber = () => (props.selection?.kind === "pull" ? props.selection.number : undefined);
  const issueKey = () => (props.selection?.kind === "issue" ? props.selection.key : undefined);
  const stash = () => {
    const current = props.selection;
    return current?.kind === "stash" ? props.session.snapshot().stashes.find((entry) => entry.sha === current.sha) : undefined;
  };
  return (
    <Switch
      fallback={
        <Switch
          fallback={
            <ChangesInspector
              view={changes}
              session={props.session}
              actions={props.actions}
              composer={props.composer}
              activeTarget={props.activeTarget}
              onOpenDiff={props.onOpenDiff}
              onCommitted={props.onCommitted}
            />
          }
        >
          <Match when={props.session.snapshot().operation !== null}>
            <OperationInspector session={props.session} actions={props.actions} activeTarget={props.activeTarget} onOpenDiff={props.onOpenDiff} />
          </Match>
        </Switch>
      }
    >
      <Match when={props.jira !== undefined ? issueKey() : undefined}>
        {(key) => {
          const issue = () => props.jira?.state.issues().find((entry) => entry.key === key() && (props.selection?.kind !== "issue" || !props.selection.connectionId || entry.connection_id === props.selection.connectionId));
          const connection = () => {
            const connections = props.jira?.state.connections() ?? [];
            const selectedId = props.selection?.kind === "issue" ? props.selection.connectionId : undefined;
            const bySelected = selectedId === undefined ? undefined : connections.find((entry) => entry.id === selectedId);
            if (bySelected !== undefined) return bySelected;
            const issueConnectionId = issue()?.connection_id;
            const byIssue = issueConnectionId === undefined ? undefined : connections.find((entry) => entry.id === issueConnectionId);
            if (byIssue !== undefined) return byIssue;
            const prefix = key().split("-")[0];
            const byProject = prefix ? connections.find((entry) => entry.projects.some((project) => project.key === prefix)) : undefined;
            if (byProject !== undefined) return byProject;
            return connections.find((entry) => entry.enabled);
          };
          const currentBranch = () => {
            const head = props.session.snapshot().head;
            return head.kind === "branch" ? head.name : undefined;
          };
          return (
            <JiraIssueInspector
              scope={props.session.scope}
              issueKey={key()}
              issue={issue()}
              connection={connection()}
              onOpen={(found) => props.jira?.openInBrowser(found)}
              repoPath={props.session.path}
              branches={props.session.snapshot().branches}
              remoteBranches={props.session.snapshot().remote_branches}
              currentBranch={currentBranch()}
              pulls={props.platform.pulls()}
              onCreateBranch={(found) => void props.actions.openCreateBranchFromIssue(found, { left: 240, top: 120 })}
              onCheckoutBranch={(branch) => props.actions.checkout({ kind: "local_branch", name: branch })}
              onCheckoutRemoteBranch={(branch) => props.actions.checkout({ kind: "remote_branch", name: branch })}
              onSelectPull={props.onSelectPull}
            />
          );
        }}
      </Match>
      <Match when={pullNumber()}>{(number) => <PullRequestInspector session={props.session} platform={props.platform} number={number()} />}</Match>
      <Match when={stash()}>
        {(entry) => <StashInspector session={props.session} stash={entry()} actions={props.actions} activeTarget={props.activeTarget} onOpenDiff={props.onOpenDiff} onViewFile={props.onViewFile} />}
      </Match>
      <Match when={commitSha()}>
        {(sha) => (
          <CommitInspector session={props.session} actions={props.actions} platform={props.platform} sha={sha()} editRequest={props.editRequest} activeTarget={props.activeTarget} onSelectPull={props.onSelectPull} onSelectCommit={props.onSelectCommit} onOpenDiff={props.onOpenDiff} onViewFile={props.onViewFile} />
        )}
      </Match>
    </Switch>
  );
}
