mod auth;
mod crash;
mod hooks_flow;
mod instance;
mod labels;
mod lsp;
pub mod menu;
mod open;
mod preview;
mod terminal;
mod tracking;
pub mod update;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager, Runtime, State};
use yforge_ai::{Ai, AiError, CachedStore, SecretStore, Selection, SqliteSecrets};
use yforge_core::{
    ActivityEntry, AiFeature, AiFeatureConfig, AiFeatureSummary, AiModelSelection, AiModelSettings,
    AiSignInEvent, AiSignInMethod, AiSignInStage, AmendInfo, AppInfo, AppSettings, AppUiPrefs,
    AtlassianAccount, AtlassianAccountSummary, AtlassianOAuthEvent, AtlassianOAuthOptions,
    AtlassianOAuthStage, AtlassianSignInResult, AuthReply, BatchOutcome, BlameRun,
    CachedPassphrases, CancelToken, ChangeArea, CheckoutOutcome, CheckoutTarget, CliInstall,
    CommitDetails, CommitDraft, ComposeGroup, ComposeProposal, ConflictFile, ConflictProposal,
    ConflictSide, CoreError, CrashRecord, CrashReport, CreatePull, DiffHunk, ErrorKind,
    ErrorPayload, Explanation, FileAtRevision, FileDiff, FileRevision, FolderRemoved, FolderScan,
    ForceLease, ForcePushPlan, GitHost, GitHostDraft, GitHostProblem, GitHostProvider,
    GitHostSignInEvent, GitHostSignInMethod, GitHostSignInOptions, GraphPage, GraphVisibility,
    Identity, IdentityField, IntegrationPreview, JiraAssignableUser, JiraAttachmentDownload,
    JiraBoard, JiraBoardSnapshot, JiraCloudConnectResult, JiraConnection, JiraIssueDraft,
    JiraIssueFull, JiraIssueList, JiraIssueLookup, JiraIssueUpdateInput, JiraKind, JiraOutboxItem,
    JiraRelatedBranch, JiraStatusCategory, JiraTransition, LaunchpadPulls, LostCommit, ManagedRepo,
    MatchedRepo, MergeMode, MessageEdit, ModelInfo, OperationKind, OperationOutcome,
    OperationProgress, PassphraseStore, Planned, PlatformConnection, PlatformKind,
    PlatformOAuthMethod, PlatformOAuthStage, PlatformSignInEvent, PrDetail, Progress,
    ProviderInput, ProviderKind, ProviderStatus, ProviderSummary, ProviderUpdate, PullList,
    PullMode, PullOutcome, PullReport, PullRequest, PushTarget, RebaseOutcome, RebasePlan,
    RebaseResult, RebaseStep, RecentRepo, RecentStatus, RecomposeGroup, RecomposePreview,
    RecomposeProposal, RecomposeResult, ReflogEntry, RemoteInfo, RepoAlias, RepoChanged,
    RepoJiraBinding, RepoRemoved, RepoSettings, RepoSnapshot, RepoUiPrefs, RepoWatcher,
    Repositories, Rescan, ResetMode, RevisionRange, ScannedFolder, SearchResult, Secrets,
    SnapshotChange, SnapshotInfo, SqlitePassphrases, SshKey, StashDetails, StashDraft,
    StashRestore, StashTarget, Submodule, SwitchStash, TabSession, TagDeletion, UrlIdentity,
    UsageRecord, WorktreeIntegration, WorktreeRemoval, WorktreeStatus,
};
use yforge_core::{
    BranchComparison, MergePrediction, MergePredictor, PullChecks, PullRequestDisclosure,
    PullRequestDraft,
};
use yforge_platform::{
    CustomAtlassianOAuth, GitHostAuth, GitHostRegistrations, JiraMcpAccountSummary, JiraMcpComment,
    JiraMcpConnectResult, JiraMcpIssue, JiraMcpIssueDetail, JiraMcpIssueEditInput, JiraMcpProject,
    JiraMcpRemoteLink, JiraMcpSearchResult, JiraMcpTransition, JiraMcpUser, NewConnection,
    NewJiraConnection, NewOAuthConnection, PlatformService, PrFilter,
};

use auth::{PromptRegistry, AUTH_TIMEOUT};
pub use crash::{install_panic_hook, note_repository};
pub use instance::{requested_path, second_instance, OPEN_PATH_REQUESTED_EVENT};
use labels::leaf;
use open::OpenWith;
use tracking::{execute, plain, unix_now, ActivityLog, AiRun, Draft, Track};

const REPO_ENV: &str = "YFORGE_REPO";
const DATA_DIR_ENV: &str = "YFORGE_DATA_DIR";
const REPO_CHANGED_EVENT: &str = "repo-changed";
const OPERATION_PROGRESS_EVENT: &str = "operation-progress";
const AI_SIGN_IN_EVENT: &str = "ai-sign-in";
const PLATFORM_SIGN_IN_EVENT: &str = "platform-sign-in";
const GIT_HOST_SIGN_IN_EVENT: &str = "git-host-sign-in";
const ATLASSIAN_OAUTH_STAGE_EVENT: &str = "atlassian-oauth-stage";
const LOST_COMMITS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

pub struct DataDir(pub PathBuf);

pub struct AiState(pub Ai);

pub struct PlatformState(pub Arc<PlatformService>);

pub struct GitHostState(pub Arc<GitHostAuth>);

pub type OpenUrl = Arc<dyn Fn(&str) + Send + Sync>;

pub struct BrowserOpener(pub OpenUrl);
struct PredictionState(Arc<MergePredictor>);

pub struct SshPassphrases(pub Arc<dyn PassphraseStore>);

struct WatchedRepo {
    _watcher: RepoWatcher,
    announced: Arc<Mutex<HashSet<String>>>,
}

#[derive(Default)]
struct WatchState(Mutex<HashMap<String, WatchedRepo>>);

fn canonical_watch_key(path: &str) -> String {
    if let Ok(root) = yforge_core::repository_root(Path::new(path)) {
        return root.to_string_lossy().into_owned();
    }
    std::fs::canonicalize(path)
        .map(|root| root.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_owned())
}

#[derive(Default)]
struct OperationRegistry(Mutex<HashMap<String, CancelToken>>);

impl OperationRegistry {
    fn register(&self, id: &str, token: CancelToken) -> Result<CancelToken, ErrorPayload> {
        let mut running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if running.contains_key(id) {
            return Err(ErrorPayload {
                kind: ErrorKind::InvalidRequest,
                message: format!("Invalid request: operation {id} is already running"),
                output: None,
            });
        }
        running.insert(id.to_owned(), token.clone());
        Ok(token)
    }

    fn finish(&self, id: &str) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
    }

    fn cancel(&self, id: &str) -> bool {
        match self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
        {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }
}

#[derive(Default)]
struct Operations {
    running: OperationRegistry,
    prompts: PromptRegistry,
}

struct Recorder<'a, R: Runtime> {
    app: AppHandle<R>,
    log: &'a ActivityLog,
}

struct Network<'a, R: Runtime> {
    recorder: Recorder<'a, R>,
    registry: &'a OperationRegistry,
    prompts: &'a PromptRegistry,
}

impl<R: Runtime> Network<'_, R> {
    async fn run<T, F>(
        &self,
        meta: Track,
        id: String,
        interactive: bool,
        summarize: impl FnOnce(&T) -> String + Send + 'static,
        task: F,
    ) -> Result<T, ErrorPayload>
    where
        T: Send + 'static,
        F: FnOnce(&CancelToken, &mut dyn FnMut(Progress)) -> Result<T, CoreError> + Send + 'static,
    {
        let operation = meta.operation.label();
        self.run_planned(
            meta,
            id,
            interactive,
            summarize,
            task,
            (
                || Ok(()),
                move |(), _| {
                    Ok(Planned::Unavailable(format!(
                        "{operation} has no safe undo"
                    )))
                },
            ),
        )
        .await
    }

    async fn run_planned<T, S, F>(
        &self,
        meta: Track,
        id: String,
        interactive: bool,
        summarize: impl FnOnce(&T) -> String + Send + 'static,
        task: F,
        (prepare, plan): (
            impl FnOnce() -> Result<S, CoreError> + Send + 'static,
            impl FnOnce(S, &T) -> Result<Planned, CoreError> + Send + 'static,
        ),
    ) -> Result<T, ErrorPayload>
    where
        T: Send + 'static,
        S: Send + 'static,
        F: FnOnce(&CancelToken, &mut dyn FnMut(Progress)) -> Result<T, CoreError> + Send + 'static,
    {
        let token = if interactive {
            CancelToken::with_auth(self.prompts.handler(
                self.recorder.app.clone(),
                id.clone(),
                AUTH_TIMEOUT,
            ))
        } else {
            CancelToken::new()
        };
        let dir = self.recorder.app.state::<DataDir>().0.clone();
        let repository = meta.repo.clone();
        let mut ssh = blocking(move || yforge_core::ssh_plan(&dir, Some(&repository))).await?;
        let platform = self.recorder.app.state::<PlatformState>().0.clone();
        let git_hosts = self.recorder.app.state::<GitHostState>().0.clone();
        let data_root = self.recorder.app.state::<DataDir>().0.clone();
        let mut https_credentials = git_hosts.https_credentials(&data_root).await;
        https_credentials.extend(platform.https_credentials(&data_root).await);
        ssh.https_credentials = https_credentials;
        log::debug!(
            "network id={id} repository_key_set={} app_key_set={} host_identities={}",
            ssh.repository_key.is_some(),
            ssh.app_key.is_some(),
            ssh.hosts.len()
        );
        let passphrases = self.recorder.app.state::<SshPassphrases>().0.clone();
        let token = self
            .registry
            .register(&id, token.with_ssh_plan(ssh).with_passphrases(passphrases))?;
        let announced = id.clone();
        let app = self.recorder.app.clone();
        let joined = tauri::async_runtime::spawn_blocking(move || {
            execute(
                &meta,
                summarize,
                prepare,
                || {
                    task(&token, &mut |progress| {
                        let payload = OperationProgress {
                            id: announced.clone(),
                            phase: progress.phase,
                            percent: progress.percent,
                        };
                        log::debug!(
                            "operation-progress id={} phase={:?} percent={:?}",
                            payload.id,
                            payload.phase,
                            payload.percent
                        );
                        if let Err(error) = app.emit(OPERATION_PROGRESS_EVENT, payload) {
                            log::warn!("could not emit {OPERATION_PROGRESS_EVENT}: {error}");
                        }
                    })
                },
                plan,
            )
        })
        .await;
        self.registry.finish(&id);
        let (result, draft) = joined.map_err(|error| ErrorPayload::internal(error.to_string()))?;
        self.recorder.log.record(&self.recorder.app, draft);
        result.map_err(ErrorPayload::from)
    }
}

impl<R: Runtime> Recorder<'_, R> {
    async fn tracked<T, S>(
        &self,
        meta: Track,
        summarize: impl FnOnce(&T) -> String + Send + 'static,
        prepare: impl FnOnce() -> Result<S, CoreError> + Send + 'static,
        run: impl FnOnce() -> Result<T, CoreError> + Send + 'static,
        plan: impl FnOnce(S, &T) -> Result<Planned, CoreError> + Send + 'static,
    ) -> Result<T, ErrorPayload>
    where
        T: Send + 'static,
        S: Send + 'static,
    {
        let (result, draft): (Result<T, CoreError>, Draft) =
            tauri::async_runtime::spawn_blocking(move || {
                execute(&meta, summarize, prepare, run, plan)
            })
            .await
            .map_err(|error| ErrorPayload::internal(error.to_string()))?;
        self.log.record(&self.app, draft);
        result.map_err(ErrorPayload::from)
    }

    async fn recorded<T>(
        &self,
        meta: Track,
        summarize: impl FnOnce(&T) -> String + Send + 'static,
        run: impl FnOnce() -> Result<T, CoreError> + Send + 'static,
    ) -> Result<T, ErrorPayload>
    where
        T: Send + 'static,
    {
        let (result, draft): (Result<T, CoreError>, Draft) =
            tauri::async_runtime::spawn_blocking(move || plain(&meta, summarize, run))
                .await
                .map_err(|error| ErrorPayload::internal(error.to_string()))?;
        self.log.record(&self.app, draft);
        result.map_err(ErrorPayload::from)
    }
}

fn track(repo: &str, operation: OperationKind, local: bool, toast: bool) -> Track {
    Track {
        repo: repo.to_owned(),
        operation,
        local,
        toast,
    }
}

fn counted(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

fn batch_summary(
    verb: &str,
    (one, many): (&str, &str),
    total: usize,
    outcome: &BatchOutcome,
) -> String {
    let noun = |count: usize| format!("{count} {}", if count == 1 { one } else { many });
    if outcome.failed.is_empty() {
        format!("{verb} {}", noun(outcome.done.len()))
    } else {
        format!(
            "{verb} {} of {} ({} failed)",
            outcome.done.len(),
            noun(total),
            outcome.failed.len()
        )
    }
}

fn short(sha: &str) -> String {
    sha.chars().take(7).collect()
}

fn checkout_label(target: &CheckoutTarget) -> String {
    match target {
        CheckoutTarget::LocalBranch { name }
        | CheckoutTarget::RemoteBranch { name }
        | CheckoutTarget::Tag { name } => name.clone(),
        CheckoutTarget::Commit { sha } => short(sha),
    }
}

async fn blocking<T, F>(task: F) -> Result<T, ErrorPayload>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, CoreError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|error| ErrorPayload::internal(error.to_string()))?
        .map_err(ErrorPayload::from)
}

fn choose_launch_path(
    repo_env: Option<OsString>,
    first_argument: Option<OsString>,
    current_dir: std::io::Result<PathBuf>,
    inside_repository: impl FnOnce(&Path) -> bool,
) -> Option<PathBuf> {
    let explicit = repo_env
        .filter(|value| !value.is_empty())
        .or(first_argument.filter(|value| !value.is_empty()));
    match explicit {
        Some(path) => Some(PathBuf::from(path)),
        None => current_dir
            .ok()
            .filter(|directory| inside_repository(directory)),
    }
}

fn log_outcome<T>(
    command: &str,
    result: &Result<T, ErrorPayload>,
    summary: impl FnOnce(&T) -> String,
) {
    match result {
        Ok(value) => log::debug!("{command} ok {}", summary(value)),
        Err(error) => log::debug!("{command} failed kind={:?}: {}", error.kind, error.message),
    }
}

fn hunk_label(hunk: &DiffHunk) -> String {
    format!(
        "-{},{} +{},{}",
        hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines
    )
}

fn integration_plan<T: 'static>(
    verb: &'static str,
    path: String,
    stopped: fn(&T) -> bool,
) -> impl FnOnce(yforge_core::RepoState, &T) -> Result<Planned, CoreError> + Send + 'static {
    move |before, outcome| {
        let after = yforge_core::capture_state(Path::new(&path))?;
        Ok(yforge_core::plan_integration(
            verb,
            &before,
            &after,
            stopped(outcome),
        ))
    }
}

fn state_of(
    path: &str,
) -> impl FnOnce() -> Result<yforge_core::RepoState, CoreError> + Send + 'static {
    let path = path.to_owned();
    move || yforge_core::capture_state(Path::new(&path))
}

fn conflicted(outcome: &OperationOutcome) -> bool {
    *outcome == OperationOutcome::Conflicts
}

fn stopped(result: &RebaseResult) -> bool {
    result.outcome != RebaseOutcome::Completed
}
fn recorder<'a, R: Runtime>(
    app: &AppHandle<R>,
    log: &'a State<'_, ActivityLog>,
) -> Recorder<'a, R> {
    Recorder {
        app: app.clone(),
        log: log.inner(),
    }
}

fn network<'a, R: Runtime>(
    app: &AppHandle<R>,
    log: &'a State<'_, ActivityLog>,
    operations: &'a State<'_, Operations>,
) -> Network<'a, R> {
    Network {
        recorder: recorder(app, log),
        registry: &operations.running,
        prompts: &operations.prompts,
    }
}

fn data_dir(state: &State<'_, DataDir>) -> PathBuf {
    state.0.clone()
}

#[tauri::command]
async fn app_info() -> Result<AppInfo, ErrorPayload> {
    blocking(|| yforge_core::app_info(env!("CARGO_PKG_VERSION"))).await
}

#[tauri::command]
async fn launch_path() -> Result<Option<String>, ErrorPayload> {
    let chosen = blocking(|| {
        Ok(choose_launch_path(
            std::env::var_os(REPO_ENV),
            std::env::args_os().nth(1),
            std::env::current_dir(),
            |directory| yforge_core::repository_root(directory).is_ok(),
        ))
    })
    .await?;
    match &chosen {
        Some(path) => log::debug!("launch_path {}", path.display()),
        None => log::debug!(
            "launch_path none: no {REPO_ENV} or argument, and the current directory is not inside a Git repository"
        ),
    }
    Ok(chosen.map(|path| path.to_string_lossy().into_owned()))
}

#[tauri::command]
async fn repo_open(path: String) -> Result<RepoSnapshot, ErrorPayload> {
    log::debug!("repo_open path={path}");
    note_repository(&path);
    let result = blocking(move || yforge_core::repo_snapshot(Path::new(&path))).await;
    log_outcome("repo_open", &result, |snapshot| {
        format!(
            "root={} files={} branches={} worktrees={}",
            snapshot.root,
            snapshot.files.len(),
            snapshot.branches.len(),
            snapshot.worktrees.len()
        )
    });
    result
}

#[tauri::command]
async fn repo_graph(
    path: String,
    offset: u32,
    limit: u32,
    visibility: Option<GraphVisibility>,
) -> Result<GraphPage, ErrorPayload> {
    log::debug!("repo_graph path={path} offset={offset} limit={limit} visibility={visibility:?}");
    let visibility = visibility.unwrap_or_default();
    let result = blocking(move || {
        yforge_core::graph_page(
            Path::new(&path),
            offset as usize,
            limit as usize,
            &visibility,
        )
    })
    .await;
    log_outcome("repo_graph", &result, |page| {
        format!("rows={} total={}", page.rows.len(), page.total)
    });
    result
}

#[tauri::command]
async fn graph_ref_row(
    path: String,
    name: String,
    visibility: GraphVisibility,
) -> Result<Option<u32>, ErrorPayload> {
    blocking(move || yforge_core::graph_ref_row(Path::new(&path), &name, &visibility)).await
}

#[tauri::command]
async fn search_commits(
    path: String,
    query: String,
    visibility: Option<GraphVisibility>,
) -> Result<SearchResult, ErrorPayload> {
    log::debug!(
        "search_commits path={path} query_chars={} visibility={visibility:?}",
        query.chars().count()
    );
    let visibility = visibility.unwrap_or_default();
    let result =
        blocking(move || yforge_core::search_commits(Path::new(&path), &query, &visibility)).await;
    log_outcome("search_commits", &result, |found| {
        format!("matches={} total={}", found.rows.len(), found.total)
    });
    result
}

#[tauri::command]
async fn diff_file(
    path: String,
    file: String,
    area: ChangeArea,
    ignore_whitespace: Option<bool>,
) -> Result<FileDiff, ErrorPayload> {
    log::debug!(
        "diff_file path={path} file={file} area={area:?} ignore_whitespace={ignore_whitespace:?}"
    );
    let ignore = ignore_whitespace.unwrap_or(false);
    let result =
        blocking(move || yforge_core::diff_file(Path::new(&path), &file, area, ignore)).await;
    log_outcome("diff_file", &result, |diff| {
        format!("hunks={} binary={}", diff.hunks.len(), diff.binary)
    });
    result
}

#[tauri::command]
async fn diff_numstat(path: String) -> Result<BTreeMap<String, [u32; 2]>, ErrorPayload> {
    log::debug!("diff_numstat path={path}");
    let result = blocking(move || yforge_core::diff_numstat(Path::new(&path))).await;
    log_outcome("diff_numstat", &result, |meters| {
        format!("files={}", meters.len())
    });
    result
}

#[tauri::command]
async fn stage_files<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    files: Vec<String>,
) -> Result<(), ErrorPayload> {
    log::debug!("stage_files path={path} files={files:?}");
    let count = files.len();
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::Stage, false, false),
            move |()| format!("Staged {}", counted(count, "file")),
            move || yforge_core::stage_files(Path::new(&target), &files),
        )
        .await;
    log_outcome("stage_files", &result, |()| String::new());
    result
}

#[tauri::command]
async fn unstage_files<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    files: Vec<String>,
) -> Result<(), ErrorPayload> {
    log::debug!("unstage_files path={path} files={files:?}");
    let count = files.len();
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::Unstage, false, false),
            move |()| format!("Unstaged {}", counted(count, "file")),
            move || yforge_core::unstage_files(Path::new(&target), &files),
        )
        .await;
    log_outcome("unstage_files", &result, |()| String::new());
    result
}

#[tauri::command]
async fn stage_all<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
) -> Result<(), ErrorPayload> {
    log::debug!("stage_all path={path}");
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::StageAll, false, false),
            |()| "Staged all changes".to_owned(),
            move || yforge_core::stage_all(Path::new(&target)),
        )
        .await;
    log_outcome("stage_all", &result, |()| String::new());
    result
}

#[tauri::command]
async fn unstage_all<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
) -> Result<(), ErrorPayload> {
    log::debug!("unstage_all path={path}");
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::UnstageAll, false, false),
            |()| "Unstaged all changes".to_owned(),
            move || yforge_core::unstage_all(Path::new(&target)),
        )
        .await;
    log_outcome("unstage_all", &result, |()| String::new());
    result
}

type Snapshot = Result<Vec<yforge_core::SnapshotFile>, String>;

fn discard_plan(
    path: String,
) -> impl FnOnce(Snapshot, &()) -> Result<Planned, CoreError> + Send + 'static {
    move |snapshot, ()| match snapshot {
        Ok(files) => yforge_core::plan_discard(Path::new(&path), files),
        Err(reason) => Ok(Planned::Unavailable(format!(
            "The discarded content could not be snapshotted: {reason}"
        ))),
    }
}

fn snapshot_of(
    path: &str,
    files: Vec<String>,
) -> impl FnOnce() -> Result<Snapshot, CoreError> + Send + 'static {
    let path = path.to_owned();
    move || {
        Ok(
            yforge_core::snapshot_files(Path::new(&path), &files)
                .map_err(|error| error.to_string()),
        )
    }
}

#[tauri::command]
async fn discard_files<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    files: Vec<String>,
) -> Result<(), ErrorPayload> {
    log::debug!("discard_files path={path} files={files:?}");
    let count = files.len();
    let target = path.clone();
    let listed = files.clone();
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::Discard, true, true),
            move |()| format!("Discarded changes in {}", counted(count, "file")),
            snapshot_of(&path, listed),
            move || yforge_core::discard_files(Path::new(&target), &files),
            discard_plan(path.clone()),
        )
        .await;
    log_outcome("discard_files", &result, |()| String::new());
    result
}

#[tauri::command]
async fn discard_staged_files<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    files: Vec<String>,
) -> Result<(), ErrorPayload> {
    log::debug!("discard_staged_files path={path} files={files:?}");
    let count = files.len();
    let target = path.clone();
    let listed = files.clone();
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::Discard, true, true),
            move |()| format!("Discarded staged changes in {}", counted(count, "file")),
            snapshot_of(&path, listed),
            move || yforge_core::discard_staged_files(Path::new(&target), &files),
            discard_plan(path.clone()),
        )
        .await;
    log_outcome("discard_staged_files", &result, |()| String::new());
    result
}

#[tauri::command]
async fn ignore_paths<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    files: Vec<String>,
    untrack: bool,
) -> Result<(), ErrorPayload> {
    log::debug!("ignore_paths path={path} files={files:?} untrack={untrack}");
    let count = files.len();
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::Ignore, false, false),
            move |()| format!("Ignored {}", counted(count, "file")),
            move || yforge_core::ignore_paths(Path::new(&target), &files, untrack),
        )
        .await;
    log_outcome("ignore_paths", &result, |()| String::new());
    result
}

#[tauri::command]
async fn stage_hunk<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    file: String,
    hunk: DiffHunk,
    ignore_whitespace: Option<bool>,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "stage_hunk path={path} file={file} hunk={} ignore_whitespace={ignore_whitespace:?}",
        hunk_label(&hunk)
    );
    let ignore = ignore_whitespace.unwrap_or(false);
    let target = path.clone();
    let name = file.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::StageHunk, false, false),
            move |()| format!("Staged a hunk of {name}"),
            move || yforge_core::stage_hunk(Path::new(&target), &file, &hunk, ignore),
        )
        .await;
    log_outcome("stage_hunk", &result, |()| String::new());
    result
}

#[tauri::command]
async fn unstage_hunk<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    file: String,
    hunk: DiffHunk,
    ignore_whitespace: Option<bool>,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "unstage_hunk path={path} file={file} hunk={} ignore_whitespace={ignore_whitespace:?}",
        hunk_label(&hunk)
    );
    let ignore = ignore_whitespace.unwrap_or(false);
    let target = path.clone();
    let name = file.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::UnstageHunk, false, false),
            move |()| format!("Unstaged a hunk of {name}"),
            move || yforge_core::unstage_hunk(Path::new(&target), &file, &hunk, ignore),
        )
        .await;
    log_outcome("unstage_hunk", &result, |()| String::new());
    result
}

#[tauri::command]
async fn discard_hunk<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    file: String,
    hunk: DiffHunk,
    ignore_whitespace: Option<bool>,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "discard_hunk path={path} file={file} hunk={} ignore_whitespace={ignore_whitespace:?}",
        hunk_label(&hunk)
    );
    let ignore = ignore_whitespace.unwrap_or(false);
    let target = path.clone();
    let name = leaf(&file).to_owned();
    let listed = vec![file.clone()];
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::DiscardHunk, true, true),
            move |()| format!("Discarded a hunk of {name}"),
            snapshot_of(&path, listed),
            move || yforge_core::discard_hunk(Path::new(&target), &file, &hunk, ignore),
            discard_plan(path.clone()),
        )
        .await;
    log_outcome("discard_hunk", &result, |()| String::new());
    result
}

fn skipped_hooks(names: &[String]) -> String {
    if names.is_empty() {
        String::new()
    } else {
        format!(", skipped optional hooks: {}", names.join(", "))
    }
}

#[tauri::command]
async fn commit<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    summary: String,
    description: String,
    amend: bool,
    skip_hooks: Vec<String>,
) -> Result<String, ErrorPayload> {
    log::debug!(
        "commit path={path} summary={summary:?} description_bytes={} amend={amend} skip_hooks={skip_hooks:?}",
        description.len()
    );
    let target = path.clone();
    let planned = path.clone();
    let skipped = skipped_hooks(&skip_hooks);
    let result = recorder(&app, &log)
        .tracked(
            track(
                &path,
                if amend {
                    OperationKind::Amend
                } else {
                    OperationKind::Commit
                },
                true,
                true,
            ),
            move |sha: &String| {
                format!(
                    "{} {}{skipped}",
                    if amend { "Amended" } else { "Committed" },
                    short(sha)
                )
            },
            state_of(&path),
            move || {
                yforge_core::commit(
                    Path::new(&target),
                    &summary,
                    &description,
                    amend,
                    &skip_hooks,
                )
            },
            move |before, _| {
                let after = yforge_core::capture_state(Path::new(&planned))?;
                Ok(yforge_core::plan_commit(&before, &after, amend))
            },
        )
        .await;
    log_outcome("commit", &result, |sha| format!("sha={sha}"));
    result
}

#[tauri::command]
async fn amend_info(path: String) -> Result<AmendInfo, ErrorPayload> {
    log::debug!("amend_info path={path}");
    let result = blocking(move || yforge_core::amend_info(Path::new(&path))).await;
    log_outcome("amend_info", &result, |info| {
        format!("sha={} pushed={}", info.sha, info.pushed)
    });
    result
}

#[tauri::command]
async fn commit_details(path: String, sha: String) -> Result<CommitDetails, ErrorPayload> {
    log::debug!("commit_details path={path} sha={sha}");
    let result = blocking(move || yforge_core::commit_details(Path::new(&path), &sha)).await;
    log_outcome("commit_details", &result, |details| {
        format!(
            "sha={} parents={} refs={} files={}",
            details.sha,
            details.parents.len(),
            details.refs.len(),
            details.files.len()
        )
    });
    result
}

#[tauri::command]
async fn revision_file_diff(
    path: String,
    base: String,
    head: String,
    file: String,
    ignore_whitespace: Option<bool>,
) -> Result<FileDiff, ErrorPayload> {
    log::debug!(
        "revision_file_diff path={path} base={base} head={head} file={file} ignore_whitespace={ignore_whitespace:?}"
    );
    let ignore = ignore_whitespace.unwrap_or(false);
    let result = blocking(move || {
        yforge_core::revision_file_diff(Path::new(&path), &base, &head, &file, ignore)
    })
    .await;
    log_outcome("revision_file_diff", &result, |diff| {
        format!("hunks={} binary={}", diff.hunks.len(), diff.binary)
    });
    result
}

#[tauri::command]
async fn commit_file_diff(
    path: String,
    sha: String,
    file: String,
    ignore_whitespace: Option<bool>,
) -> Result<FileDiff, ErrorPayload> {
    log::debug!(
        "commit_file_diff path={path} sha={sha} file={file} ignore_whitespace={ignore_whitespace:?}"
    );
    let ignore = ignore_whitespace.unwrap_or(false);
    let result =
        blocking(move || yforge_core::commit_file_diff(Path::new(&path), &sha, &file, ignore))
            .await;
    log_outcome("commit_file_diff", &result, |diff| {
        format!("hunks={} binary={}", diff.hunks.len(), diff.binary)
    });
    result
}

#[tauri::command]
async fn file_history(
    path: String,
    file: String,
    revision: Option<String>,
) -> Result<Vec<FileRevision>, ErrorPayload> {
    log::debug!("file_history path={path} file={file} revision={revision:?}");
    let result =
        blocking(move || yforge_core::file_history(Path::new(&path), &file, revision.as_deref()))
            .await;
    log_outcome("file_history", &result, |revisions| {
        format!("revisions={}", revisions.len())
    });
    result
}

#[tauri::command]
async fn tracked_files(path: String) -> Result<Vec<String>, ErrorPayload> {
    log::debug!("tracked_files path={path}");
    let result = blocking(move || yforge_core::tracked_files(Path::new(&path))).await;
    log_outcome("tracked_files", &result, |files| {
        format!("files={}", files.len())
    });
    result
}

#[tauri::command]
async fn commit_tree_paths(path: String, sha: String) -> Result<Vec<String>, ErrorPayload> {
    log::debug!("commit_tree_paths path={path} sha={sha}");
    let result = blocking(move || yforge_core::commit_tree_paths(Path::new(&path), &sha)).await;
    log_outcome("commit_tree_paths", &result, |paths| {
        format!("paths={}", paths.len())
    });
    result
}

#[tauri::command]
async fn file_blame(
    path: String,
    file: String,
    revision: Option<String>,
) -> Result<Vec<BlameRun>, ErrorPayload> {
    log::debug!("file_blame path={path} file={file} revision={revision:?}");
    let result =
        blocking(move || yforge_core::file_blame(Path::new(&path), &file, revision.as_deref()))
            .await;
    log_outcome("file_blame", &result, |runs| format!("runs={}", runs.len()));
    result
}

#[tauri::command]
async fn revert_hunk<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    sha: String,
    file: String,
    hunk: u32,
) -> Result<(), ErrorPayload> {
    log::debug!("revert_hunk path={path} sha={sha} file={file} hunk={hunk}");
    let target = path.clone();
    let planned = path.clone();
    let name = leaf(&file).to_owned();
    let commit = short(&sha);
    let listed = vec![file.clone()];
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::RevertHunk, true, true),
            move |()| format!("Reverted a hunk of {name} from {commit}"),
            snapshot_of(&path, listed),
            move || yforge_core::revert_hunk(Path::new(&target), &sha, &file, hunk),
            move |snapshot, ()| match snapshot {
                Ok(files) => yforge_core::plan_revert_hunk(Path::new(&planned), files),
                Err(reason) => Ok(Planned::Unavailable(format!(
                    "The reverted file could not be snapshotted: {reason}"
                ))),
            },
        )
        .await;
    log_outcome("revert_hunk", &result, |()| String::new());
    result
}

#[tauri::command]
async fn file_at_revision(
    path: String,
    file: String,
    rev: String,
) -> Result<FileAtRevision, ErrorPayload> {
    log::debug!("file_at_revision path={path} file={file} rev={rev}");
    let result =
        blocking(move || yforge_core::file_at_revision(Path::new(&path), &file, &rev)).await;
    log_outcome("file_at_revision", &result, |content| match content {
        FileAtRevision::Text { size, .. } => format!("text size={size}"),
        FileAtRevision::Binary { size } => format!("binary size={size}"),
    });
    result
}

#[tauri::command]
async fn worktree_files(path: String) -> Result<Vec<String>, ErrorPayload> {
    log::debug!("worktree_files path={path}");
    let result = blocking(move || yforge_core::worktree_files(Path::new(&path))).await;
    log_outcome("worktree_files", &result, |files| {
        format!("files={}", files.len())
    });
    result
}

#[tauri::command]
async fn file_editable(
    path: String,
    file: String,
) -> Result<yforge_core::EditableFile, ErrorPayload> {
    log::debug!("file_editable path={path} file={file}");
    let result = blocking(move || yforge_core::file_editable(Path::new(&path), &file)).await;
    log_outcome("file_editable", &result, |content| {
        format!("size={}", content.size)
    });
    result
}

#[tauri::command]
async fn file_create<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    file: String,
) -> Result<(), ErrorPayload> {
    log::debug!("file_create path={path} file={file}");
    let target = path.clone();
    let name = file.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::CreateFile, false, false),
            move |()| format!("Created {name}"),
            move || yforge_core::create_file(Path::new(&target), &file),
        )
        .await;
    log_outcome("file_create", &result, |()| String::new());
    result
}

#[tauri::command]
async fn file_save<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    file: String,
    text: String,
    eol: String,
) -> Result<(), ErrorPayload> {
    log::debug!("file_save path={path} file={file} bytes={}", text.len());
    let target = path.clone();
    let name = file.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::SaveFile, false, false),
            move |()| format!("Saved {name}"),
            move || yforge_core::file_save(Path::new(&target), &file, &text, &eol),
        )
        .await;
    log_outcome("file_save", &result, |()| String::new());
    result
}

#[tauri::command]
async fn file_delete<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    file: String,
) -> Result<(), ErrorPayload> {
    log::debug!("file_delete path={path} file={file}");
    let target = path.clone();
    let name = leaf(&file).to_owned();
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::DeleteFile, true, true),
            move |()| format!("Deleted {name}"),
            snapshot_of(&path, vec![file.clone()]),
            move || yforge_core::delete_file(Path::new(&target), &file),
            discard_plan(path.clone()),
        )
        .await;
    log_outcome("file_delete", &result, |()| String::new());
    result
}

#[tauri::command]
async fn discard_all<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
) -> Result<(), ErrorPayload> {
    log::debug!("discard_all path={path}");
    let target = path.clone();
    let prepared = path.clone();
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::DiscardAll, true, true),
            |()| "Discarded all changes".to_owned(),
            move || {
                let files = yforge_core::changed_paths(Path::new(&prepared))?;
                snapshot_of(&prepared, files)()
            },
            move || yforge_core::discard_all(Path::new(&target)),
            discard_plan(path.clone()),
        )
        .await;
    log_outcome("discard_all", &result, |()| String::new());
    result
}

#[tauri::command]
async fn patch_create<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    files: Option<Vec<String>>,
    destination: String,
) -> Result<(), ErrorPayload> {
    log::debug!("patch_create path={path} files={files:?} destination={destination}");
    let target = path.clone();
    let saved = destination.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::CreatePatch, false, true),
            move |()| labels::patch_created(&saved),
            move || {
                yforge_core::patch_create(
                    Path::new(&target),
                    files.as_deref(),
                    Path::new(&destination),
                )
            },
        )
        .await;
    log_outcome("patch_create", &result, |()| String::new());
    result
}

#[tauri::command]
async fn patch_apply<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    patch: String,
) -> Result<(), ErrorPayload> {
    log::debug!("patch_apply path={path} patch={patch}");
    let target = path.clone();
    let prepared = path.clone();
    let named = patch.clone();
    let checked = patch.clone();
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::ApplyPatch, true, true),
            move |()| labels::patch_applied(&named),
            move || {
                let files = yforge_core::patch_affected(Path::new(&prepared), Path::new(&checked))?;
                snapshot_of(&prepared, files)()
            },
            move || yforge_core::patch_apply(Path::new(&target), Path::new(&patch)),
            discard_plan(path.clone()),
        )
        .await;
    log_outcome("patch_apply", &result, |()| String::new());
    result
}

#[tauri::command]
async fn maintenance_run<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
) -> Result<(), ErrorPayload> {
    log::debug!("maintenance_run path={path} id={id}");
    let meta = track(&path, OperationKind::Maintenance, false, true);
    let result = network(&app, &log, &operations)
        .run(
            meta,
            id,
            false,
            |()| "Ran repository maintenance".to_owned(),
            move |cancel, progress| {
                yforge_core::maintenance_run(Path::new(&path), cancel, progress)
            },
        )
        .await;
    log_outcome("maintenance_run", &result, |()| String::new());
    result
}

#[tauri::command]
async fn stash_details(
    path: String,
    index: u32,
    sha: String,
) -> Result<StashDetails, ErrorPayload> {
    log::debug!("stash_details path={path} index={index} sha={sha}");
    let result = blocking(move || yforge_core::stash_details(Path::new(&path), index, &sha)).await;
    log_outcome("stash_details", &result, |details| {
        format!("files={}", details.files.len())
    });
    result
}

#[tauri::command]
async fn stash_file_diff(
    path: String,
    index: u32,
    sha: String,
    file: String,
    ignore_whitespace: Option<bool>,
) -> Result<FileDiff, ErrorPayload> {
    log::debug!(
        "stash_file_diff path={path} index={index} sha={sha} file={file} ignore_whitespace={ignore_whitespace:?}"
    );
    let ignore = ignore_whitespace.unwrap_or(false);
    let result = blocking(move || {
        yforge_core::stash_file_diff(Path::new(&path), index, &sha, &file, ignore)
    })
    .await;
    log_outcome("stash_file_diff", &result, |diff| {
        format!("hunks={} binary={}", diff.hunks.len(), diff.binary)
    });
    result
}

#[tauri::command]
async fn checkout<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    data: State<'_, DataDir>,
    path: String,
    target: CheckoutTarget,
    stash: bool,
    leave_stashed: Option<bool>,
) -> Result<CheckoutOutcome, ErrorPayload> {
    log::debug!(
        "checkout path={path} target={target:?} stash={stash} leave_stashed={leave_stashed:?}"
    );
    let leave_in = (stash && leave_stashed.unwrap_or(false)).then(|| data_dir(&data));
    let label = checkout_label(&target);
    let location = path.clone();
    let planned = path.clone();
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::Checkout, true, true),
            move |_: &CheckoutOutcome| format!("Switched to {label}"),
            {
                let path = path.clone();
                move || yforge_core::head_ref(Path::new(&path))
            },
            move || match &leave_in {
                Some(dir) => {
                    yforge_core::checkout_leaving_stash(Path::new(&location), &target, dir)
                }
                None => yforge_core::checkout(Path::new(&location), &target, stash),
            },
            move |before, outcome| {
                let after = yforge_core::head_ref(Path::new(&planned))?;
                let kept = matches!(
                    outcome.auto_stash,
                    yforge_core::AutoStash::Conflicts | yforge_core::AutoStash::Kept
                );
                Ok(yforge_core::plan_checkout(&before, &after, kept))
            },
        )
        .await;
    log_outcome("checkout", &result, |outcome| {
        format!("auto_stash={:?}", outcome.auto_stash)
    });
    result
}

#[tauri::command]
async fn check_branch_name(path: String, name: String) -> Result<String, ErrorPayload> {
    log::debug!("check_branch_name path={path} name={name:?}");
    let result = blocking(move || yforge_core::check_branch_name(Path::new(&path), &name)).await;
    log_outcome("check_branch_name", &result, |name| format!("name={name}"));
    result
}

#[tauri::command]
async fn resolve_start_point(path: String, start: String) -> Result<String, ErrorPayload> {
    log::debug!("resolve_start_point path={path} start={start}");
    let result = blocking(move || yforge_core::resolve_start_point(Path::new(&path), &start)).await;
    log_outcome("resolve_start_point", &result, |sha| format!("sha={sha}"));
    result
}

#[tauri::command]
async fn create_branch<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    name: String,
    at: Option<String>,
    checkout: bool,
) -> Result<(), ErrorPayload> {
    log::debug!("create_branch path={path} name={name} at={at:?} checkout={checkout}");
    let target = path.clone();
    let planned = path.clone();
    let (created, label) = (name.clone(), name.clone());
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::CreateBranch, true, true),
            move |()| format!("Created branch {label}"),
            {
                let path = path.clone();
                move || yforge_core::head_ref(Path::new(&path))
            },
            move || yforge_core::create_branch(Path::new(&target), &name, at.as_deref(), checkout),
            move |before, ()| {
                let tip = yforge_core::branch_snapshot(Path::new(&planned), &created)?
                    .map(|snapshot| snapshot.sha)
                    .unwrap_or_default();
                Ok(yforge_core::plan_branch_create(
                    &created, &tip, &before, checkout,
                ))
            },
        )
        .await;
    log_outcome("create_branch", &result, |()| String::new());
    result
}

#[tauri::command]
async fn rename_branch<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    from: String,
    to: String,
) -> Result<(), ErrorPayload> {
    log::debug!("rename_branch path={path} from={from} to={to}");
    let target = path.clone();
    let label = format!("Renamed branch {from} to {to}");
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::RenameBranch, true, true),
            move |()| label,
            move || yforge_core::rename_branch(Path::new(&target), &from, &to),
        )
        .await;
    log_outcome("rename_branch", &result, |()| String::new());
    result
}

#[tauri::command]
async fn branch_delete_preview(path: String, name: String) -> Result<RevisionRange, ErrorPayload> {
    log::debug!("branch_delete_preview path={path} name={name}");
    let result =
        blocking(move || yforge_core::branch_delete_preview(Path::new(&path), &name)).await;
    log_outcome("branch_delete_preview", &result, |lost| {
        format!("lost={}", lost.count)
    });
    result
}

#[tauri::command]
async fn delete_branch<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    name: String,
    force: bool,
) -> Result<(), ErrorPayload> {
    log::debug!("delete_branch path={path} name={name} force={force}");
    let target = path.clone();
    let (removed, label) = (name.clone(), name.clone());
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::DeleteBranch, true, true),
            move |()| format!("Deleted branch {label}"),
            {
                let (path, name) = (path.clone(), name.clone());
                move || yforge_core::branch_snapshot(Path::new(&path), &name)
            },
            move || yforge_core::delete_branch(Path::new(&target), &name, force),
            move |snapshot, ()| {
                Ok(match snapshot {
                    Some(snapshot) => yforge_core::plan_branch_delete(&removed, &snapshot),
                    None => {
                        Planned::Unavailable("The branch was not found before deleting".to_owned())
                    }
                })
            },
        )
        .await;
    log_outcome("delete_branch", &result, |()| String::new());
    result
}

#[tauri::command]
async fn delete_branches<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    names: Vec<String>,
    forced: Vec<String>,
) -> Result<BatchOutcome, ErrorPayload> {
    log::debug!(
        "delete_branches path={path} names={} forced={}",
        names.len(),
        forced.len()
    );
    let target = path.clone();
    let total = names.len();
    let requested = names.clone();
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::DeleteBranch, true, true),
            move |outcome: &BatchOutcome| {
                batch_summary("Deleted", ("branch", "branches"), total, outcome)
            },
            {
                let path = path.clone();
                move || {
                    requested
                        .into_iter()
                        .map(|name| {
                            let snapshot = yforge_core::branch_snapshot(Path::new(&path), &name)?;
                            Ok((name, snapshot))
                        })
                        .collect::<Result<Vec<_>, CoreError>>()
                }
            },
            move || yforge_core::delete_branches(Path::new(&target), &names, &forced),
            move |snapshots, outcome| {
                let deleted: Vec<_> = snapshots
                    .iter()
                    .filter(|(name, _)| outcome.done.contains(name))
                    .filter_map(|(name, snapshot)| Some((name.clone(), snapshot.as_ref()?)))
                    .collect();
                Ok(if deleted.is_empty() {
                    Planned::Unavailable("The branches were not found before deleting".to_owned())
                } else {
                    yforge_core::plan_branches_delete(&deleted)
                })
            },
        )
        .await;
    log_outcome("delete_branches", &result, |outcome| {
        format!(
            "done={} failed={}",
            outcome.done.len(),
            outcome.failed.len()
        )
    });
    result
}

#[tauri::command]
async fn stash_push<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    message: String,
    untracked: bool,
) -> Result<(), ErrorPayload> {
    log::debug!("stash_push path={path} message={message:?} untracked={untracked}");
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::Stash, true, true),
            |()| "Stashed changes".to_owned(),
            move || yforge_core::stash_push(Path::new(&target), &message, untracked),
        )
        .await;
    log_outcome("stash_push", &result, |()| String::new());
    result
}

#[tauri::command]
async fn stash_push_paths<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    message: String,
    untracked: bool,
    paths: Vec<String>,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "stash_push_paths path={path} message={message:?} untracked={untracked} paths={}",
        paths.len()
    );
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::Stash, true, true),
            |()| "Stashed changes".to_owned(),
            move || yforge_core::stash_push_paths(Path::new(&target), &message, untracked, &paths),
        )
        .await;
    log_outcome("stash_push_paths", &result, |()| String::new());
    result
}

async fn restore_stash<R: Runtime>(
    app: &AppHandle<R>,
    log: &State<'_, ActivityLog>,
    path: String,
    index: u32,
    sha: String,
    pop: bool,
) -> Result<StashRestore, ErrorPayload> {
    let target = path.clone();
    let planned = path.clone();
    let stash = sha.clone();
    let verb = if pop {
        OperationKind::PopStash
    } else {
        OperationKind::ApplyStash
    };
    recorder(app, log)
        .tracked(
            track(&path, verb, true, true),
            move |_: &StashRestore| {
                format!(
                    "{} stash@{{{index}}}",
                    if pop { "Popped" } else { "Applied" }
                )
            },
            state_of(&path),
            move || {
                if pop {
                    yforge_core::stash_pop(Path::new(&target), index, &sha)
                } else {
                    yforge_core::stash_apply(Path::new(&target), index, &sha)
                }
            },
            move |before, restore| {
                if *restore != StashRestore::Applied {
                    return Ok(Planned::Unavailable(
                        "The stash applied with conflicts; resolve them instead".to_owned(),
                    ));
                }
                yforge_core::plan_stash_restore(Path::new(&planned), &stash, pop, &before)
            },
        )
        .await
}

#[tauri::command]
async fn stash_apply<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    index: u32,
    sha: String,
) -> Result<StashRestore, ErrorPayload> {
    log::debug!("stash_apply path={path} index={index} sha={sha}");
    let result = restore_stash(&app, &log, path, index, sha, false).await;
    log_outcome("stash_apply", &result, |restore| format!("{restore:?}"));
    result
}

#[tauri::command]
async fn stash_pop<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    index: u32,
    sha: String,
) -> Result<StashRestore, ErrorPayload> {
    log::debug!("stash_pop path={path} index={index} sha={sha}");
    let result = restore_stash(&app, &log, path, index, sha, true).await;
    log_outcome("stash_pop", &result, |restore| format!("{restore:?}"));
    result
}

#[tauri::command]
async fn stash_drop<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    index: u32,
    sha: String,
) -> Result<(), ErrorPayload> {
    log::debug!("stash_drop path={path} index={index} sha={sha}");
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::DropStash, true, true),
            move |()| format!("Dropped stash@{{{index}}}"),
            move || yforge_core::stash_drop(Path::new(&target), index, &sha),
        )
        .await;
    log_outcome("stash_drop", &result, |()| String::new());
    result
}

#[tauri::command]
async fn drop_stashes<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    targets: Vec<StashTarget>,
) -> Result<BatchOutcome, ErrorPayload> {
    log::debug!("drop_stashes path={path} count={}", targets.len());
    let target = path.clone();
    let total = targets.len();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::DropStash, true, true),
            move |outcome: &BatchOutcome| {
                batch_summary("Dropped", ("stash", "stashes"), total, outcome)
            },
            move || yforge_core::drop_stashes(Path::new(&target), &targets),
        )
        .await;
    log_outcome("drop_stashes", &result, |outcome| {
        format!(
            "done={} failed={}",
            outcome.done.len(),
            outcome.failed.len()
        )
    });
    result
}

#[tauri::command]
async fn fetch<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    prune: bool,
    interactive: Option<bool>,
) -> Result<(), ErrorPayload> {
    log::debug!("fetch path={path} id={id} prune={prune} interactive={interactive:?}");
    let meta = track(&path, OperationKind::Fetch, false, false);
    let result = network(&app, &log, &operations)
        .run(
            meta,
            id,
            interactive.unwrap_or(true),
            |()| "Fetched all remotes".to_owned(),
            move |cancel, progress| yforge_core::fetch(Path::new(&path), prune, cancel, progress),
        )
        .await;
    log_outcome("fetch", &result, |()| String::new());
    result
}

#[tauri::command]
async fn pull<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    mode: PullMode,
) -> Result<PullOutcome, ErrorPayload> {
    log::debug!("pull path={path} id={id} mode={mode:?}");
    let meta = track(&path, OperationKind::Pull, false, true);
    let result = network(&app, &log, &operations)
        .run(
            meta,
            id,
            true,
            |outcome: &PullOutcome| labels::pulled(*outcome),
            move |cancel, progress| yforge_core::pull(Path::new(&path), mode, cancel, progress),
        )
        .await;
    log_outcome("pull", &result, |outcome| format!("{outcome:?}"));
    result
}

#[tauri::command]
async fn push<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
) -> Result<(), ErrorPayload> {
    log::debug!("push path={path} id={id}");
    let meta = track(&path, OperationKind::Push, false, true);
    let result = network(&app, &log, &operations)
        .run(
            meta,
            id,
            true,
            |()| "Pushed the current branch".to_owned(),
            move |cancel, progress| yforge_core::push(Path::new(&path), cancel, progress),
        )
        .await;
    log_outcome("push", &result, |()| String::new());
    result
}

#[tauri::command]
async fn publish<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    remote: String,
    branch: Option<String>,
) -> Result<(), ErrorPayload> {
    log::debug!("publish path={path} id={id} remote={remote} branch={branch:?}");
    let meta = track(&path, OperationKind::Publish, false, true);
    let label = match &branch {
        Some(name) => format!("Published {name} to {remote}"),
        None => format!("Published the branch to {remote}"),
    };
    let result = network(&app, &log, &operations)
        .run(
            meta,
            id,
            true,
            move |()| label,
            move |cancel, progress| {
                yforge_core::publish(
                    Path::new(&path),
                    &remote,
                    branch.as_deref(),
                    cancel,
                    progress,
                )
            },
        )
        .await;
    log_outcome("publish", &result, |()| String::new());
    result
}

#[tauri::command]
async fn push_plan(path: String) -> Result<ForcePushPlan, ErrorPayload> {
    log::debug!("push_plan path={path}");
    let result = blocking(move || yforge_core::push_plan(Path::new(&path))).await;
    log_outcome("push_plan", &result, |plan| {
        format!(
            "upstream={} expected={} replaced={}",
            plan.upstream, plan.lease.expected_sha, plan.replaced.count
        )
    });
    result
}

#[tauri::command]
async fn push_force<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    lease: ForceLease,
) -> Result<(), ErrorPayload> {
    log::debug!("push_force path={path} id={id} lease={lease:?}");
    let meta = track(&path, OperationKind::ForcePush, true, true);
    let label = format!("Force pushed {}", lease.branch);
    let planned = lease.clone();
    let result = network(&app, &log, &operations)
        .run_planned(
            meta,
            id,
            true,
            move |()| label,
            move |cancel, progress| {
                yforge_core::push_force(Path::new(&path), &lease, cancel, progress)
            },
            (
                || Ok(()),
                move |(), ()| Ok(yforge_core::plan_force_push(&planned, &planned.local_sha)),
            ),
        )
        .await;
    log_outcome("push_force", &result, |()| String::new());
    result
}

#[tauri::command]
fn operation_cancel(operations: State<'_, Operations>, id: String) -> bool {
    let found = operations.running.cancel(&id);
    operations.prompts.cancel_operation(&id);
    log::debug!("operation_cancel id={id} found={found}");
    found
}

#[tauri::command]
fn auth_respond(operations: State<'_, Operations>, id: String, reply: AuthReply) -> bool {
    let name = auth::reply_name(&reply);
    let delivered = operations.prompts.respond(&id, reply);
    log::debug!("auth_respond id={id} reply={name} delivered={delivered}");
    delivered
}

#[tauri::command]
async fn operation_continue<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    message: Option<String>,
) -> Result<OperationOutcome, ErrorPayload> {
    log::debug!("operation_continue path={path} message={message:?}");
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::Continue, true, true),
            |outcome: &OperationOutcome| {
                labels::stepped("Continued the operation", "Continue", conflicted(outcome))
            },
            move || yforge_core::operation_continue(Path::new(&target), message.as_deref()),
        )
        .await;
    log_outcome("operation_continue", &result, |outcome| {
        format!("{outcome:?}")
    });
    result
}

#[tauri::command]
async fn operation_skip<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
) -> Result<OperationOutcome, ErrorPayload> {
    log::debug!("operation_skip path={path}");
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::Skip, true, true),
            |outcome: &OperationOutcome| {
                labels::stepped("Skipped the step", "Skip", conflicted(outcome))
            },
            move || yforge_core::operation_skip(Path::new(&target)),
        )
        .await;
    log_outcome("operation_skip", &result, |outcome| format!("{outcome:?}"));
    result
}

#[tauri::command]
async fn operation_abort<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
) -> Result<(), ErrorPayload> {
    log::debug!("operation_abort path={path}");
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::Abort, true, true),
            |()| "Aborted the operation".to_owned(),
            move || yforge_core::operation_abort(Path::new(&target)),
        )
        .await;
    log_outcome("operation_abort", &result, |()| String::new());
    result
}

#[tauri::command]
async fn mark_resolved<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    files: Vec<String>,
) -> Result<(), ErrorPayload> {
    log::debug!("mark_resolved path={path} files={files:?}");
    let count = files.len();
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::MarkResolved, false, false),
            move |()| format!("Marked {} resolved", counted(count, "file")),
            move || yforge_core::mark_resolved(Path::new(&target), &files),
        )
        .await;
    log_outcome("mark_resolved", &result, |()| String::new());
    result
}

#[tauri::command]
async fn integration_preview(
    path: String,
    base: Option<String>,
    other: String,
) -> Result<IntegrationPreview, ErrorPayload> {
    log::debug!("integration_preview path={path} base={base:?} other={other}");
    let result = blocking(move || {
        yforge_core::integration_preview(Path::new(&path), base.as_deref(), &other)
    })
    .await;
    log_outcome("integration_preview", &result, |preview| {
        format!(
            "incoming={} outgoing={} fast_forward={}",
            preview.incoming.count, preview.outgoing.count, preview.fast_forward
        )
    });
    result
}

#[tauri::command]
async fn incoming_commits(path: String) -> Result<Vec<String>, ErrorPayload> {
    log::debug!("incoming_commits path={path}");
    let result = blocking(move || yforge_core::incoming_commits(Path::new(&path))).await;
    log_outcome("incoming_commits", &result, |commits| {
        format!("count={}", commits.len())
    });
    result
}

#[tauri::command]
async fn branch_comparison(
    path: String,
    source: String,
    target: String,
) -> Result<BranchComparison, ErrorPayload> {
    log::debug!("branch_comparison path={path} source={source} target={target}");
    let result =
        blocking(move || yforge_core::branch_comparison(Path::new(&path), &source, &target)).await;
    log_outcome("branch_comparison", &result, |comparison| {
        format!(
            "commits={} files={}",
            comparison.commits.len(),
            comparison.files
        )
    });
    result
}

#[tauri::command]
async fn pull_request_template(path: String) -> Result<Option<String>, ErrorPayload> {
    log::debug!("pull_request_template path={path}");
    let result = blocking(move || yforge_core::pull_request_template(Path::new(&path))).await;
    log_outcome("pull_request_template", &result, |template| {
        format!("found={}", template.is_some())
    });
    result
}

#[tauri::command]
async fn merge_prediction(
    operations: State<'_, Operations>,
    predictions: State<'_, PredictionState>,
    path: String,
    id: String,
    ours: String,
    theirs: String,
) -> Result<MergePrediction, ErrorPayload> {
    log::debug!("merge_prediction path={path} id={id} ours={ours} theirs={theirs}");
    let result = async {
        let token = operations.running.register(&id, CancelToken::new())?;
        let predictor = predictions.0.clone();
        let result =
            blocking(move || predictor.predict(Path::new(&path), &ours, &theirs, &token)).await;
        operations.running.finish(&id);
        result
    }
    .await;
    log_outcome("merge_prediction", &result, |prediction| {
        format!("conflicted={}", prediction.conflicted_files.len())
    });
    result
}

#[tauri::command]
async fn merge<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    source: String,
    mode: MergeMode,
) -> Result<OperationOutcome, ErrorPayload> {
    log::debug!("merge path={path} source={source} mode={mode:?}");
    let target = path.clone();
    let label = format!("Merged {source}");
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::Merge, true, true),
            move |_: &OperationOutcome| label,
            state_of(&path),
            move || yforge_core::merge(Path::new(&target), &source, mode),
            integration_plan("merge", path.clone(), conflicted),
        )
        .await;
    log_outcome("merge", &result, |outcome| format!("{outcome:?}"));
    result
}

#[tauri::command]
async fn rebase<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    onto: String,
) -> Result<OperationOutcome, ErrorPayload> {
    log::debug!("rebase path={path} onto={onto}");
    let target = path.clone();
    let label = format!("Rebased onto {onto}");
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::Rebase, true, true),
            move |_: &OperationOutcome| label,
            state_of(&path),
            move || yforge_core::rebase(Path::new(&target), &onto),
            integration_plan("rebase", path.clone(), conflicted),
        )
        .await;
    log_outcome("rebase", &result, |outcome| format!("{outcome:?}"));
    result
}

#[tauri::command]
async fn rebase_plan(path: String, base: String) -> Result<RebasePlan, ErrorPayload> {
    log::debug!("rebase_plan path={path} base={base}");
    let result = blocking(move || yforge_core::rebase_plan(Path::new(&path), &base)).await;
    log_outcome("rebase_plan", &result, |plan| {
        format!("commits={} pushed={}", plan.commits.len(), plan.pushed)
    });
    result
}

#[tauri::command]
async fn rebase_interactive<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    base: String,
    steps: Vec<RebaseStep>,
) -> Result<RebaseResult, ErrorPayload> {
    log::debug!(
        "rebase_interactive path={path} base={base} steps={}",
        steps.len()
    );
    let target = path.clone();
    let count = steps.len();
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::InteractiveRebase, true, true),
            move |result: &RebaseResult| {
                labels::rewritten(
                    &format!("Rewrote history with {}", counted(count, "step")),
                    "Rewrite",
                    result.outcome,
                )
            },
            state_of(&path),
            move || yforge_core::rebase_interactive(Path::new(&target), &base, &steps),
            integration_plan("interactive rebase", path.clone(), stopped),
        )
        .await;
    log_outcome("rebase_interactive", &result, |result| {
        format!("{:?} pushed={}", result.outcome, result.pushed)
    });
    result
}

#[tauri::command]
async fn author_edit_preview(
    path: String,
    shas: Vec<String>,
) -> Result<yforge_core::AuthorEditPlan, ErrorPayload> {
    blocking(move || yforge_core::author_edit_preview(Path::new(&path), &shas)).await
}

#[tauri::command]
async fn author_edit_apply<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    reviewed: yforge_core::AuthorEditPlan,
    name: String,
    email: String,
) -> Result<yforge_core::AuthorEditResult, ErrorPayload> {
    let target = path.clone();
    let count = reviewed.commits.len();
    let before = yforge_core::RepoState {
        head: Some(reviewed.tip.clone()),
        branch: reviewed
            .branch
            .strip_prefix("refs/heads/")
            .map(str::to_owned),
        clean: true,
    };
    recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::EditAuthor, true, true),
            move |_: &yforge_core::AuthorEditResult| {
                format!("Edited the author of {}", counted(count, "commit"))
            },
            move || Ok(before),
            move || yforge_core::author_edit_apply(Path::new(&target), &reviewed, &name, &email),
            |before, result| {
                let after = yforge_core::RepoState {
                    head: Some(result.tip.clone()),
                    ..before.clone()
                };
                Ok(yforge_core::plan_integration(
                    "edit author",
                    &before,
                    &after,
                    false,
                ))
            },
        )
        .await
}

#[tauri::command]
async fn squash_commits<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    shas: Vec<String>,
    message: String,
) -> Result<RebaseResult, ErrorPayload> {
    log::debug!("squash_commits path={path} shas={shas:?}");
    let target = path.clone();
    let count = shas.len();
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::SquashCommits, true, true),
            move |result: &RebaseResult| {
                labels::rewritten(
                    &format!("Squashed {}", counted(count, "commit")),
                    "Squash",
                    result.outcome,
                )
            },
            state_of(&path),
            move || yforge_core::squash_commits(Path::new(&target), &shas, &message),
            integration_plan("squash", path.clone(), stopped),
        )
        .await;
    log_outcome("squash_commits", &result, |result| {
        format!("{:?} pushed={}", result.outcome, result.pushed)
    });
    result
}

#[tauri::command]
async fn recompose_preview(path: String, base: String) -> Result<RecomposePreview, ErrorPayload> {
    log::debug!("recompose_preview path={path} base={base}");
    let result = blocking(move || yforge_core::recompose_preview(Path::new(&path), &base)).await;
    log_outcome("recompose_preview", &result, |preview| {
        format!("files={} pushed={}", preview.files.len(), preview.pushed)
    });
    result
}

#[tauri::command]
async fn recompose_apply<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    base: String,
    groups: Vec<RecomposeGroup>,
) -> Result<RecomposeResult, ErrorPayload> {
    log::debug!(
        "recompose_apply path={path} base={base} groups={}",
        groups.len()
    );
    let target = path.clone();
    let count = groups.len();
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::Recompose, true, true),
            move |result: &RecomposeResult| {
                format!(
                    "Recomposed into {} ending at {}",
                    counted(count, "commit"),
                    short(&result.head)
                )
            },
            state_of(&path),
            move || yforge_core::recompose_apply(Path::new(&target), &base, &groups),
            integration_plan("recompose", path.clone(), |_: &RecomposeResult| false),
        )
        .await;
    log_outcome("recompose_apply", &result, |result| {
        format!("head={} pushed={}", result.head, result.pushed)
    });
    result
}

#[tauri::command]
async fn fast_forward<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    branch: String,
    target: String,
) -> Result<(), ErrorPayload> {
    log::debug!("fast_forward path={path} branch={branch} target={target}");
    let location = path.clone();
    let label = format!("Fast-forwarded {branch} to {target}");
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::FastForward, true, true),
            move |()| label,
            state_of(&path),
            move || yforge_core::fast_forward(Path::new(&location), &branch, &target),
            integration_plan("fast-forward", path.clone(), |()| false),
        )
        .await;
    log_outcome("fast_forward", &result, |()| String::new());
    result
}

#[tauri::command]
async fn cherry_pick<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    sha: String,
    mainline: Option<u32>,
) -> Result<OperationOutcome, ErrorPayload> {
    log::debug!("cherry_pick path={path} sha={sha} mainline={mainline:?}");
    let target = path.clone();
    let label = format!("Cherry-picked {}", short(&sha));
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::CherryPick, true, true),
            move |_: &OperationOutcome| label,
            state_of(&path),
            move || yforge_core::cherry_pick(Path::new(&target), &sha, mainline),
            integration_plan("cherry-pick", path.clone(), conflicted),
        )
        .await;
    log_outcome("cherry_pick", &result, |outcome| format!("{outcome:?}"));
    result
}

#[tauri::command]
async fn revert<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    sha: String,
    mainline: Option<u32>,
) -> Result<OperationOutcome, ErrorPayload> {
    log::debug!("revert path={path} sha={sha} mainline={mainline:?}");
    let target = path.clone();
    let label = format!("Reverted {}", short(&sha));
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::Revert, true, true),
            move |_: &OperationOutcome| label,
            state_of(&path),
            move || yforge_core::revert(Path::new(&target), &sha, mainline),
            integration_plan("revert", path.clone(), conflicted),
        )
        .await;
    log_outcome("revert", &result, |outcome| format!("{outcome:?}"));
    result
}

#[tauri::command]
async fn reset<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    target: String,
    mode: ResetMode,
) -> Result<(), ErrorPayload> {
    log::debug!("reset path={path} target={target} mode={mode:?}");
    let location = path.clone();
    let planned = path.clone();
    let label = format!("Reset ({mode:?}) to {}", short(&target));
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::Reset, true, true),
            move |()| label,
            state_of(&path),
            move || yforge_core::reset(Path::new(&location), &target, mode),
            move |before, ()| {
                let after = yforge_core::capture_state(Path::new(&planned))?;
                Ok(yforge_core::plan_reset(&before, &after, mode))
            },
        )
        .await;
    log_outcome("reset", &result, |()| String::new());
    result
}

#[tauri::command]
async fn create_tag<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    name: String,
    at: Option<String>,
    message: Option<String>,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "create_tag path={path} name={name} at={at:?} annotated={}",
        message.is_some()
    );
    let target = path.clone();
    let label = format!("Created tag {name}");
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::CreateTag, true, true),
            move |()| label,
            move || {
                yforge_core::create_tag(
                    Path::new(&target),
                    &name,
                    at.as_deref(),
                    message.as_deref(),
                )
            },
        )
        .await;
    log_outcome("create_tag", &result, |()| String::new());
    result
}

#[tauri::command]
async fn move_tag<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    name: String,
    expected_oid: String,
    from: String,
    to: String,
) -> Result<(), ErrorPayload> {
    let target = path.clone();
    let label = format!("Moved tag {name}");
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::MoveTag, true, true),
            move |()| label,
            move || yforge_core::move_tag(Path::new(&target), &name, &expected_oid, &from, &to),
        )
        .await;
    log_outcome("move_tag", &result, |()| String::new());
    result
}

#[tauri::command]
async fn delete_tag<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    name: String,
) -> Result<(), ErrorPayload> {
    log::debug!("delete_tag path={path} name={name}");
    let target = path.clone();
    let label = format!("Deleted tag {name}");
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::DeleteTag, true, true),
            move |()| label,
            move || yforge_core::delete_tag(Path::new(&target), &name),
        )
        .await;
    log_outcome("delete_tag", &result, |()| String::new());
    result
}

#[tauri::command]
async fn delete_tags<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    names: Vec<String>,
) -> Result<BatchOutcome, ErrorPayload> {
    log::debug!("delete_tags path={path} count={}", names.len());
    let target = path.clone();
    let total = names.len();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::DeleteTag, true, true),
            move |outcome: &BatchOutcome| batch_summary("Deleted", ("tag", "tags"), total, outcome),
            move || yforge_core::delete_tags(Path::new(&target), &names),
        )
        .await;
    log_outcome("delete_tags", &result, |outcome| {
        format!(
            "done={} failed={}",
            outcome.done.len(),
            outcome.failed.len()
        )
    });
    result
}

#[tauri::command]
async fn push_tag<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    remote: String,
    name: String,
) -> Result<(), ErrorPayload> {
    log::debug!("push_tag path={path} id={id} remote={remote} name={name}");
    let meta = track(&path, OperationKind::PushTag, false, true);
    let label = format!("Pushed tag {name} to {remote}");
    let result = network(&app, &log, &operations)
        .run(
            meta,
            id,
            true,
            move |()| label,
            move |cancel, progress| {
                yforge_core::push_tag(Path::new(&path), &remote, &name, cancel, progress)
            },
        )
        .await;
    log_outcome("push_tag", &result, |()| String::new());
    result
}

#[tauri::command]
async fn force_push_tag<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    remote: String,
    name: String,
) -> Result<(), ErrorPayload> {
    log::debug!("force_push_tag path={path} id={id} remote={remote} name={name}");
    let meta = track(&path, OperationKind::ForcePushTag, false, true);
    let label = format!("Force-pushed tag {name} to {remote}");
    let result = network(&app, &log, &operations)
        .run(
            meta,
            id,
            true,
            move |()| label,
            move |cancel, progress| {
                yforge_core::force_push_tag(Path::new(&path), &remote, &name, cancel, progress)
            },
        )
        .await;
    log_outcome("force_push_tag", &result, |()| String::new());
    result
}

#[tauri::command]
async fn delete_remote_tag<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    remote: String,
    name: String,
) -> Result<(), ErrorPayload> {
    log::debug!("delete_remote_tag path={path} id={id} remote={remote} name={name}");
    let meta = track(&path, OperationKind::DeleteRemoteTag, false, true);
    let label = format!("Deleted tag {name} from {remote}");
    let result = network(&app, &log, &operations)
        .run(
            meta,
            id,
            true,
            move |()| label,
            move |cancel, progress| {
                yforge_core::delete_remote_tag(Path::new(&path), &remote, &name, cancel, progress)
            },
        )
        .await;
    log_outcome("delete_remote_tag", &result, |()| String::new());
    result
}

#[tauri::command]
async fn delete_tag_everywhere<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    remote: String,
    name: String,
) -> Result<TagDeletion, ErrorPayload> {
    log::debug!("delete_tag_everywhere path={path} id={id} remote={remote} name={name}");
    let meta = track(&path, OperationKind::DeleteTag, false, true);
    let label = name.clone();
    let result = network(&app, &log, &operations)
        .run(
            meta,
            id,
            true,
            move |outcome: &TagDeletion| labels::tag_deleted(&label, outcome),
            move |cancel, progress| {
                yforge_core::delete_tag_everywhere(
                    Path::new(&path),
                    &name,
                    &remote,
                    cancel,
                    progress,
                )
            },
        )
        .await;
    log_outcome("delete_tag_everywhere", &result, |outcome| {
        format!("{outcome:?}")
    });
    result
}

#[tauri::command]
async fn conflict_file(path: String, file: String) -> Result<ConflictFile, ErrorPayload> {
    log::debug!("conflict_file path={path} file={file}");
    let result = blocking(move || yforge_core::conflict_file(Path::new(&path), &file)).await;
    log_outcome("conflict_file", &result, |conflict| {
        format!(
            "segments={} binary={} eol={:?}",
            conflict.segments.len(),
            conflict.binary,
            conflict.eol
        )
    });
    result
}

#[tauri::command]
async fn conflict_resolve<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    file: String,
    content: String,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "conflict_resolve path={path} file={file} content_bytes={}",
        content.len()
    );
    let target = path.clone();
    let name = file.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::ResolveConflict, false, false),
            move |()| format!("Resolved {name}"),
            move || yforge_core::conflict_resolve(Path::new(&target), &file, &content),
        )
        .await;
    log_outcome("conflict_resolve", &result, |()| String::new());
    result
}

#[tauri::command]
async fn conflict_take_side<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    file: String,
    side: ConflictSide,
) -> Result<(), ErrorPayload> {
    log::debug!("conflict_take_side path={path} file={file} side={side:?}");
    let target = path.clone();
    let name = file.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::TakeSide, false, false),
            move |()| format!("Took a side of {name}"),
            move || yforge_core::conflict_take_side(Path::new(&target), &file, side),
        )
        .await;
    log_outcome("conflict_take_side", &result, |()| String::new());
    result
}

#[tauri::command]
async fn conflict_reset<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    file: String,
) -> Result<(), ErrorPayload> {
    log::debug!("conflict_reset path={path} file={file}");
    let target = path.clone();
    let name = file.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::ResetConflict, false, false),
            move |()| format!("Reset {name}"),
            move || yforge_core::conflict_reset(Path::new(&target), &file),
        )
        .await;
    log_outcome("conflict_reset", &result, |()| String::new());
    result
}

#[tauri::command]
async fn repo_watch<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, WatchState>,
    path: String,
) -> Result<(), ErrorPayload> {
    log::debug!("repo_watch path={path}");
    let key = canonical_watch_key(&path);
    {
        let watched = state.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = watched.get(&key) {
            entry
                .announced
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(path.clone());
            return Ok(());
        }
    }
    let announced: Arc<Mutex<HashSet<String>>> =
        Arc::new(Mutex::new(HashSet::from([path.clone()])));
    let announced_in_callback = announced.clone();
    let app_in_callback = app.clone();
    let watched_path = path.clone();
    let result = blocking(move || {
        yforge_core::watch_repo(Path::new(&watched_path), move || {
            let paths: Vec<String> = announced_in_callback
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .cloned()
                .collect();
            for announced_path in paths {
                let payload = RepoChanged {
                    path: announced_path,
                };
                log::debug!("repo-changed path={}", payload.path);
                if let Err(error) = app_in_callback.emit(REPO_CHANGED_EVENT, payload) {
                    log::warn!("could not emit {REPO_CHANGED_EVENT}: {error}");
                }
            }
        })
    })
    .await;
    log_outcome("repo_watch", &result, |_| String::new());
    let watcher = result?;
    let mut watched = state.0.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(entry) = watched.get(&key) {
        entry
            .announced
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(path);
        return Ok(());
    }
    watched.insert(
        key,
        WatchedRepo {
            _watcher: watcher,
            announced,
        },
    );
    Ok(())
}

#[tauri::command]
fn repo_unwatch(state: State<'_, WatchState>, path: String) -> Result<(), ErrorPayload> {
    log::debug!("repo_unwatch path={path}");
    let key = canonical_watch_key(&path);
    let mut watched = state.0.lock().unwrap_or_else(PoisonError::into_inner);
    let target_key = if watched.contains_key(&key) {
        Some(key)
    } else {
        watched
            .iter()
            .find(|(_, entry)| {
                entry
                    .announced
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(&path)
            })
            .map(|(key, _)| key.clone())
    };
    if let Some(target_key) = target_key {
        let remove_entry = if let Some(entry) = watched.get(&target_key) {
            let mut announced = entry
                .announced
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            announced.remove(&path);
            announced.is_empty()
        } else {
            false
        };
        if remove_entry {
            watched.remove(&target_key);
        }
    }
    Ok(())
}

#[tauri::command]
async fn clone_repo<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    id: String,
    url: String,
    destination: String,
    options: yforge_core::CloneOptions,
) -> Result<String, ErrorPayload> {
    log::debug!(
        "clone_repo id={id} url={} destination={destination} shallow={} sparse={}",
        yforge_core::redact(&url),
        options.shallow,
        options.sparse
    );
    let meta = track(&destination, OperationKind::Clone, false, false);
    let label = format!("Cloned into {destination}");
    let result = network(&app, &log, &operations)
        .run(
            meta,
            id,
            true,
            move |_: &String| label,
            move |cancel, progress| {
                yforge_core::clone_repository(
                    &url,
                    Path::new(&destination),
                    &options,
                    cancel,
                    progress,
                )
            },
        )
        .await;
    log_outcome("clone_repo", &result, |root| format!("root={root}"));
    result
}

#[tauri::command]
async fn init_repo<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    data: State<'_, DataDir>,
    path: String,
    object_format: Option<yforge_core::ObjectFormat>,
) -> Result<String, ErrorPayload> {
    log::debug!("init_repo path={path} object_format={object_format:?}");
    let dir = data_dir(&data);
    let label = format!("Initialized a repository in {path}");
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::Initialize, false, false),
            move |_: &String| label,
            move || {
                let settings = yforge_core::load_settings(&dir)?;
                yforge_core::init_repository(
                    Path::new(&target),
                    &settings.default_branch,
                    object_format,
                )
            },
        )
        .await;
    log_outcome("init_repo", &result, |root| format!("root={root}"));
    result
}

#[tauri::command]
async fn settings_load(data: State<'_, DataDir>) -> Result<AppSettings, ErrorPayload> {
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::load_settings(&dir)).await;
    log_outcome("settings_load", &result, |settings| format!("{settings:?}"));
    result
}

#[tauri::command]
async fn settings_save(
    data: State<'_, DataDir>,
    settings: AppSettings,
) -> Result<AppSettings, ErrorPayload> {
    log::debug!("settings_save {settings:?}");
    let dir = data_dir(&data);
    let result = blocking(move || {
        yforge_core::save_settings(&dir, &settings)?;
        yforge_core::load_settings(&dir)
    })
    .await;
    log_outcome("settings_save", &result, |_| String::new());
    result
}

#[tauri::command]
async fn repo_settings_load(
    data: State<'_, DataDir>,
    path: String,
) -> Result<RepoSettings, ErrorPayload> {
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::load_repo_settings(&dir, &path)).await;
    log_outcome("repo_settings_load", &result, |settings| {
        format!("{settings:?}")
    });
    result
}

#[tauri::command]
async fn repo_settings_save(
    data: State<'_, DataDir>,
    path: String,
    settings: RepoSettings,
) -> Result<(), ErrorPayload> {
    log::debug!("repo_settings_save path={path} {settings:?}");
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::save_repo_settings(&dir, &path, &settings)).await;
    log_outcome("repo_settings_save", &result, |()| String::new());
    result
}

#[tauri::command]
async fn repo_ui_prefs_load(
    data: State<'_, DataDir>,
    path: String,
) -> Result<RepoUiPrefs, ErrorPayload> {
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::repo_ui_prefs_load(&dir, &path)).await;
    log_outcome("repo_ui_prefs_load", &result, |prefs| {
        format!(
            "columns={} folders={}",
            prefs.columns.len(),
            prefs.collapsed_folders.len()
        )
    });
    result
}

#[tauri::command]
async fn repo_ui_prefs_save(
    data: State<'_, DataDir>,
    path: String,
    prefs: RepoUiPrefs,
) -> Result<(), ErrorPayload> {
    log::debug!("repo_ui_prefs_save path={path}");
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::repo_ui_prefs_save(&dir, &path, &prefs)).await;
    log_outcome("repo_ui_prefs_save", &result, |()| String::new());
    result
}

#[tauri::command]
async fn app_ui_prefs_load(data: State<'_, DataDir>) -> Result<AppUiPrefs, ErrorPayload> {
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::app_ui_prefs_load(&dir)).await;
    log_outcome("app_ui_prefs_load", &result, |prefs| {
        format!("recents={}", prefs.palette_recents.len())
    });
    result
}

#[tauri::command]
async fn app_ui_prefs_save(
    data: State<'_, DataDir>,
    prefs: AppUiPrefs,
) -> Result<(), ErrorPayload> {
    log::debug!("app_ui_prefs_save recents={}", prefs.palette_recents.len());
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::app_ui_prefs_save(&dir, &prefs)).await;
    log_outcome("app_ui_prefs_save", &result, |()| String::new());
    result
}

#[tauri::command]
async fn cli_install() -> Result<CliInstall, ErrorPayload> {
    log::debug!("cli_install");
    let result = blocking(|| {
        let home = std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .ok_or_else(|| CoreError::InvalidRequest {
                detail: "HOME is not set, so the command cannot be installed".to_owned(),
            })?;
        let executable = std::env::current_exe().map_err(|error| CoreError::InvalidRequest {
            detail: format!("cannot locate the YForge executable: {error}"),
        })?;
        yforge_core::install_cli(&Path::new(&home).join(".local/bin"), &executable)
    })
    .await;
    log_outcome("cli_install", &result, |installed| {
        format!("path={} replaced={}", installed.path, installed.replaced)
    });
    result
}

#[tauri::command]
async fn provider_field_problem(
    kind: ProviderKind,
    field: String,
    value: String,
) -> Result<Option<String>, ErrorPayload> {
    let result =
        blocking(move || Ok::<_, CoreError>(yforge_ai::field_problem(kind, &field, &value))).await;
    log_outcome("provider_field_problem", &result, |problem| {
        format!("problem={}", problem.is_some())
    });
    result
}

#[tauri::command]
async fn connection_field_problem(
    field: String,
    value: String,
) -> Result<Option<String>, ErrorPayload> {
    let result = blocking(move || {
        Ok::<_, CoreError>(yforge_platform::connection_field_problem(&field, &value))
    })
    .await;
    log_outcome("connection_field_problem", &result, |problem| {
        format!("problem={}", problem.is_some())
    });
    result
}

#[tauri::command]
async fn avatar_url(email: String) -> Result<Option<String>, ErrorPayload> {
    let result = blocking(move || Ok::<_, CoreError>(yforge_core::gravatar_url(&email))).await;
    log_outcome("avatar_url", &result, |url| {
        format!("resolved={}", url.is_some())
    });
    result
}

#[tauri::command]
async fn avatar_initial(name: String) -> Result<String, ErrorPayload> {
    let result = blocking(move || Ok::<_, CoreError>(yforge_core::initial_of(&name))).await;
    log_outcome("avatar_initial", &result, |initial| initial.clone());
    result
}

#[tauri::command]
async fn identity_read(path: Option<String>) -> Result<Identity, ErrorPayload> {
    log::debug!("identity_read path={path:?}");
    let result = blocking(move || yforge_core::read_identity(path.as_deref().map(Path::new))).await;
    log_outcome("identity_read", &result, |identity| {
        format!(
            "name={:?} email={:?}",
            identity.name.source, identity.email.source
        )
    });
    result
}

#[tauri::command]
async fn identity_write<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: Option<String>,
    field: IdentityField,
    value: Option<String>,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "identity_write path={path:?} field={field:?} set={}",
        value.is_some()
    );
    let repo = path.clone().unwrap_or_default();
    let result = recorder(&app, &log)
        .recorded(
            track(&repo, OperationKind::SetIdentity, false, false),
            move |()| format!("Updated {field:?}"),
            move || {
                yforge_core::write_identity(path.as_deref().map(Path::new), field, value.as_deref())
            },
        )
        .await;
    log_outcome("identity_write", &result, |()| String::new());
    result
}

#[tauri::command]
async fn object_format_read(
    path: Option<String>,
) -> Result<yforge_core::ObjectFormatConfig, ErrorPayload> {
    log::debug!("object_format_read path={path:?}");
    let result =
        blocking(move || yforge_core::read_object_format(path.as_deref().map(Path::new))).await;
    log_outcome("object_format_read", &result, |config| {
        format!(
            "format={:?} source={:?} can_change={}",
            config.format, config.source, config.can_change
        )
    });
    result
}

#[tauri::command]
async fn object_format_write(
    path: Option<String>,
    format: yforge_core::ObjectFormat,
) -> Result<(), ErrorPayload> {
    log::debug!("object_format_write path={path:?} format={format:?}");
    let result =
        blocking(move || yforge_core::write_object_format(path.as_deref().map(Path::new), format))
            .await;
    log_outcome("object_format_write", &result, |()| String::new());
    result
}

#[tauri::command]
async fn remotes_list(path: String) -> Result<Vec<RemoteInfo>, ErrorPayload> {
    log::debug!("remotes_list path={path}");
    let result = blocking(move || yforge_core::list_remotes(Path::new(&path))).await;
    log_outcome("remotes_list", &result, |remotes| {
        format!("remotes={}", remotes.len())
    });
    result
}

#[tauri::command]
async fn remote_add<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    name: String,
    url: String,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "remote_add path={path} name={name} url={}",
        yforge_core::redact(&url)
    );
    let target = path.clone();
    let label = format!("Added remote {name}");
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::AddRemote, true, false),
            move |()| label,
            move || yforge_core::add_remote(Path::new(&target), &name, &url),
        )
        .await;
    log_outcome("remote_add", &result, |()| String::new());
    result
}

#[tauri::command]
async fn remote_edit<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    name: String,
    new_name: String,
    url: String,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "remote_edit path={path} name={name} new_name={new_name} url={}",
        yforge_core::redact(&url)
    );
    let target = path.clone();
    let label = format!("Updated remote {new_name}");
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::EditRemote, true, false),
            move |()| label,
            move || yforge_core::edit_remote(Path::new(&target), &name, &new_name, &url),
        )
        .await;
    log_outcome("remote_edit", &result, |()| String::new());
    result
}

#[tauri::command]
async fn remote_remove<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    name: String,
) -> Result<(), ErrorPayload> {
    log::debug!("remote_remove path={path} name={name}");
    let target = path.clone();
    let label = format!("Removed remote {name}");
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::RemoveRemote, true, false),
            move |()| label,
            move || yforge_core::remove_remote(Path::new(&target), &name),
        )
        .await;
    log_outcome("remote_remove", &result, |()| String::new());
    result
}

#[tauri::command]
async fn recents_list(data: State<'_, DataDir>) -> Result<Vec<RecentRepo>, ErrorPayload> {
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::load_recents(&dir)).await;
    log_outcome("recents_list", &result, |recents| {
        format!("recents={}", recents.len())
    });
    result
}

#[tauri::command]
async fn recent_add(
    data: State<'_, DataDir>,
    path: String,
) -> Result<Vec<RecentRepo>, ErrorPayload> {
    log::debug!("recent_add path={path}");
    note_repository(&path);
    let dir = data_dir(&data);
    blocking(move || yforge_core::add_recent(&dir, &path)).await
}

#[tauri::command]
async fn recent_remove(
    data: State<'_, DataDir>,
    path: String,
) -> Result<Vec<RecentRepo>, ErrorPayload> {
    log::debug!("recent_remove path={path}");
    let dir = data_dir(&data);
    blocking(move || yforge_core::remove_recent(&dir, &path)).await
}

#[tauri::command]
async fn recent_statuses(paths: Vec<String>) -> Result<Vec<RecentStatus>, ErrorPayload> {
    log::debug!("recent_statuses paths={}", paths.len());
    blocking(move || {
        Ok(paths
            .iter()
            .map(|path| yforge_core::recent_status(Path::new(path)))
            .collect())
    })
    .await
}

fn repositories_summary(repositories: &Repositories) -> String {
    format!(
        "folders={} repos={}",
        repositories.folders.len(),
        repositories.repos.len()
    )
}

#[tauri::command]
async fn repositories_list(data: State<'_, DataDir>) -> Result<Repositories, ErrorPayload> {
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::repositories_list(&dir)).await;
    log_outcome("repositories_list", &result, repositories_summary);
    result
}

#[tauri::command]
async fn folder_scan(
    data: State<'_, DataDir>,
    root: String,
    depth: u32,
) -> Result<FolderScan, ErrorPayload> {
    log::debug!("folder_scan root={root} depth={depth}");
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::folder_scan(&dir, Path::new(&root), depth)).await;
    log_outcome("folder_scan", &result, |scan| {
        format!(
            "checked={} capped={} found={}",
            scan.checked,
            scan.capped,
            scan.found.len()
        )
    });
    result
}

#[tauri::command]
async fn scan_folder_save(
    data: State<'_, DataDir>,
    folder: ScannedFolder,
) -> Result<Repositories, ErrorPayload> {
    log::debug!(
        "scan_folder_save root={} repos={} skipped={}",
        folder.path,
        folder.repos.len(),
        folder.skipped.len()
    );
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::scan_folder_save(&dir, &folder)).await;
    log_outcome("scan_folder_save", &result, repositories_summary);
    result
}

#[tauri::command]
async fn scan_folder_rescan(
    data: State<'_, DataDir>,
    root: String,
) -> Result<Rescan, ErrorPayload> {
    log::debug!("scan_folder_rescan root={root}");
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::scan_folder_rescan(&dir, Path::new(&root))).await;
    log_outcome("scan_folder_rescan", &result, |rescan| {
        format!("added={}", rescan.added.len())
    });
    result
}

#[tauri::command]
async fn scan_folder_remove(
    data: State<'_, DataDir>,
    root: String,
) -> Result<FolderRemoved, ErrorPayload> {
    log::debug!("scan_folder_remove root={root}");
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::scan_folder_remove(&dir, Path::new(&root))).await;
    log_outcome("scan_folder_remove", &result, |removed| {
        repositories_summary(&removed.repositories)
    });
    result
}

#[tauri::command]
async fn repository_remove(
    data: State<'_, DataDir>,
    path: String,
) -> Result<RepoRemoved, ErrorPayload> {
    log::debug!("repository_remove path={path}");
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::repository_remove(&dir, &path)).await;
    log_outcome("repository_remove", &result, |removed| {
        repositories_summary(&removed.repositories)
    });
    result
}

#[tauri::command]
async fn repository_restore(
    data: State<'_, DataDir>,
    repo: ManagedRepo,
) -> Result<Repositories, ErrorPayload> {
    log::debug!("repository_restore path={}", repo.path);
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::repository_restore(&dir, &repo)).await;
    log_outcome("repository_restore", &result, repositories_summary);
    result
}

#[tauri::command]
async fn session_load(data: State<'_, DataDir>) -> Result<TabSession, ErrorPayload> {
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::load_session(&dir)).await;
    log_outcome("session_load", &result, |session| {
        format!(
            "tabs={} groups={}",
            session.tabs.len(),
            session.groups.len()
        )
    });
    result
}

#[tauri::command]
async fn session_save(data: State<'_, DataDir>, session: TabSession) -> Result<(), ErrorPayload> {
    log::debug!(
        "session_save tabs={} active={} groups={}",
        session.tabs.len(),
        session.active,
        session.groups.len()
    );
    let dir = data_dir(&data);
    blocking(move || yforge_core::save_session(&dir, &session)).await
}

#[tauri::command]
async fn repo_aliases_list(data: State<'_, DataDir>) -> Result<Vec<RepoAlias>, ErrorPayload> {
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::repo_aliases_list(&dir)).await;
    log_outcome("repo_aliases_list", &result, |aliases| {
        format!("aliases={}", aliases.len())
    });
    result
}

#[tauri::command]
async fn repo_alias_set(
    data: State<'_, DataDir>,
    path: String,
    alias: Option<String>,
) -> Result<Vec<RepoAlias>, ErrorPayload> {
    log::debug!("repo_alias_set path={path} set={}", alias.is_some());
    let dir = data_dir(&data);
    blocking(move || yforge_core::repo_aliases_set(&dir, &path, alias.as_deref())).await
}

#[tauri::command]
async fn open_path(
    data: State<'_, DataDir>,
    with: OpenWith,
    path: String,
) -> Result<(), ErrorPayload> {
    log::debug!("open_path with={with:?} path={path}");
    let dir = data_dir(&data);
    let result = blocking(move || {
        let settings = yforge_core::load_settings(&dir)?;
        let choices = yforge_core::tool_choices_load(&dir)?;
        let is_directory = Path::new(&path).is_dir();
        let command = open::open_command(
            with,
            &open::Tools {
                settings: &settings,
                choices: &choices,
                probe: &yforge_core::SystemProbe,
            },
            &path,
            is_directory,
            cfg!(target_os = "macos"),
        );
        Ok(command)
    })
    .await?;
    let (program, args) = result?;
    std::process::Command::new(&program)
        .args(&args)
        .spawn()
        .map(drop)
        .map_err(|error| ErrorPayload::internal(format!("could not start {program}: {error}")))
}

fn validate_open_url(url: &str) -> Result<(), ErrorPayload> {
    if url
        .get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("http://"))
        || url
            .get(..8)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
    {
        Ok(())
    } else {
        Err(ErrorPayload {
            kind: ErrorKind::InvalidRequest,
            message: format!("{url} is not an http or https address"),
            output: None,
        })
    }
}

#[tauri::command]
async fn open_url(url: String) -> Result<(), ErrorPayload> {
    validate_open_url(&url)?;
    std::process::Command::new("open")
        .arg(&url)
        .spawn()
        .map(drop)
        .map_err(|error| ErrorPayload::internal(format!("could not start open: {error}")))
}

#[tauri::command]
async fn external_tools_load(
    data: State<'_, DataDir>,
) -> Result<yforge_core::ToolChoices, ErrorPayload> {
    let dir = data_dir(&data);
    blocking(move || yforge_core::tool_choices_load(&dir)).await
}

#[tauri::command]
async fn external_tools_save(
    data: State<'_, DataDir>,
    choices: yforge_core::ToolChoices,
) -> Result<yforge_core::ToolChoices, ErrorPayload> {
    log::debug!("external_tools_save {choices:?}");
    let dir = data_dir(&data);
    blocking(move || {
        yforge_core::tool_choices_save(&dir, &choices)?;
        yforge_core::tool_choices_load(&dir)
    })
    .await
}

#[tauri::command]
async fn external_tools_detected(
    path: Option<String>,
) -> Result<yforge_core::ToolsDetected, ErrorPayload> {
    blocking(move || {
        yforge_core::detect_tools_in(path.as_deref().map(Path::new), &yforge_core::SystemProbe)
    })
    .await
}

#[tauri::command]
async fn external_tools_status(
    data: State<'_, DataDir>,
    path: Option<String>,
) -> Result<yforge_core::ExternalToolsStatus, ErrorPayload> {
    let dir = data_dir(&data);
    blocking(move || {
        yforge_core::tools_status(
            &yforge_core::tool_choices_load(&dir)?,
            &yforge_core::load_settings(&dir)?,
            path.as_deref().map(Path::new),
            &yforge_core::SystemProbe,
        )
    })
    .await
}

#[tauri::command]
async fn open_in_editor(
    data: State<'_, DataDir>,
    path: String,
    file: Option<String>,
) -> Result<(), ErrorPayload> {
    log::debug!("open_in_editor path={path} file={file:?}");
    let dir = data_dir(&data);
    blocking(move || {
        yforge_core::open_in_editor(
            &yforge_core::tool_choices_load(&dir)?,
            &yforge_core::load_settings(&dir)?,
            &yforge_core::SystemProbe,
            Path::new(&path),
            file.as_deref(),
        )
    })
    .await
}

#[tauri::command]
async fn open_in_diff_tool(
    data: State<'_, DataDir>,
    path: String,
    file: String,
    source: yforge_core::DiffToolSource,
) -> Result<(), ErrorPayload> {
    log::debug!("open_in_diff_tool path={path} file={file} source={source:?}");
    let dir = data_dir(&data);
    blocking(move || {
        yforge_core::open_in_diff_tool(
            &yforge_core::tool_choices_load(&dir)?,
            &yforge_core::SystemProbe,
            Path::new(&path),
            &file,
            &source,
        )
    })
    .await
}

#[tauri::command]
async fn open_in_merge_tool(
    data: State<'_, DataDir>,
    path: String,
    file: String,
) -> Result<(), ErrorPayload> {
    log::debug!("open_in_merge_tool path={path} file={file}");
    let dir = data_dir(&data);
    blocking(move || {
        yforge_core::open_in_merge_tool(
            &yforge_core::tool_choices_load(&dir)?,
            &yforge_core::SystemProbe,
            Path::new(&path),
            &file,
        )
    })
    .await
}

#[tauri::command]
async fn profiles_list(data: State<'_, DataDir>) -> Result<yforge_core::ProfileList, ErrorPayload> {
    let dir = data_dir(&data);
    blocking(move || yforge_core::profiles_list(&dir)).await
}

#[tauri::command]
async fn profile_save(
    data: State<'_, DataDir>,
    id: Option<String>,
    draft: yforge_core::ProfileDraft,
) -> Result<yforge_core::Profile, ErrorPayload> {
    log::debug!("profile_save id={id:?}");
    let dir = data_dir(&data);
    blocking(move || yforge_core::profile_save(&dir, id.as_deref(), &draft)).await
}

#[tauri::command]
async fn profile_delete(data: State<'_, DataDir>, id: String) -> Result<(), ErrorPayload> {
    log::debug!("profile_delete id={id}");
    let dir = data_dir(&data);
    blocking(move || yforge_core::profile_delete(&dir, &id)).await
}

#[tauri::command]
async fn profile_switch(data: State<'_, DataDir>, id: String) -> Result<(), ErrorPayload> {
    log::debug!("profile_switch id={id}");
    let dir = data_dir(&data);
    blocking(move || yforge_core::profile_switch(&dir, &id)).await
}

#[tauri::command]
async fn lfs_status(path: String) -> Result<yforge_core::LfsStatus, ErrorPayload> {
    blocking(move || yforge_core::lfs_status(Path::new(&path))).await
}

#[tauri::command]
async fn lfs_initialize(path: String) -> Result<(), ErrorPayload> {
    log::debug!("lfs_initialize path={path}");
    blocking(move || yforge_core::lfs_initialize(Path::new(&path))).await
}

#[tauri::command]
async fn lfs_track(path: String, pattern: String) -> Result<(), ErrorPayload> {
    log::debug!("lfs_track path={path} pattern={pattern}");
    blocking(move || yforge_core::lfs_track(Path::new(&path), &pattern)).await
}

#[tauri::command]
async fn lfs_untrack(path: String, pattern: String) -> Result<(), ErrorPayload> {
    log::debug!("lfs_untrack path={path} pattern={pattern}");
    blocking(move || yforge_core::lfs_untrack(Path::new(&path), &pattern)).await
}

#[tauri::command]
async fn folder_git_configs_list(
    data: State<'_, DataDir>,
) -> Result<Vec<yforge_core::FolderGitConfig>, ErrorPayload> {
    log::debug!("folder_git_configs_list");
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::list_folder_git_configs(&dir)).await;
    log_outcome("folder_git_configs_list", &result, |list| {
        format!("configs={}", list.len())
    });
    result
}

#[tauri::command]
async fn folder_git_config_save<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    data: State<'_, DataDir>,
    draft: yforge_core::FolderGitConfigDraft,
) -> Result<yforge_core::FolderGitConfig, ErrorPayload> {
    let _ = (&app, &log);
    log::debug!(
        "folder_git_config_save folder={} author_name_set={} author_email_set={} ssh_key_set={}",
        draft.folder,
        draft.author_name.is_some(),
        draft.author_email.is_some(),
        draft.ssh_key_path.is_some()
    );
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::save_folder_git_config(&dir, &draft)).await;
    log_outcome("folder_git_config_save", &result, |config| {
        format!("folder={}", config.folder)
    });
    result
}

#[tauri::command]
async fn folder_git_config_remove(
    data: State<'_, DataDir>,
    folder: String,
) -> Result<(), ErrorPayload> {
    log::debug!("folder_git_config_remove folder={folder}");
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::remove_folder_git_config(&dir, &folder)).await;
    log_outcome("folder_git_config_remove", &result, |()| String::new());
    result
}

#[tauri::command]
async fn signing_read(
    scope: yforge_core::SigningScope,
    path: Option<String>,
) -> Result<yforge_core::SigningConfig, ErrorPayload> {
    blocking(move || yforge_core::signing_read(scope, path.as_deref().map(Path::new))).await
}

#[tauri::command]
async fn signing_write(
    scope: yforge_core::SigningScope,
    path: Option<String>,
    config: yforge_core::SigningConfig,
) -> Result<(), ErrorPayload> {
    log::debug!("signing_write scope={scope:?} path={path:?}");
    blocking(move || yforge_core::signing_write(scope, path.as_deref().map(Path::new), &config))
        .await
}

#[tauri::command]
async fn signing_keys(program: String) -> Result<Vec<yforge_core::SigningKey>, ErrorPayload> {
    blocking(move || Ok(yforge_core::list_signing_keys(&program))).await
}

#[tauri::command]
fn activity_list(log: State<'_, ActivityLog>) -> Vec<ActivityEntry> {
    log.list()
}

#[tauri::command]
async fn activity_history(
    log: State<'_, ActivityLog>,
    data: State<'_, DataDir>,
    repo: String,
    before: Option<u32>,
    limit: u32,
) -> Result<Vec<ActivityEntry>, ErrorPayload> {
    let log = log.inner().clone();
    let dir = data_dir(&data);
    blocking(move || log.history(&dir, &repo, before, limit)).await
}

#[tauri::command]
async fn activity_clear<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    data: State<'_, DataDir>,
    repo: Option<String>,
) -> Result<(), ErrorPayload> {
    let log = log.inner().clone();
    let dir = data_dir(&data);
    blocking(move || log.clear(&app, &dir, repo.as_deref())).await
}

#[tauri::command]
async fn crash_report(data: State<'_, DataDir>, report: CrashReport) -> Result<(), ErrorPayload> {
    let dir = data_dir(&data);
    blocking(move || {
        yforge_core::record_crash(
            &dir,
            env!("CARGO_PKG_VERSION"),
            &crash::redactor(),
            &report.into(),
        )
    })
    .await
}

#[tauri::command]
async fn crash_list(
    data: State<'_, DataDir>,
    before: Option<u32>,
    limit: u32,
) -> Result<Vec<CrashRecord>, ErrorPayload> {
    let dir = data_dir(&data);
    blocking(move || yforge_core::list_crashes(&dir, before, limit)).await
}

#[tauri::command]
async fn crash_export(data: State<'_, DataDir>, path: String) -> Result<u32, ErrorPayload> {
    let dir = data_dir(&data);
    blocking(move || yforge_core::export_crashes(&dir, Path::new(&path))).await
}

#[tauri::command]
async fn crash_clear(data: State<'_, DataDir>) -> Result<(), ErrorPayload> {
    let dir = data_dir(&data);
    blocking(move || yforge_core::clear_crashes(&dir)).await
}

#[tauri::command]
async fn usage_list(
    data: State<'_, DataDir>,
    before: Option<u32>,
    limit: u32,
) -> Result<Vec<UsageRecord>, ErrorPayload> {
    let dir = data_dir(&data);
    blocking(move || yforge_core::list_usage(&dir, before, limit)).await
}

#[tauri::command]
async fn usage_export(data: State<'_, DataDir>, path: String) -> Result<u32, ErrorPayload> {
    let dir = data_dir(&data);
    blocking(move || yforge_core::export_usage(&dir, Path::new(&path))).await
}

#[tauri::command]
async fn usage_clear(data: State<'_, DataDir>) -> Result<(), ErrorPayload> {
    let dir = data_dir(&data);
    blocking(move || yforge_core::delete_usage(&dir)).await
}

#[tauri::command]
async fn undo_last<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: u32,
) -> Result<String, ErrorPayload> {
    log::debug!("undo_last path={path} id={id}");
    let (operation, plan) = log.undo_target(&path, id)?;
    let target = path.clone();
    let label = operation.clone();
    let result = network(&app, &log, &operations)
        .run(
            track(&path, OperationKind::Undo, false, true),
            format!("undo-{id}"),
            true,
            move |_: &(
                String,
                Option<(yforge_core::UndoPlan, yforge_core::UndoPlan)>,
            )| labels::undone(&label),
            move |cancel, progress| {
                let redo = yforge_core::plan_redo(Path::new(&target), &plan.action).ok();
                let message =
                    yforge_core::undo_with(Path::new(&target), &plan.action, cancel, progress)?;
                Ok((message, redo.map(|redo| (redo, plan))))
            },
        )
        .await;
    let result = result.map(|(message, redo)| {
        log.mark_undone(&app, id);
        if let Some(plans) = redo {
            log.store_redo(&app, id, plans);
        }
        message
    });
    log_outcome("undo_last", &result, |message| {
        format!("operation={operation} {message}")
    });
    result
}

#[tauri::command]
async fn redo_last<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
) -> Result<String, ErrorPayload> {
    log::debug!("redo_last path={path}");
    let target = log.redo_target(&path)?;
    let (id, operation) = (target.id, target.operation.clone());
    let (redo, undo) = (target.redo, target.undo);
    let label = operation.clone();
    let repository = path.clone();
    let result = network(&app, &log, &operations)
        .run_planned(
            track(&path, OperationKind::Redo, true, true),
            format!("redo-{id}"),
            true,
            move |_: &String| labels::redone(&label),
            move |cancel, progress| {
                yforge_core::undo_with(Path::new(&repository), &redo.action, cancel, progress)
            },
            (|| Ok(()), move |(), _| Ok(Planned::Available(undo))),
        )
        .await;
    if result.is_ok() {
        log.consume_redo(&app, id);
    }
    log_outcome("redo_last", &result, |message| {
        format!("operation={operation} {message}")
    });
    result
}

#[tauri::command]
async fn stage_lines<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    file: String,
    hunk: DiffHunk,
    lines: Vec<u32>,
    ignore_whitespace: Option<bool>,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "stage_lines path={path} file={file} hunk={} lines={} ignore_whitespace={ignore_whitespace:?}",
        hunk_label(&hunk),
        lines.len()
    );
    let ignore = ignore_whitespace.unwrap_or(false);
    let target = path.clone();
    let name = file.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::StageLines, false, false),
            move |()| format!("Staged lines of {name}"),
            move || yforge_core::stage_lines(Path::new(&target), &file, &hunk, &lines, ignore),
        )
        .await;
    log_outcome("stage_lines", &result, |()| String::new());
    result
}

#[tauri::command]
async fn unstage_lines<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    file: String,
    hunk: DiffHunk,
    lines: Vec<u32>,
    ignore_whitespace: Option<bool>,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "unstage_lines path={path} file={file} hunk={} lines={} ignore_whitespace={ignore_whitespace:?}",
        hunk_label(&hunk),
        lines.len()
    );
    let ignore = ignore_whitespace.unwrap_or(false);
    let target = path.clone();
    let name = file.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::UnstageLines, false, false),
            move |()| format!("Unstaged lines of {name}"),
            move || yforge_core::unstage_lines(Path::new(&target), &file, &hunk, &lines, ignore),
        )
        .await;
    log_outcome("unstage_lines", &result, |()| String::new());
    result
}

#[tauri::command]
async fn discard_lines<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    file: String,
    hunk: DiffHunk,
    lines: Vec<u32>,
    ignore_whitespace: Option<bool>,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "discard_lines path={path} file={file} hunk={} lines={} ignore_whitespace={ignore_whitespace:?}",
        hunk_label(&hunk),
        lines.len()
    );
    let ignore = ignore_whitespace.unwrap_or(false);
    let target = path.clone();
    let name = leaf(&file).to_owned();
    let listed = vec![file.clone()];
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::DiscardLines, true, true),
            move |()| format!("Discarded lines of {name}"),
            snapshot_of(&path, listed),
            move || yforge_core::discard_lines(Path::new(&target), &file, &hunk, &lines, ignore),
            discard_plan(path.clone()),
        )
        .await;
    log_outcome("discard_lines", &result, |()| String::new());
    result
}

#[tauri::command]
async fn edit_head_message<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    sha: String,
    summary: String,
    description: String,
) -> Result<MessageEdit, ErrorPayload> {
    log::debug!(
        "edit_head_message path={path} sha={sha} summary={summary:?} description_bytes={}",
        description.len()
    );
    let target = path.clone();
    let planned = path.clone();
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::EditMessage, true, true),
            |edit: &MessageEdit| format!("Edited the message of {}", short(&edit.sha)),
            state_of(&path),
            move || {
                yforge_core::edit_head_message(Path::new(&target), &sha, &summary, &description)
            },
            move |before, _| {
                let after = yforge_core::capture_state(Path::new(&planned))?;
                Ok(yforge_core::plan_commit(&before, &after, true))
            },
        )
        .await;
    log_outcome("edit_head_message", &result, |edit| {
        format!("sha={} pushed={}", edit.sha, edit.pushed)
    });
    result
}

#[tauri::command]
async fn delete_remote_branch<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    remote: String,
    name: String,
) -> Result<(), ErrorPayload> {
    log::debug!("delete_remote_branch path={path} id={id} remote={remote} name={name}");
    let meta = track(&path, OperationKind::DeleteRemoteBranch, true, true);
    let label = format!("Deleted {remote}/{name}");
    let prepared = (path.clone(), remote.clone(), name.clone());
    let planned = (remote.clone(), name.clone());
    let result = network(&app, &log, &operations)
        .run_planned(
            meta,
            id,
            true,
            move |()| label,
            move |cancel, progress| {
                yforge_core::delete_remote_branch(
                    Path::new(&path),
                    &remote,
                    &name,
                    cancel,
                    progress,
                )
            },
            (
                move || {
                    let (path, remote, name) = prepared;
                    yforge_core::remote_branch_sha(Path::new(&path), &remote, &name)
                },
                move |sha, ()| {
                    Ok(yforge_core::plan_remote_branch_delete(
                        &planned.0, &planned.1, sha,
                    ))
                },
            ),
        )
        .await;
    log_outcome("delete_remote_branch", &result, |()| String::new());
    result
}

#[tauri::command]
async fn set_upstream<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    branch: String,
    upstream: Option<String>,
) -> Result<(), ErrorPayload> {
    log::debug!("set_upstream path={path} branch={branch} upstream={upstream:?}");
    let target = path.clone();
    let planned = path.clone();
    let (named, label) = (
        branch.clone(),
        match &upstream {
            Some(name) => format!("{branch} now tracks {name}"),
            None => format!("{branch} no longer tracks a branch"),
        },
    );
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::SetUpstream, true, true),
            move |()| label,
            {
                let (path, branch) = (path.clone(), branch.clone());
                move || {
                    Ok(yforge_core::branch_snapshot(Path::new(&path), &branch)?
                        .and_then(|snapshot| snapshot.upstream))
                }
            },
            move || yforge_core::set_upstream(Path::new(&target), &branch, upstream.as_deref()),
            move |before, ()| {
                let after = yforge_core::branch_snapshot(Path::new(&planned), &named)?
                    .and_then(|snapshot| snapshot.upstream);
                Ok(yforge_core::plan_upstream(&named, &before, &after))
            },
        )
        .await;
    log_outcome("set_upstream", &result, |()| String::new());
    result
}

#[tauri::command]
async fn push_to<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    target: PushTarget,
) -> Result<(), ErrorPayload> {
    log::debug!("push_to path={path} id={id} target={target:?}");
    let PushTarget {
        remote,
        name,
        set_upstream,
        skip_hooks,
    } = target;
    let meta = track(&path, OperationKind::PushTo, false, true);
    let label = format!("Pushed to {remote}/{name}{}", skipped_hooks(&skip_hooks));
    let result = network(&app, &log, &operations)
        .run(
            meta,
            id,
            true,
            move |()| label,
            move |cancel, progress| {
                yforge_core::push_to(
                    Path::new(&path),
                    &remote,
                    &name,
                    set_upstream,
                    &skip_hooks,
                    cancel,
                    progress,
                )
            },
        )
        .await;
    log_outcome("push_to", &result, |()| String::new());
    result
}

#[tauri::command]
async fn stash_rename<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    index: u32,
    sha: String,
    message: String,
) -> Result<(), ErrorPayload> {
    log::debug!("stash_rename path={path} index={index} sha={sha} message={message:?}");
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::RenameStash, true, true),
            move |()| format!("Renamed stash@{{{index}}}"),
            move || yforge_core::stash_rename(Path::new(&target), index, &sha, &message),
        )
        .await;
    log_outcome("stash_rename", &result, |()| String::new());
    result
}

#[tauri::command]
async fn pull_with_autostash<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    mode: PullMode,
) -> Result<PullReport, ErrorPayload> {
    log::debug!("pull_with_autostash path={path} id={id} mode={mode:?}");
    let meta = track(&path, OperationKind::PullAutostash, false, true);
    let result = network(&app, &log, &operations)
        .run(
            meta,
            id,
            true,
            |report: &PullReport| labels::pulled_with_stash(report.outcome, &report.stash),
            move |cancel, progress| {
                yforge_core::pull_autostash(Path::new(&path), mode, cancel, progress)
            },
        )
        .await;
    log_outcome("pull_with_autostash", &result, |report| {
        format!("{:?} {:?}", report.outcome, report.stash)
    });
    result
}

#[tauri::command]
async fn switch_stashes(
    data: State<'_, DataDir>,
    path: String,
    branch: String,
) -> Result<Vec<SwitchStash>, ErrorPayload> {
    log::debug!("switch_stashes path={path} branch={branch}");
    let dir = data_dir(&data);
    let result =
        blocking(move || yforge_core::switch_stashes(&dir, Path::new(&path), &branch)).await;
    log_outcome("switch_stashes", &result, |stashes| {
        format!("stashes={}", stashes.len())
    });
    result
}

#[tauri::command]
async fn switch_stash_restore<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    data: State<'_, DataDir>,
    path: String,
    branch: String,
    sha: String,
) -> Result<StashRestore, ErrorPayload> {
    log::debug!("switch_stash_restore path={path} branch={branch} sha={sha}");
    let dir = data_dir(&data);
    let lookup = (dir.clone(), path.clone(), branch.clone(), sha.clone());
    let index = blocking(move || {
        let (dir, path, branch, sha) = lookup;
        yforge_core::switch_stashes(&dir, Path::new(&path), &branch)?
            .into_iter()
            .find(|entry| entry.sha == sha)
            .map(|entry| entry.index)
            .ok_or_else(|| CoreError::InvalidRequest {
                detail: format!("the changes stashed when you left {branch} are gone"),
            })
    })
    .await?;
    let result = restore_stash(&app, &log, path.clone(), index, sha.clone(), true).await;
    if result.is_ok() {
        let forget = (path, branch, sha);
        blocking(move || {
            let (path, branch, sha) = forget;
            yforge_core::dismiss_switch_stash(&dir, Path::new(&path), &branch, &sha)
        })
        .await?;
    }
    log_outcome("switch_stash_restore", &result, |restore| {
        format!("{restore:?}")
    });
    result
}

#[tauri::command]
async fn switch_stash_dismiss(
    data: State<'_, DataDir>,
    path: String,
    branch: String,
    sha: String,
) -> Result<(), ErrorPayload> {
    log::debug!("switch_stash_dismiss path={path} branch={branch} sha={sha}");
    let dir = data_dir(&data);
    let result =
        blocking(move || yforge_core::dismiss_switch_stash(&dir, Path::new(&path), &branch, &sha))
            .await;
    log_outcome("switch_stash_dismiss", &result, |()| String::new());
    result
}

fn home_ssh_dir() -> Result<PathBuf, CoreError> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .ok_or_else(|| CoreError::InvalidRequest {
            detail: "HOME is not set, so ~/.ssh cannot be read".to_owned(),
        })?;
    Ok(Path::new(&home).join(".ssh"))
}

#[tauri::command]
async fn ssh_keys_list() -> Result<Vec<SshKey>, ErrorPayload> {
    log::debug!("ssh_keys_list");
    let result = blocking(|| yforge_core::list_ssh_keys(&home_ssh_dir()?)).await;
    log_outcome("ssh_keys_list", &result, |keys| {
        format!("keys={}", keys.len())
    });
    result
}

#[tauri::command]
async fn ssh_public_key(path: String) -> Result<String, ErrorPayload> {
    log::debug!("ssh_public_key path={path}");
    let result = blocking(move || yforge_core::public_key_text(Path::new(&path))).await;
    log_outcome("ssh_public_key", &result, |text| {
        format!("chars={}", text.chars().count())
    });
    result
}

#[tauri::command]
async fn git_hosts_list(
    data: State<'_, DataDir>,
    git_hosts: State<'_, GitHostState>,
) -> Result<Vec<GitHost>, ErrorPayload> {
    log::debug!("git_hosts_list");
    let dir = data_dir(&data);
    let auth = git_hosts.0.clone();
    let result = blocking(move || auth.list(&dir).map_err(CoreError::from)).await;
    log_outcome("git_hosts_list", &result, |hosts| {
        format!("hosts={}", hosts.len())
    });
    result
}

#[tauri::command]
async fn git_host_save(
    data: State<'_, DataDir>,
    git_hosts: State<'_, GitHostState>,
    id: Option<String>,
    draft: GitHostDraft,
) -> Result<GitHost, ErrorPayload> {
    log::debug!(
        "git_host_save id={id:?} host={} key_set={} https_user_set={}",
        draft.host,
        draft.ssh_key_path.is_some(),
        draft.https_user.is_some()
    );
    let dir = data_dir(&data);
    let auth = git_hosts.0.clone();
    let result = blocking(move || {
        let saved = match id {
            Some(id) => {
                let previous = yforge_core::git_hosts_list(&dir)?
                    .into_iter()
                    .find(|host| host.id == id)
                    .map(|host| host.host);
                let saved = yforge_core::git_host_update(&dir, &id, &draft)?;
                if previous.is_some_and(|previous| previous != saved.host) {
                    auth.sign_out(&saved.id)?;
                }
                saved
            }
            None => yforge_core::git_host_add(&dir, &draft)?,
        };
        auth.with_status(saved).map_err(CoreError::from)
    })
    .await;
    log_outcome("git_host_save", &result, |host| {
        format!("host={}", host.host)
    });
    result
}

#[tauri::command]
async fn git_host_remove(
    data: State<'_, DataDir>,
    git_hosts: State<'_, GitHostState>,
    id: String,
) -> Result<(), ErrorPayload> {
    log::debug!("git_host_remove id={id}");
    let dir = data_dir(&data);
    let auth = git_hosts.0.clone();
    let result = blocking(move || {
        yforge_core::git_host_remove(&dir, &id)?;
        auth.sign_out(&id).map_err(CoreError::from)
    })
    .await;
    log_outcome("git_host_remove", &result, |()| String::new());
    result
}

#[tauri::command]
async fn git_host_sign_in_options(
    git_hosts: State<'_, GitHostState>,
    host: String,
    provider: Option<GitHostProvider>,
) -> Result<GitHostSignInOptions, ErrorPayload> {
    let options = git_hosts.0.options(&host, provider);
    log::debug!(
        "git_host_sign_in_options host={host} provider={:?} methods={:?} unavailable={}",
        options.provider,
        options.methods,
        options.unavailable.len()
    );
    Ok(options)
}

fn git_host_stage_name(stage: &PlatformOAuthStage) -> &'static str {
    match stage {
        PlatformOAuthStage::Browser { .. } => "browser",
        PlatformOAuthStage::DeviceCode { .. } => "device_code",
        PlatformOAuthStage::Completed { .. } => "completed",
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn git_host_oauth_sign_in<R: Runtime>(
    app: AppHandle<R>,
    data: State<'_, DataDir>,
    git_hosts: State<'_, GitHostState>,
    opener: State<'_, BrowserOpener>,
    operations: State<'_, Operations>,
    operation_id: String,
    host_id: String,
    provider: GitHostProvider,
    method: GitHostSignInMethod,
) -> Result<GitHost, ErrorPayload> {
    log::debug!(
        "git_host_oauth_sign_in operation_id={operation_id} host_id={host_id} provider={provider:?} method={method:?}"
    );
    let token = operations
        .running
        .register(&operation_id, CancelToken::new())?;
    let emitter = app.clone();
    let open = opener.0.clone();
    let operation = operation_id.clone();
    let event_host = host_id.clone();
    let result = git_hosts
        .0
        .sign_in_oauth(
            &data_dir(&data),
            &host_id,
            provider,
            method,
            &token,
            &move |stage| {
                log::debug!(
                    "git_host_oauth_sign_in operation_id={operation} stage={}",
                    git_host_stage_name(&stage)
                );
                match &stage {
                    PlatformOAuthStage::Browser { url }
                    | PlatformOAuthStage::DeviceCode { url, .. } => open(url),
                    PlatformOAuthStage::Completed { .. } => {}
                }
                let event = GitHostSignInEvent {
                    operation: operation.clone(),
                    host_id: event_host.clone(),
                    stage,
                };
                if let Err(error) = emitter.emit(GIT_HOST_SIGN_IN_EVENT, event) {
                    log::warn!("could not emit {GIT_HOST_SIGN_IN_EVENT}: {error}");
                }
            },
        )
        .await
        .map_err(platform_payload);
    operations.running.finish(&operation_id);
    log_outcome("git_host_oauth_sign_in", &result, |host| {
        format!("host_id={} signed_in={}", host.id, host.sign_in.is_some())
    });
    result
}

#[tauri::command]
async fn git_host_open_token_page(
    data: State<'_, DataDir>,
    git_hosts: State<'_, GitHostState>,
    opener: State<'_, BrowserOpener>,
    host_id: String,
    provider: GitHostProvider,
) -> Result<String, ErrorPayload> {
    log::debug!("git_host_open_token_page host_id={host_id} provider={provider:?}");
    let dir = data_dir(&data);
    let auth = git_hosts.0.clone();
    let result = blocking(move || {
        auth.token_page(&dir, &host_id, provider)
            .map_err(CoreError::from)
    })
    .await;
    if let Ok(url) = &result {
        opener.0(url);
    }
    log_outcome("git_host_open_token_page", &result, |url| {
        format!("url={url}")
    });
    result
}

#[tauri::command]
async fn git_host_token_sign_in(
    data: State<'_, DataDir>,
    git_hosts: State<'_, GitHostState>,
    host_id: String,
    provider: GitHostProvider,
    token: String,
) -> Result<GitHost, ErrorPayload> {
    log::debug!("git_host_token_sign_in host_id={host_id} provider={provider:?} token=<redacted>");
    let result = git_hosts
        .0
        .sign_in_token(&data_dir(&data), &host_id, provider, &token)
        .await
        .map_err(platform_payload);
    log_outcome("git_host_token_sign_in", &result, |host| {
        format!("host_id={} signed_in={}", host.id, host.sign_in.is_some())
    });
    result
}

#[tauri::command]
async fn git_host_sign_out(
    git_hosts: State<'_, GitHostState>,
    host_id: String,
) -> Result<(), ErrorPayload> {
    log::debug!("git_host_sign_out host_id={host_id}");
    let auth = git_hosts.0.clone();
    let result = blocking(move || auth.sign_out(&host_id).map_err(CoreError::from)).await;
    log_outcome("git_host_sign_out", &result, |()| String::new());
    result
}

#[tauri::command]
async fn git_host_field_problem(
    field: String,
    value: String,
) -> Result<Option<GitHostProblem>, ErrorPayload> {
    let result =
        blocking(move || Ok::<_, CoreError>(yforge_core::git_host_problem(&field, &value))).await;
    log_outcome("git_host_field_problem", &result, |problem| {
        format!("problem={}", problem.is_some())
    });
    result
}

#[tauri::command]
async fn git_host_default_key_path(host: String) -> Result<String, ErrorPayload> {
    let result = blocking(move || yforge_core::default_key_path(&host)).await;
    log_outcome("git_host_default_key_path", &result, |path| {
        format!("path={path}")
    });
    result
}

#[tauri::command]
async fn git_host_generate_key(
    passphrases: State<'_, SshPassphrases>,
    host: String,
    key_path: String,
    passphrase: Option<String>,
) -> Result<String, ErrorPayload> {
    log::debug!(
        "git_host_generate_key host={host} key_path={key_path} passphrase_set={}",
        passphrase.as_deref().is_some_and(|text| !text.is_empty())
    );
    let store = passphrases.0.clone();
    let result = blocking(move || {
        yforge_core::generate_ssh_key(&host, &key_path, passphrase.as_deref(), store.as_ref())
            .map(|path| path.to_string_lossy().into_owned())
    })
    .await;
    log_outcome("git_host_generate_key", &result, |path| {
        format!("key={path}")
    });
    result
}

#[tauri::command]
async fn git_identity_for_url(
    data: State<'_, DataDir>,
    url: String,
) -> Result<UrlIdentity, ErrorPayload> {
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::url_identity(&dir, &url)).await;
    log_outcome("git_identity_for_url", &result, |identity| {
        format!(
            "transport={:?} source={:?}",
            identity.transport, identity.source
        )
    });
    result
}

#[tauri::command]
async fn submodule_list(path: String) -> Result<Vec<Submodule>, ErrorPayload> {
    log::debug!("submodule_list path={path}");
    let result = blocking(move || yforge_core::list_submodules(Path::new(&path))).await;
    log_outcome("submodule_list", &result, |rows| {
        format!("submodules={}", rows.len())
    });
    result
}

#[tauri::command]
async fn submodule_add(
    path: String,
    url: String,
    submodule_path: String,
    branch: Option<String>,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "submodule_add path={path} url={url} submodule_path={submodule_path} branch={branch:?}"
    );
    let result = blocking(move || {
        yforge_core::add_submodule(Path::new(&path), &url, &submodule_path, branch.as_deref())
    })
    .await;
    log_outcome("submodule_add", &result, |()| String::new());
    result
}

#[tauri::command]
async fn submodule_update(
    path: String,
    submodule_path: Option<String>,
) -> Result<(), ErrorPayload> {
    log::debug!("submodule_update path={path} submodule_path={submodule_path:?}");
    let result = blocking(move || match &submodule_path {
        Some(target) => yforge_core::update_submodule(Path::new(&path), target),
        None => yforge_core::update_submodules(Path::new(&path)),
    })
    .await;
    log_outcome("submodule_update", &result, |()| String::new());
    result
}

#[tauri::command]
async fn submodule_deinit(path: String, submodule_path: String) -> Result<(), ErrorPayload> {
    log::debug!("submodule_deinit path={path} submodule_path={submodule_path}");
    let result =
        blocking(move || yforge_core::deinit_submodule(Path::new(&path), &submodule_path)).await;
    log_outcome("submodule_deinit", &result, |()| String::new());
    result
}

#[tauri::command]
async fn submodule_stage(path: String, submodule_path: String) -> Result<(), ErrorPayload> {
    log::debug!("submodule_stage path={path} submodule_path={submodule_path}");
    let result =
        blocking(move || yforge_core::stage_submodule(Path::new(&path), &submodule_path)).await;
    log_outcome("submodule_stage", &result, |()| String::new());
    result
}

#[tauri::command]
async fn worktree_list(path: String) -> Result<Vec<WorktreeStatus>, ErrorPayload> {
    log::debug!("worktree_list path={path}");
    let result = blocking(move || yforge_core::list_worktrees(Path::new(&path))).await;
    log_outcome("worktree_list", &result, |worktrees| {
        format!("worktrees={}", worktrees.len())
    });
    result
}

#[tauri::command]
async fn worktree_suggest_path(path: String, branch: String) -> Result<String, ErrorPayload> {
    log::debug!("worktree_suggest_path path={path} branch={branch}");
    let result =
        blocking(move || yforge_core::suggest_worktree_path(Path::new(&path), &branch)).await;
    log_outcome("worktree_suggest_path", &result, |suggested| {
        format!("path={suggested}")
    });
    result
}

#[tauri::command]
async fn worktree_create<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    branch: String,
    create: bool,
    start: Option<String>,
    destination: String,
) -> Result<String, ErrorPayload> {
    log::debug!(
        "worktree_create path={path} branch={branch} create={create} start={start:?} destination={destination}"
    );
    let target = path.clone();
    let label = labels::worktree_created(&branch);
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::CreateWorktree, true, true),
            move |_: &String| label,
            move || {
                yforge_core::create_worktree(
                    Path::new(&target),
                    &branch,
                    create,
                    start.as_deref(),
                    Path::new(&destination),
                )
            },
        )
        .await;
    log_outcome("worktree_create", &result, |location| {
        format!("path={location}")
    });
    result
}

#[tauri::command]
async fn worktree_remove<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    worktree: String,
    force: bool,
    delete_branch: bool,
) -> Result<WorktreeRemoval, ErrorPayload> {
    log::debug!(
        "worktree_remove path={path} worktree={worktree} force={force} delete_branch={delete_branch}"
    );
    let target = path.clone();
    let folder = worktree.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::RemoveWorktree, true, true),
            move |outcome: &WorktreeRemoval| labels::worktree_removed(&folder, outcome),
            move || {
                yforge_core::remove_worktree(Path::new(&target), &worktree, force, delete_branch)
            },
        )
        .await;
    log_outcome("worktree_remove", &result, |outcome| format!("{outcome:?}"));
    result
}

#[tauri::command]
async fn worktree_integrate<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    worktree: String,
    target: String,
    cleanup: bool,
) -> Result<WorktreeIntegration, ErrorPayload> {
    log::debug!(
        "worktree_integrate path={path} worktree={worktree} target={target} cleanup={cleanup}"
    );
    let location = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::IntegrateWorktree, true, true),
            {
                let target = target.clone();
                move |outcome: &WorktreeIntegration| match outcome {
                    WorktreeIntegration::Integrated { cleaned_up, .. } => format!(
                        "Integrated the worktree into {target}{}",
                        if *cleaned_up { " and removed it" } else { "" }
                    ),
                    WorktreeIntegration::Conflicts { worktree } => {
                        labels::worktree_conflicts(worktree)
                    }
                }
            },
            move || {
                yforge_core::integrate_worktree(Path::new(&location), &worktree, &target, cleanup)
            },
        )
        .await;
    log_outcome("worktree_integrate", &result, |outcome| {
        format!("{outcome:?}")
    });
    result
}

fn ai_payload(error: AiError) -> ErrorPayload {
    ErrorPayload::from(CoreError::from(error))
}

fn ai_error_kind(error: &AiError) -> ErrorKind {
    match error {
        AiError::NotConfigured { .. } => ErrorKind::AiNotConfigured,
        AiError::Unavailable { .. } => ErrorKind::AiProviderUnavailable,
        AiError::AuthRequired { .. } => ErrorKind::AiAuthRequired,
        AiError::InvalidResponse { .. } => ErrorKind::AiInvalidResponse,
        AiError::Failed { .. } => ErrorKind::AiFailed,
        AiError::Timeout { .. } => ErrorKind::AiTimeout,
        AiError::Cancelled => ErrorKind::Cancelled,
        AiError::Invalid { .. } => ErrorKind::InvalidRequest,
        AiError::Secrets { .. } => ErrorKind::StorageFailed,
        AiError::Core(error) => error.kind(),
    }
}

struct AiCall<'a, R: Runtime> {
    app: &'a AppHandle<R>,
    log: &'a ActivityLog,
    registry: &'a OperationRegistry,
    repo: &'a str,
    operation: OperationKind,
    selection: &'a Selection,
    id: &'a str,
}

impl<R: Runtime> AiCall<'_, R> {
    async fn run<T, F, Fut>(&self, run: F) -> Result<T, ErrorPayload>
    where
        F: FnOnce(CancelToken) -> Fut,
        Fut: Future<Output = Result<T, AiError>>,
    {
        let token = self.registry.register(self.id, CancelToken::new())?;
        let started_at = unix_now();
        let clock = Instant::now();
        let result = run(token).await;
        self.registry.finish(self.id);
        self.log.record(
            self.app,
            Draft::ai(AiRun {
                repo: self.repo.to_owned(),
                operation: self.operation,
                provider: self.selection.config.kind,
                provider_name: self.selection.config.name.clone(),
                model: Some(self.selection.model.clone()),
                started_at,
                duration_ms: u32::try_from(clock.elapsed().as_millis()).unwrap_or(u32::MAX),
                error_kind: result.as_ref().err().map(ai_error_kind),
            }),
        );
        result.map_err(ai_payload)
    }
}

#[tauri::command]
async fn ai_providers_list(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
) -> Result<Vec<ProviderSummary>, ErrorPayload> {
    let result = ai.0.list(&data_dir(&data)).await.map_err(ai_payload);
    log_outcome("ai_providers_list", &result, |list| {
        format!("providers={}", list.len())
    });
    result
}

#[tauri::command]
async fn ai_provider_add(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    input: ProviderInput,
) -> Result<ProviderSummary, ErrorPayload> {
    log::debug!("ai_provider_add {input:?}");
    let result = ai.0.add(&data_dir(&data), input).await.map_err(ai_payload);
    log_outcome("ai_provider_add", &result, |summary| {
        format!("id={}", summary.config.id)
    });
    result
}

#[tauri::command]
async fn ai_provider_update(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    update: ProviderUpdate,
) -> Result<ProviderSummary, ErrorPayload> {
    log::debug!("ai_provider_update {update:?}");
    let result =
        ai.0.update(&data_dir(&data), update)
            .await
            .map_err(ai_payload);
    log_outcome("ai_provider_update", &result, |summary| {
        format!("id={}", summary.config.id)
    });
    result
}

#[tauri::command]
async fn ai_provider_remove(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    id: String,
) -> Result<(), ErrorPayload> {
    log::debug!("ai_provider_remove id={id}");
    let result = ai.0.remove(&data_dir(&data), &id).await.map_err(ai_payload);
    log_outcome("ai_provider_remove", &result, |()| String::new());
    result
}

#[tauri::command]
async fn ai_provider_test(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    id: String,
) -> Result<ProviderStatus, ErrorPayload> {
    log::debug!("ai_provider_test id={id}");
    let result = ai.0.test(&data_dir(&data), &id).await.map_err(ai_payload);
    log_outcome("ai_provider_test", &result, |status| format!("{status:?}"));
    result
}

#[tauri::command]
async fn ai_provider_sign_out(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    id: String,
) -> Result<ProviderStatus, ErrorPayload> {
    log::debug!("ai_provider_sign_out id={id}");
    let result =
        ai.0.sign_out(&data_dir(&data), &id)
            .await
            .map_err(ai_payload);
    log_outcome("ai_provider_sign_out", &result, |status| {
        format!("{status:?}")
    });
    result
}

#[tauri::command]
async fn ai_models(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    provider_id: String,
) -> Result<Vec<ModelInfo>, ErrorPayload> {
    log::debug!("ai_models provider_id={provider_id}");
    let result =
        ai.0.models(&data_dir(&data), &provider_id)
            .await
            .map_err(ai_payload);
    log_outcome("ai_models", &result, |models| {
        format!("models={}", models.len())
    });
    result
}

#[tauri::command]
async fn ai_default_model(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
) -> Result<Option<AiModelSelection>, ErrorPayload> {
    ai.0.default_model(&data_dir(&data))
        .await
        .map_err(ai_payload)
}

#[tauri::command]
async fn ai_default_model_set(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    selection: Option<AiModelSelection>,
) -> Result<Option<AiModelSelection>, ErrorPayload> {
    ai.0.set_default_model(&data_dir(&data), selection)
        .await
        .map_err(ai_payload)
}

#[tauri::command]
async fn ai_model_settings(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    selection: AiModelSelection,
) -> Result<AiModelSettings, ErrorPayload> {
    ai.0.model_settings(&data_dir(&data), selection)
        .await
        .map_err(ai_payload)
}

#[tauri::command]
async fn ai_model_settings_set(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    selection: AiModelSelection,
    settings: AiModelSettings,
) -> Result<AiModelSettings, ErrorPayload> {
    ai.0.set_model_settings(&data_dir(&data), selection, settings)
        .await
        .map_err(ai_payload)
}

#[tauri::command]
async fn ai_reconnect_key(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    operations: State<'_, Operations>,
    provider: String,
    id: String,
    key: Option<String>,
) -> Result<ProviderStatus, ErrorPayload> {
    let token = operations.running.register(&id, CancelToken::new())?;
    let result =
        ai.0.reconnect_key(&data_dir(&data), &provider, key.as_deref(), &token)
            .await;
    operations.running.finish(&id);
    result.map_err(ai_payload)
}

#[tauri::command]
async fn ai_feature_config_list(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
) -> Result<Vec<AiFeatureSummary>, ErrorPayload> {
    let result =
        ai.0.feature_configs(&data_dir(&data))
            .await
            .map_err(ai_payload);
    log_outcome("ai_feature_config_list", &result, |list| {
        format!(
            "configured={}",
            list.iter().filter(|s| s.config.is_some()).count()
        )
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn ai_feature_config_set(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    feature: AiFeature,
    provider_id: String,
    model_id: String,
    prompt_template: String,
    context_window: Option<u32>,
    reasoning_effort: Option<String>,
) -> Result<AiFeatureSummary, ErrorPayload> {
    log::debug!(
        "ai_feature_config_set feature={feature:?} provider_id={provider_id} model_id={model_id} prompt_chars={}",
        prompt_template.chars().count()
    );
    let config = AiFeatureConfig {
        feature,
        provider_id,
        model_id,
        prompt_template,
        context_window,
        reasoning_effort,
    };
    let result =
        ai.0.set_feature(&data_dir(&data), config)
            .await
            .map_err(ai_payload);
    log_outcome("ai_feature_config_set", &result, |summary| {
        format!("feature={:?}", summary.feature)
    });
    result
}

#[tauri::command]
async fn ai_feature_config_enable(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    feature: AiFeature,
    enabled: bool,
) -> Result<AiFeatureSummary, ErrorPayload> {
    log::debug!("ai_feature_config_enable feature={feature:?} enabled={enabled}");
    let result =
        ai.0.enable_feature(&data_dir(&data), feature, enabled)
            .await
            .map_err(ai_payload);
    log_outcome("ai_feature_config_enable", &result, |summary| {
        format!(
            "feature={:?} enabled={} available={}",
            summary.feature, summary.enabled, summary.available
        )
    });
    result
}

#[tauri::command]
async fn ai_feature_config_reset(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    feature: AiFeature,
) -> Result<AiFeatureSummary, ErrorPayload> {
    log::debug!("ai_feature_config_reset feature={feature:?}");
    let result =
        ai.0.reset_feature(&data_dir(&data), feature)
            .await
            .map_err(ai_payload);
    log_outcome("ai_feature_config_reset", &result, |summary| {
        format!("feature={:?}", summary.feature)
    });
    result
}

fn open_in_browser(url: &str) {
    if let Err(error) = std::process::Command::new("open").arg(url).spawn() {
        log::warn!("could not open the sign-in page: {error}");
    }
}

fn stage_name(stage: &AiSignInStage) -> &'static str {
    match stage {
        AiSignInStage::Browser { .. } => "browser",
        AiSignInStage::DeviceCode { .. } => "device_code",
        AiSignInStage::Completed { .. } => "completed",
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn ai_sign_in<R: Runtime>(
    app: AppHandle<R>,
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    operations: State<'_, Operations>,
    provider: String,
    id: String,
    method: AiSignInMethod,
    reconnect: Option<bool>,
) -> Result<ProviderStatus, ErrorPayload> {
    log::debug!("ai_sign_in provider={provider} id={id} method={method:?}");
    let token = operations.running.register(&id, CancelToken::new())?;
    let emitter = app.clone();
    let (operation, target) = (id.clone(), provider.clone());
    let on_stage = move |stage| {
        log::debug!(
            "ai-sign-in operation={operation} stage={}",
            stage_name(&stage)
        );
        if let AiSignInStage::Browser { url } = &stage {
            open_in_browser(url);
        }
        let event = AiSignInEvent {
            operation: operation.clone(),
            provider: target.clone(),
            stage,
        };
        if let Err(error) = emitter.emit(AI_SIGN_IN_EVENT, event) {
            log::warn!("could not emit {AI_SIGN_IN_EVENT}: {error}");
        }
    };
    let dir = data_dir(&data);
    let result = if reconnect == Some(true) {
        ai.0.reconnect_subscription(&dir, &provider, method, &token, &on_stage)
            .await
    } else {
        ai.0.sign_in(&dir, &provider, method, &token, &on_stage)
            .await
    }
    .map_err(ai_payload);
    operations.running.finish(&id);
    log_outcome("ai_sign_in", &result, |status| format!("{status:?}"));
    result
}

#[tauri::command]
async fn ai_generate_commit_message<R: Runtime>(
    app: AppHandle<R>,
    ai: State<'_, AiState>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
) -> Result<CommitDraft, ErrorPayload> {
    generate_commit_draft(app, ai, log, operations, path, id, false).await
}

#[tauri::command]
async fn ai_generate_amend_message<R: Runtime>(
    app: AppHandle<R>,
    ai: State<'_, AiState>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
) -> Result<CommitDraft, ErrorPayload> {
    generate_commit_draft(app, ai, log, operations, path, id, true).await
}

async fn generate_commit_draft<R: Runtime>(
    app: AppHandle<R>,
    ai: State<'_, AiState>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    amend: bool,
) -> Result<CommitDraft, ErrorPayload> {
    let name = if amend {
        "ai_generate_amend_message"
    } else {
        "ai_generate_commit_message"
    };
    log::debug!("{name} path={path} id={id}");
    let selection =
        ai.0.resolve(&app.state::<DataDir>().0, AiFeature::GenerateCommit)
            .await
            .map_err(ai_payload)?;
    let target = path.clone();
    let context = blocking(move || {
        if amend {
            yforge_core::amend_commit_context(Path::new(&target))
        } else {
            yforge_core::commit_context(Path::new(&target))
        }
    })
    .await?;
    let call = AiCall {
        app: &app,
        log: log.inner(),
        registry: &operations.running,
        repo: &path,
        operation: OperationKind::AiCommitMessage,
        selection: &selection,
        id: &id,
    };
    let result = call
        .run(|token| {
            let (ai, selection, context) = (&ai.0, &selection, &context);
            async move { ai.commit_message(selection, context, &token).await }
        })
        .await;
    log_outcome(name, &result, |draft| {
        format!(
            "summary_chars={} trimmed={} excluded={} truncated={}",
            draft.summary.chars().count(),
            draft.summary_trimmed,
            draft.excluded.len(),
            draft.truncated.len()
        )
    });
    result
}

#[tauri::command]
async fn ai_propose_recompose<R: Runtime>(
    app: AppHandle<R>,
    ai: State<'_, AiState>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    base: String,
) -> Result<RecomposeProposal, ErrorPayload> {
    log::debug!("ai_propose_recompose path={path} id={id} base={base}");
    let selection =
        ai.0.resolve(&app.state::<DataDir>().0, AiFeature::Recompose)
            .await
            .map_err(ai_payload)?;
    let target = path.clone();
    let preview =
        blocking(move || yforge_core::recompose_preview(Path::new(&target), &base)).await?;
    let call = AiCall {
        app: &app,
        log: log.inner(),
        registry: &operations.running,
        repo: &path,
        operation: OperationKind::AiRecompose,
        selection: &selection,
        id: &id,
    };
    let result = call
        .run(|token| {
            let (ai, selection, preview) = (&ai.0, &selection, &preview);
            async move { ai.recompose(selection, preview, &token).await }
        })
        .await;
    log_outcome("ai_propose_recompose", &result, |proposal| {
        format!(
            "groups={} excluded={}",
            proposal.groups.len(),
            proposal.excluded.len()
        )
    });
    result
}

#[tauri::command]
async fn ai_propose_conflict<R: Runtime>(
    app: AppHandle<R>,
    ai: State<'_, AiState>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    file: String,
) -> Result<ConflictProposal, ErrorPayload> {
    log::debug!("ai_propose_conflict path={path} id={id} file={file}");
    let selection =
        ai.0.resolve(&app.state::<DataDir>().0, AiFeature::ConflictFix)
            .await
            .map_err(ai_payload)?;
    let target = path.clone();
    let conflict: ConflictFile =
        blocking(move || yforge_core::conflict_file(Path::new(&target), &file)).await?;
    let call = AiCall {
        app: &app,
        log: log.inner(),
        registry: &operations.running,
        repo: &path,
        operation: OperationKind::AiConflict,
        selection: &selection,
        id: &id,
    };
    let result = call
        .run(|token| {
            let (ai, selection, conflict) = (&ai.0, &selection, &conflict);
            async move { ai.conflict(selection, conflict, &token).await }
        })
        .await;
    log_outcome("ai_propose_conflict", &result, |proposal| {
        format!("regions={}", proposal.regions.len())
    });
    result
}

#[tauri::command]
async fn ai_explain_changes<R: Runtime>(
    app: AppHandle<R>,
    ai: State<'_, AiState>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
) -> Result<Explanation, ErrorPayload> {
    log::debug!("ai_explain_changes path={path} id={id}");
    let selection =
        ai.0.resolve(&app.state::<DataDir>().0, AiFeature::ExplainChanges)
            .await
            .map_err(ai_payload)?;
    let target = path.clone();
    let context =
        blocking(move || yforge_core::working_changes_context(Path::new(&target))).await?;
    let call = AiCall {
        app: &app,
        log: log.inner(),
        registry: &operations.running,
        repo: &path,
        operation: OperationKind::AiExplainChanges,
        selection: &selection,
        id: &id,
    };
    let result = call
        .run(|token| {
            let (ai, selection, context) = (&ai.0, &selection, &context);
            async move { ai.explain(selection, context, &token).await }
        })
        .await;
    log_outcome("ai_explain_changes", &result, explanation_summary);
    result
}

fn explanation_summary(explanation: &Explanation) -> String {
    format!(
        "items={} excluded={} truncated={}",
        explanation.items.len(),
        explanation.excluded.len(),
        explanation.truncated.len()
    )
}

#[tauri::command]
async fn ai_explain_commit<R: Runtime>(
    app: AppHandle<R>,
    ai: State<'_, AiState>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
    sha: String,
) -> Result<Explanation, ErrorPayload> {
    log::debug!("ai_explain_commit path={path} id={id} sha={sha}");
    let selection =
        ai.0.resolve(&app.state::<DataDir>().0, AiFeature::ExplainCommit)
            .await
            .map_err(ai_payload)?;
    let target = path.clone();
    let context =
        blocking(move || yforge_core::commit_changes_context(Path::new(&target), &sha)).await?;
    let call = AiCall {
        app: &app,
        log: log.inner(),
        registry: &operations.running,
        repo: &path,
        operation: OperationKind::AiExplainCommit,
        selection: &selection,
        id: &id,
    };
    let result = call
        .run(|token| {
            let (ai, selection, context) = (&ai.0, &selection, &context);
            async move { ai.explain(selection, context, &token).await }
        })
        .await;
    log_outcome("ai_explain_commit", &result, explanation_summary);
    result
}

#[tauri::command]
async fn ai_compose_commits<R: Runtime>(
    app: AppHandle<R>,
    ai: State<'_, AiState>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
) -> Result<ComposeProposal, ErrorPayload> {
    log::debug!("ai_compose_commits path={path} id={id}");
    let selection =
        ai.0.resolve(&app.state::<DataDir>().0, AiFeature::ComposeCommits)
            .await
            .map_err(ai_payload)?;
    let target = path.clone();
    let context =
        blocking(move || yforge_core::working_changes_context(Path::new(&target))).await?;
    let call = AiCall {
        app: &app,
        log: log.inner(),
        registry: &operations.running,
        repo: &path,
        operation: OperationKind::AiComposeCommits,
        selection: &selection,
        id: &id,
    };
    let result = call
        .run(|token| {
            let (ai, selection, context) = (&ai.0, &selection, &context);
            async move { ai.compose(selection, context, &token).await }
        })
        .await;
    log_outcome("ai_compose_commits", &result, |proposal| {
        format!(
            "groups={} excluded={} truncated={}",
            proposal.groups.len(),
            proposal.excluded.len(),
            proposal.truncated.len()
        )
    });
    result
}

#[tauri::command]
async fn compose_apply<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    groups: Vec<ComposeGroup>,
) -> Result<Vec<String>, ErrorPayload> {
    log::debug!("compose_apply path={path} groups={}", groups.len());
    let target = path.clone();
    let planned = path.clone();
    let count = groups.len();
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::ComposeCommits, true, true),
            move |created: &Vec<String>| {
                format!(
                    "Composed {}{}",
                    counted(created.len(), "commit"),
                    created
                        .last()
                        .map(|sha| format!(" ending at {}", short(sha)))
                        .unwrap_or_default()
                )
            },
            state_of(&path),
            move || yforge_core::compose_apply(Path::new(&target), &groups),
            move |before, _| {
                let after = yforge_core::capture_state(Path::new(&planned))?;
                Ok(yforge_core::plan_compose(&before, &after, count))
            },
        )
        .await;
    log_outcome("compose_apply", &result, |created| {
        format!("commits={}", created.len())
    });
    result
}

#[tauri::command]
async fn ai_stash_message<R: Runtime>(
    app: AppHandle<R>,
    ai: State<'_, AiState>,
    log: State<'_, ActivityLog>,
    operations: State<'_, Operations>,
    path: String,
    id: String,
) -> Result<StashDraft, ErrorPayload> {
    log::debug!("ai_stash_message path={path} id={id}");
    let selection =
        ai.0.resolve(&app.state::<DataDir>().0, AiFeature::StashMessage)
            .await
            .map_err(ai_payload)?;
    let target = path.clone();
    let context =
        blocking(move || yforge_core::working_changes_context(Path::new(&target))).await?;
    let call = AiCall {
        app: &app,
        log: log.inner(),
        registry: &operations.running,
        repo: &path,
        operation: OperationKind::AiStashMessage,
        selection: &selection,
        id: &id,
    };
    let result = call
        .run(|token| {
            let (ai, selection, context) = (&ai.0, &selection, &context);
            async move { ai.stash_message(selection, context, &token).await }
        })
        .await;
    log_outcome("ai_stash_message", &result, |draft| {
        format!(
            "summary_chars={} excluded={} truncated={}",
            draft.summary.chars().count(),
            draft.excluded.len(),
            draft.truncated.len()
        )
    });
    result
}

#[tauri::command]
async fn ai_pull_request_context(
    data: State<'_, DataDir>,
    ai: State<'_, AiState>,
    path: String,
    source: String,
    target: String,
) -> Result<PullRequestDisclosure, ErrorPayload> {
    log::debug!("ai_pull_request_context path={path} source={source} target={target}");
    let result = async {
        let selection =
            ai.0.resolve(&data_dir(&data), AiFeature::ComposePullRequest)
                .await
                .map_err(ai_payload)?;
        let context = blocking(move || {
            yforge_core::pull_request_context(
                Path::new(&path),
                &source,
                &target,
                &CancelToken::new(),
            )
        })
        .await?;
        Ok(ai.0.pull_request_disclosure(&selection, &context))
    }
    .await;
    log_outcome("ai_pull_request_context", &result, |sent| {
        format!("commits={} files={}", sent.commit_messages, sent.files)
    });
    result
}

#[tauri::command]
async fn ai_compose_pull_request<R: Runtime>(
    app: AppHandle<R>,
    path: String,
    id: String,
    source: String,
    target: String,
    template: String,
    expected_model: Option<AiModelSelection>,
) -> Result<PullRequestDraft, ErrorPayload> {
    log::debug!("ai_compose_pull_request path={path} id={id} source={source} target={target}");
    let result =
        compose_pull_request(&app, path, id, source, target, template, expected_model).await;
    log_outcome("ai_compose_pull_request", &result, |draft| {
        format!("title_trimmed={}", draft.title_trimmed)
    });
    result
}

async fn compose_pull_request<R: Runtime>(
    app: &AppHandle<R>,
    path: String,
    id: String,
    source: String,
    target: String,
    template: String,
    expected_model: Option<AiModelSelection>,
) -> Result<PullRequestDraft, ErrorPayload> {
    let ai = app.state::<AiState>();
    let log = app.state::<ActivityLog>();
    let operations = app.state::<Operations>();
    let selection =
        ai.0.resolve(&app.state::<DataDir>().0, AiFeature::ComposePullRequest)
            .await
            .map_err(ai_payload)?;
    if expected_model.is_some_and(|expected| {
        expected.provider_id != selection.config.id || expected.model_id != selection.model
    }) {
        return Err(ai_payload(AiError::NotConfigured {
            detail: "The AI provider or model changed. Review what Generate sends and try again."
                .to_owned(),
        }));
    }
    let call = AiCall {
        app,
        log: log.inner(),
        registry: &operations.running,
        repo: &path,
        operation: OperationKind::AiComposePullRequest,
        selection: &selection,
        id: &id,
    };
    let target_path = path.clone();
    call.run(|token| {
        let (ai, selection) = (&ai.0, &selection);
        async move {
            let context_token = token.clone();
            let context = tauri::async_runtime::spawn_blocking(move || {
                yforge_core::pull_request_context(
                    Path::new(&target_path),
                    &source,
                    &target,
                    &context_token,
                )
            })
            .await
            .map_err(|error| AiError::invalid(error.to_string()))??;
            ai.pull_request(selection, &context, &template, &token)
                .await
        }
    })
    .await
}

#[tauri::command]
async fn reflog_refs(path: String) -> Result<Vec<String>, ErrorPayload> {
    log::debug!("reflog_refs path={path}");
    let result = blocking(move || yforge_core::reflog_refs(Path::new(&path))).await;
    log_outcome("reflog_refs", &result, |refs| {
        format!("refs={}", refs.len())
    });
    result
}

#[tauri::command]
async fn reflog_list(
    path: String,
    reference: String,
    before: Option<u32>,
    limit: u32,
) -> Result<Vec<ReflogEntry>, ErrorPayload> {
    log::debug!("reflog_list path={path} reference={reference} before={before:?} limit={limit}");
    let result =
        blocking(move || yforge_core::reflog_list(Path::new(&path), &reference, before, limit))
            .await;
    log_outcome("reflog_list", &result, |entries| {
        format!("entries={}", entries.len())
    });
    result
}

#[tauri::command]
async fn lost_commits(
    operations: State<'_, Operations>,
    path: String,
    id: Option<String>,
) -> Result<Vec<LostCommit>, ErrorPayload> {
    log::debug!("lost_commits path={path} id={id:?}");
    let token = match &id {
        Some(id) => operations.running.register(id, CancelToken::new())?,
        None => CancelToken::new(),
    };
    let result =
        blocking(move || yforge_core::lost_commits(Path::new(&path), &token, LOST_COMMITS_TIMEOUT))
            .await;
    if let Some(id) = &id {
        operations.running.finish(id);
    }
    log_outcome("lost_commits", &result, |found| {
        format!("found={}", found.len())
    });
    result
}

#[tauri::command]
async fn restore_as_branch<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    sha: String,
    name: String,
) -> Result<(), ErrorPayload> {
    log::debug!("restore_as_branch path={path} sha={sha} name={name}");
    let target = path.clone();
    let created = name.clone();
    let label = format!("Restored {} as branch {name}", short(&sha));
    let tip = sha.clone();
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::RestoreBranch, true, true),
            move |()| label,
            {
                let path = path.clone();
                move || yforge_core::head_ref(Path::new(&path))
            },
            move || yforge_core::create_branch(Path::new(&target), &name, Some(&sha), false),
            move |before, ()| {
                Ok(yforge_core::plan_branch_create(
                    &created, &tip, &before, false,
                ))
            },
        )
        .await;
    log_outcome("restore_as_branch", &result, |()| String::new());
    result
}

#[tauri::command]
async fn restore_checkout<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    sha: String,
) -> Result<(), ErrorPayload> {
    log::debug!("restore_checkout path={path} sha={sha}");
    let target = path.clone();
    let planned = path.clone();
    let label = format!("Checked out {} (detached)", short(&sha));
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::RestoreCheckout, true, true),
            move |()| label,
            {
                let path = path.clone();
                move || yforge_core::head_ref(Path::new(&path))
            },
            move || {
                yforge_core::checkout(Path::new(&target), &CheckoutTarget::Commit { sha }, false)
                    .map(drop)
            },
            move |before, ()| {
                let after = yforge_core::head_ref(Path::new(&planned))?;
                Ok(yforge_core::plan_checkout(&before, &after, false))
            },
        )
        .await;
    log_outcome("restore_checkout", &result, |()| String::new());
    result
}

#[tauri::command]
async fn restore_reset<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    sha: String,
    mode: ResetMode,
) -> Result<(), ErrorPayload> {
    log::debug!("restore_reset path={path} sha={sha} mode={mode:?}");
    let location = path.clone();
    let planned = path.clone();
    let label = format!("Reset ({mode:?}) the current branch to {}", short(&sha));
    let result = recorder(&app, &log)
        .tracked(
            track(&path, OperationKind::RestoreReset, true, true),
            move |()| label,
            state_of(&path),
            move || yforge_core::reset(Path::new(&location), &sha, mode),
            move |before, ()| {
                let after = yforge_core::capture_state(Path::new(&planned))?;
                Ok(yforge_core::plan_reset(&before, &after, mode))
            },
        )
        .await;
    log_outcome("restore_reset", &result, |()| String::new());
    result
}

#[tauri::command]
async fn snapshots_list(path: String) -> Result<Vec<SnapshotInfo>, ErrorPayload> {
    log::debug!("snapshots_list path={path}");
    let result = blocking(move || yforge_core::snapshots_list(Path::new(&path))).await;
    log_outcome("snapshots_list", &result, |listed| {
        format!("snapshots={}", listed.len())
    });
    result
}

#[tauri::command]
async fn snapshot_files(
    path: String,
    reference: String,
) -> Result<Vec<SnapshotChange>, ErrorPayload> {
    log::debug!("snapshot_files path={path} reference={reference}");
    let result =
        blocking(move || yforge_core::snapshot_changed_files(Path::new(&path), &reference)).await;
    log_outcome("snapshot_files", &result, |files| {
        format!("files={}", files.len())
    });
    result
}

#[tauri::command]
async fn snapshot_restore_files<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    reference: String,
    files: Vec<String>,
) -> Result<String, ErrorPayload> {
    log::debug!("snapshot_restore_files path={path} reference={reference} files={files:?}");
    let target = path.clone();
    let count = files.len();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::RestoreSnapshot, true, true),
            move |_: &String| format!("Restored {} from a snapshot", counted(count, "file")),
            move || yforge_core::snapshot_restore_files(Path::new(&target), &reference, &files),
        )
        .await;
    log_outcome("snapshot_restore_files", &result, |safety| {
        format!("safety={safety}")
    });
    result
}

#[tauri::command]
async fn snapshot_restore_all<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    reference: String,
    force: bool,
) -> Result<String, ErrorPayload> {
    log::debug!("snapshot_restore_all path={path} reference={reference} force={force}");
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::RestoreSnapshot, true, true),
            |_: &String| "Restored a snapshot".to_owned(),
            move || yforge_core::snapshot_restore_all(Path::new(&target), &reference, force),
        )
        .await;
    log_outcome("snapshot_restore_all", &result, |safety| {
        format!("safety={safety}")
    });
    result
}

#[tauri::command]
async fn snapshot_delete<R: Runtime>(
    app: AppHandle<R>,
    log: State<'_, ActivityLog>,
    path: String,
    reference: String,
) -> Result<(), ErrorPayload> {
    log::debug!("snapshot_delete path={path} reference={reference}");
    let target = path.clone();
    let result = recorder(&app, &log)
        .recorded(
            track(&path, OperationKind::DeleteSnapshot, false, true),
            move |()| "Deleted a snapshot".to_owned(),
            move || yforge_core::snapshot_delete(Path::new(&target), &reference),
        )
        .await;
    log_outcome("snapshot_delete", &result, |()| String::new());
    result
}

fn platform_payload(error: yforge_platform::PlatformError) -> ErrorPayload {
    ErrorPayload::from(CoreError::from(error))
}

async fn matched_repo(
    platform: &State<'_, PlatformState>,
    data: &State<'_, DataDir>,
    path: String,
) -> Result<MatchedRepo, ErrorPayload> {
    let service = platform.0.clone();
    let dir = data_dir(data);
    blocking(move || {
        service
            .require_repo(&dir, Path::new(&path))
            .map_err(CoreError::from)
    })
    .await
}

#[tauri::command]
async fn platform_connections_list(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
) -> Result<Vec<PlatformConnection>, ErrorPayload> {
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || service.list(&dir).map_err(CoreError::from)).await;
    log_outcome("platform_connections_list", &result, |list| {
        format!("connections={}", list.len())
    });
    result
}

#[tauri::command]
async fn platform_connection_add(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    kind: PlatformKind,
    host: String,
    name: String,
    token: String,
    insecure_tls: bool,
) -> Result<PlatformConnection, ErrorPayload> {
    log::debug!(
        "platform_connection_add kind={kind:?} host={host} name={name:?} insecure_tls={insecure_tls} token=<redacted>"
    );
    let input = NewConnection {
        kind,
        host,
        name,
        token,
        insecure_tls,
    };
    let result = platform
        .0
        .add(&data_dir(&data), input)
        .await
        .map_err(platform_payload);
    log_outcome("platform_connection_add", &result, |connection| {
        format!("id={}", connection.id)
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn platform_oauth_sign_in<R: Runtime>(
    app: AppHandle<R>,
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    operations: State<'_, Operations>,
    operation_id: String,
    existing_id: Option<String>,
    kind: PlatformKind,
    host: String,
    name: String,
    client_id: String,
    client_secret: Option<String>,
    insecure_tls: bool,
    method: PlatformOAuthMethod,
) -> Result<PlatformConnection, ErrorPayload> {
    log::debug!(
        "platform_oauth_sign_in operation_id={operation_id} existing_id={existing_id:?} kind={kind:?} host={host} name={name:?} client_id={client_id} insecure_tls={insecure_tls} method={method:?} client_secret=<redacted>"
    );
    let token = operations
        .running
        .register(&operation_id, CancelToken::new())?;
    let emitter = app.clone();
    let operation = operation_id.clone();
    let input = NewOAuthConnection {
        existing_id,
        kind,
        host,
        name,
        client_id,
        client_secret,
        insecure_tls,
    };
    let result = platform
        .0
        .sign_in_oauth(&data_dir(&data), input, method, &token, &move |stage| {
            if let PlatformOAuthStage::Browser { url } = &stage {
                open_in_browser(url);
            }
            let event = PlatformSignInEvent {
                operation: operation.clone(),
                stage,
            };
            if let Err(error) = emitter.emit(PLATFORM_SIGN_IN_EVENT, event) {
                log::warn!("could not emit {PLATFORM_SIGN_IN_EVENT}: {error}");
            }
        })
        .await
        .map_err(platform_payload);
    operations.running.finish(&operation_id);
    log_outcome("platform_oauth_sign_in", &result, |connection| {
        format!("id={}", connection.id)
    });
    result
}

#[tauri::command]
async fn platform_connection_remove(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    id: String,
) -> Result<(), ErrorPayload> {
    log::debug!("platform_connection_remove id={id}");
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || service.remove(&dir, &id).map_err(CoreError::from)).await;
    log_outcome("platform_connection_remove", &result, |()| String::new());
    result
}

#[tauri::command]
async fn platform_connection_test(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    id: String,
) -> Result<String, ErrorPayload> {
    log::debug!("platform_connection_test id={id}");
    let result = platform
        .0
        .test(&data_dir(&data), &id)
        .await
        .map_err(platform_payload);
    log_outcome("platform_connection_test", &result, |login| {
        format!("login={login}")
    });
    result
}

#[tauri::command]
async fn platform_repo_match(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    path: String,
) -> Result<Option<MatchedRepo>, ErrorPayload> {
    log::debug!("platform_repo_match path={path}");
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || {
        service
            .match_repo(&dir, Path::new(&path))
            .map_err(CoreError::from)
    })
    .await;
    log_outcome("platform_repo_match", &result, |matched| {
        format!("matched={}", matched.is_some())
    });
    result
}

#[tauri::command]
async fn platform_prs_list(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    path: String,
    state: PrFilter,
) -> Result<PullList, ErrorPayload> {
    log::debug!("platform_prs_list path={path} state={state:?}");
    let result = async {
        let matched = matched_repo(&platform, &data, path).await?;
        platform
            .0
            .prs_list(&matched, state)
            .await
            .map_err(platform_payload)
    }
    .await;
    log_outcome("platform_prs_list", &result, |list| {
        format!(
            "pulls={} total={:?} capped={}",
            list.pulls.len(),
            list.total,
            list.capped
        )
    });
    result
}

#[tauri::command]
async fn platform_pr_detail(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    path: String,
    number: i64,
) -> Result<PrDetail, ErrorPayload> {
    log::debug!("platform_pr_detail path={path} number={number}");
    let result = async {
        let matched = matched_repo(&platform, &data, path).await?;
        platform
            .0
            .pr_detail(&matched, number)
            .await
            .map_err(platform_payload)
    }
    .await;
    log_outcome("platform_pr_detail", &result, |detail| {
        format!("files={}", detail.files.len())
    });
    result
}

#[tauri::command]
async fn platform_pr_checks(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    path: String,
    number: i64,
) -> Result<Option<PullChecks>, ErrorPayload> {
    log::debug!("platform_pr_checks path={path} number={number}");
    let result = async {
        let service = platform.0.clone();
        let dir = data_dir(&data);
        let matched = blocking(move || {
            service
                .match_repo(&dir, Path::new(&path))
                .map_err(CoreError::from)
        })
        .await?;
        platform
            .0
            .pr_checks(matched.as_ref(), number)
            .await
            .map_err(platform_payload)
    }
    .await;
    log_outcome("platform_pr_checks", &result, |checks| match checks {
        Some(checks) => format!(
            "passing={} failing={} pending={}",
            checks.passing, checks.failing, checks.pending
        ),
        None => "checks=none".to_owned(),
    });
    result
}

#[tauri::command]
async fn platform_pr_create(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    path: String,
    input: CreatePull,
) -> Result<PullRequest, ErrorPayload> {
    log::debug!(
        "platform_pr_create path={path} source={} target={}",
        input.source_ref,
        input.target_ref
    );
    let result = async {
        let matched = matched_repo(&platform, &data, path).await?;
        platform
            .0
            .pr_create(&matched, &input)
            .await
            .map_err(platform_payload)
    }
    .await;
    log_outcome("platform_pr_create", &result, |pull| {
        format!("number={}", pull.number)
    });
    result
}

#[tauri::command]
async fn platform_pr_merge(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    path: String,
    number: i64,
) -> Result<PullRequest, ErrorPayload> {
    log::debug!("platform_pr_merge path={path} number={number}");
    let result = async {
        let matched = matched_repo(&platform, &data, path).await?;
        platform
            .0
            .pr_merge(&matched, number)
            .await
            .map_err(platform_payload)
    }
    .await;
    log_outcome("platform_pr_merge", &result, |pull| {
        format!("number={} state={:?}", pull.number, pull.state)
    });
    result
}

#[tauri::command]
async fn jira_connections_list(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
) -> Result<Vec<JiraConnection>, ErrorPayload> {
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || service.jira_list(&dir).map_err(CoreError::from)).await;
    log_outcome("jira_connections_list", &result, |list| {
        format!("connections={}", list.len())
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_connection_add(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    kind: JiraKind,
    site: String,
    email: Option<String>,
    token: String,
) -> Result<JiraConnection, ErrorPayload> {
    log::debug!("jira_connection_add kind={kind:?} site={site} email={email:?} token=<redacted>");
    let input = NewJiraConnection {
        kind,
        site,
        email,
        token,
    };
    let result = platform
        .0
        .jira_add(&data_dir(&data), input)
        .await
        .map_err(platform_payload);
    log_outcome("jira_connection_add", &result, |connection| {
        format!(
            "id={} projects={}",
            connection.id,
            connection.projects.len()
        )
    });
    result
}

#[tauri::command]
async fn jira_connection_remove(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    id: String,
) -> Result<(), ErrorPayload> {
    log::debug!("jira_connection_remove id={id}");
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || service.jira_remove(&dir, &id).map_err(CoreError::from)).await;
    log_outcome("jira_connection_remove", &result, |()| String::new());
    result
}

#[tauri::command]
async fn jira_connection_test(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    id: String,
) -> Result<String, ErrorPayload> {
    log::debug!("jira_connection_test id={id}");
    let result = platform
        .0
        .jira_test(&data_dir(&data), &id)
        .await
        .map_err(platform_payload);
    log_outcome("jira_connection_test", &result, |name| {
        format!("name={name}")
    });
    result
}

#[tauri::command]
async fn jira_field_problem(field: String, value: String) -> Result<Option<String>, ErrorPayload> {
    let result =
        blocking(move || Ok::<_, CoreError>(yforge_platform::jira_field_problem(&field, &value)))
            .await;
    log_outcome("jira_field_problem", &result, |problem| {
        format!("problem={}", problem.is_some())
    });
    result
}

#[tauri::command]
async fn jira_my_issues(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    id: String,
) -> Result<JiraIssueList, ErrorPayload> {
    log::debug!("jira_my_issues id={id}");
    let result = platform
        .0
        .jira_my_issues(&data_dir(&data), &id)
        .await
        .map_err(platform_payload);
    log_outcome("jira_my_issues", &result, |list| {
        format!(
            "issues={} total={:?} capped={}",
            list.issues.len(),
            list.total,
            list.capped
        )
    });
    result
}

#[tauri::command]
async fn jira_issues_lookup(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    keys: Vec<String>,
) -> Result<Vec<JiraIssueLookup>, ErrorPayload> {
    log::debug!("jira_issues_lookup keys={}", keys.len());
    let result = platform
        .0
        .jira_issues(&data_dir(&data), &keys)
        .await
        .map_err(platform_payload);
    log_outcome("jira_issues_lookup", &result, |found| {
        format!(
            "found={}",
            found.iter().filter(|lookup| lookup.issue.is_some()).count()
        )
    });
    result
}

#[tauri::command]
async fn jira_issue_keys(
    data: State<'_, DataDir>,
    texts: Vec<String>,
) -> Result<Vec<Vec<String>>, ErrorPayload> {
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::jira_issue_keys_in(&dir, &texts)).await;
    log_outcome("jira_issue_keys", &result, |keys| {
        format!("texts={}", keys.len())
    });
    result
}

#[tauri::command]
async fn jira_branch_name(key: String, summary: String) -> Result<String, ErrorPayload> {
    let result =
        blocking(move || Ok::<_, CoreError>(yforge_core::jira_branch_name(&key, &summary))).await;
    log_outcome("jira_branch_name", &result, |name| format!("name={name}"));
    result
}

fn atlassian_oauth_stage_name(stage: &AtlassianOAuthStage) -> &'static str {
    match stage {
        AtlassianOAuthStage::Browser { .. } => "browser",
        AtlassianOAuthStage::Exchanging => "exchanging",
        AtlassianOAuthStage::DiscoveringSites => "discovering_sites",
        AtlassianOAuthStage::Completed => "completed",
    }
}

#[tauri::command]
async fn atlassian_oauth_options(
    platform: State<'_, PlatformState>,
) -> Result<AtlassianOAuthOptions, ErrorPayload> {
    let options = platform.0.atlassian_oauth_options();
    log::debug!(
        "atlassian_oauth_options hosted_available={} default_callback_port={}",
        options.hosted_available,
        options.default_callback_port
    );
    Ok(options)
}

#[tauri::command]
async fn atlassian_accounts_list(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
) -> Result<Vec<AtlassianAccount>, ErrorPayload> {
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || {
        service
            .atlassian_accounts_list(&dir)
            .map_err(CoreError::from)
    })
    .await;
    log_outcome("atlassian_accounts_list", &result, |accounts| {
        format!("accounts={}", accounts.len())
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn atlassian_oauth_start<R: Runtime>(
    app: AppHandle<R>,
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    opener: State<'_, BrowserOpener>,
    operations: State<'_, Operations>,
    run_id: String,
    site_url: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    callback_port: Option<u16>,
) -> Result<AtlassianSignInResult, ErrorPayload> {
    log::debug!(
        "atlassian_oauth_start run_id={run_id} has_site_url={} client_id={client_id:?} callback_port={callback_port:?} client_secret=<redacted>",
        site_url.is_some()
    );
    let token = operations.running.register(&run_id, CancelToken::new())?;
    let emitter = app.clone();
    let open = opener.0.clone();
    let operation = run_id.clone();
    let custom = match (client_id, client_secret) {
        (None, None) => None,
        (cid, csec) => {
            let cid = cid.unwrap_or_default();
            let csec = csec.unwrap_or_default();
            if cid.trim().is_empty() && csec.trim().is_empty() {
                None
            } else {
                Some(CustomAtlassianOAuth {
                    client_id: cid,
                    client_secret: csec,
                    callback_port: callback_port.unwrap_or(0),
                })
            }
        }
    };
    let result = platform
        .0
        .atlassian_sign_in_for_site(
            &data_dir(&data),
            site_url.as_deref(),
            custom,
            &token,
            &move |stage| {
                log::debug!(
                    "atlassian_oauth_start run_id={operation} stage={}",
                    atlassian_oauth_stage_name(&stage)
                );
                let _ = emit_atlassian_oauth_stage(&emitter, &operation, &open, stage);
            },
        )
        .await
        .map(|(account, connections)| AtlassianSignInResult {
            account,
            sites: Vec::new(),
            connections,
        })
        .map_err(platform_payload);
    operations.running.finish(&run_id);
    log_outcome("atlassian_oauth_start", &result, |outcome| {
        format!(
            "account_id={} connections={}",
            outcome.account.id,
            outcome.connections.len()
        )
    });
    result
}

#[tauri::command]
fn atlassian_oauth_cancel(
    operations: State<'_, Operations>,
    run_id: String,
) -> Result<(), ErrorPayload> {
    let found = operations.running.cancel(&run_id);
    log::debug!("atlassian_oauth_cancel run_id={run_id} found={found}");
    Ok(())
}

fn contains_oauth_secret_param(url: &str) -> bool {
    let Some((_, query)) = url.split_once('?') else {
        return false;
    };
    let query = query.split('#').next().unwrap_or(query);
    query.split('&').any(|pair| {
        let key = pair.split('=').next().unwrap_or("").trim();
        key.eq_ignore_ascii_case("client_secret")
            || key.eq_ignore_ascii_case("access_token")
            || key.eq_ignore_ascii_case("refresh_token")
            || key.eq_ignore_ascii_case("code_verifier")
            || key.eq_ignore_ascii_case("code")
    })
}

fn sanitize_atlassian_oauth_stage(stage: AtlassianOAuthStage) -> Option<AtlassianOAuthStage> {
    match stage {
        AtlassianOAuthStage::Browser { url } => {
            if validate_open_url(&url).is_err() || contains_oauth_secret_param(&url) {
                log::warn!("refused unsafe Atlassian OAuth browser URL");
                return None;
            }
            Some(AtlassianOAuthStage::Browser { url })
        }
        other => Some(other),
    }
}

pub fn emit_atlassian_oauth_stage<R: Runtime>(
    emitter: &AppHandle<R>,
    operation: &str,
    open: &OpenUrl,
    stage: AtlassianOAuthStage,
) -> bool {
    let Some(stage) = sanitize_atlassian_oauth_stage(stage) else {
        return false;
    };
    if matches!(stage, AtlassianOAuthStage::Exchanging) {
        focus_main_window(emitter);
    }
    if let AtlassianOAuthStage::Browser { url } = &stage {
        open(url);
    }
    let event = AtlassianOAuthEvent {
        operation: operation.to_owned(),
        stage,
    };
    if let Err(error) = emitter.emit(ATLASSIAN_OAUTH_STAGE_EVENT, event) {
        log::warn!("could not emit {ATLASSIAN_OAUTH_STAGE_EVENT}: {error}");
        return false;
    }
    true
}

fn focus_main_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        for result in [window.unminimize(), window.show(), window.set_focus()] {
            if let Err(error) = result {
                log::warn!("could not focus the main window: {error}");
            }
        }
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_mcp_connect_cloud<R: Runtime>(
    app: AppHandle<R>,
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    opener: State<'_, BrowserOpener>,
    operations: State<'_, Operations>,
    site_url: Option<String>,
    run_id: String,
) -> Result<JiraMcpConnectResult, ErrorPayload> {
    log::debug!(
        "jira_mcp_connect_cloud run_id={run_id} has_site_url={}",
        site_url.is_some()
    );
    let token = operations.running.register(&run_id, CancelToken::new())?;
    let emitter = app.clone();
    let open = opener.0.clone();
    let operation = run_id.clone();
    let result = platform
        .0
        .jira_mcp_connect_cloud(
            &data_dir(&data),
            site_url.as_deref(),
            &token,
            &move |stage| {
                log::debug!(
                    "jira_mcp_connect_cloud run_id={operation} stage={}",
                    atlassian_oauth_stage_name(&stage)
                );
                let Some(stage) = sanitize_atlassian_oauth_stage(stage) else {
                    return;
                };
                if matches!(stage, AtlassianOAuthStage::Exchanging) {
                    focus_main_window(&emitter);
                }
                if let AtlassianOAuthStage::Browser { url } = &stage {
                    open(url);
                }
                let event = AtlassianOAuthEvent {
                    operation: operation.clone(),
                    stage,
                };
                if let Err(error) = emitter.emit(ATLASSIAN_OAUTH_STAGE_EVENT, event) {
                    log::warn!("could not emit {ATLASSIAN_OAUTH_STAGE_EVENT}: {error}");
                }
            },
        )
        .await
        .map_err(platform_payload);
    operations.running.finish(&run_id);
    log_outcome("jira_mcp_connect_cloud", &result, |outcome| {
        format!(
            "account_id={} sites={}",
            outcome.user.account_id,
            outcome.sites.len()
        )
    });
    result
}

#[tauri::command]
async fn jira_mcp_accounts(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
) -> Result<Vec<JiraMcpAccountSummary>, ErrorPayload> {
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || service.jira_mcp_accounts(&dir).map_err(CoreError::from)).await;
    log_outcome("jira_mcp_accounts", &result, |accounts| {
        format!("accounts={}", accounts.len())
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_mcp_connect<R: Runtime>(
    app: AppHandle<R>,
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    opener: State<'_, BrowserOpener>,
    operations: State<'_, Operations>,
    site_url: String,
    run_id: String,
) -> Result<String, ErrorPayload> {
    log::debug!("jira_mcp_connect run_id={run_id}");
    let token = operations.running.register(&run_id, CancelToken::new())?;
    let emitter = app.clone();
    let open = opener.0.clone();
    let operation = run_id.clone();
    let result = platform
        .0
        .jira_mcp_connect(&data_dir(&data), &site_url, &token, &move |stage| {
            log::debug!(
                "jira_mcp_connect run_id={operation} stage={}",
                atlassian_oauth_stage_name(&stage)
            );
            let Some(stage) = sanitize_atlassian_oauth_stage(stage) else {
                return;
            };
            if matches!(stage, AtlassianOAuthStage::Exchanging) {
                focus_main_window(&emitter);
            }
            if let AtlassianOAuthStage::Browser { url } = &stage {
                open(url);
            }
            let event = AtlassianOAuthEvent {
                operation: operation.clone(),
                stage,
            };
            if let Err(error) = emitter.emit(ATLASSIAN_OAUTH_STAGE_EVENT, event) {
                log::warn!("could not emit {ATLASSIAN_OAUTH_STAGE_EVENT}: {error}");
            }
        })
        .await
        .map_err(platform_payload);
    operations.running.finish(&run_id);
    log_outcome("jira_mcp_connect", &result, |_| "connected=true".to_owned());
    result
}

#[tauri::command]
async fn jira_mcp_site(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
) -> Result<Option<String>, ErrorPayload> {
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || service.jira_mcp_site(&dir).map_err(CoreError::from)).await;
    log_outcome("jira_mcp_site", &result, |site| {
        format!("connected={}", site.is_some())
    });
    result
}

#[tauri::command]
async fn jira_mcp_issue(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    key: String,
) -> Result<JiraMcpIssue, ErrorPayload> {
    log::debug!("jira_mcp_issue");
    let result = platform
        .0
        .jira_mcp_issue(&data_dir(&data), &key)
        .await
        .map_err(platform_payload);
    log_outcome("jira_mcp_issue", &result, |issue| {
        format!("key={}", issue.key)
    });
    result
}

#[tauri::command]
async fn jira_mcp_issue_detail(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    account_id: String,
    cloud_id: String,
    key: String,
) -> Result<JiraMcpIssueDetail, ErrorPayload> {
    log::debug!("jira_mcp_issue_detail");
    let result = platform
        .0
        .jira_mcp_issue_detail(&data_dir(&data), &account_id, &cloud_id, &key)
        .await
        .map_err(platform_payload);
    log_outcome("jira_mcp_issue_detail", &result, |issue| {
        format!("key={}", issue.key)
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_mcp_search_issues(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    account_id: String,
    cloud_id: String,
    jql: String,
    max_results: Option<u32>,
    next_page_token: Option<String>,
) -> Result<JiraMcpSearchResult, ErrorPayload> {
    log::debug!("jira_mcp_search_issues");
    let result = platform
        .0
        .jira_mcp_search_issues(
            &data_dir(&data),
            &account_id,
            &cloud_id,
            &jql,
            max_results,
            next_page_token.as_deref(),
        )
        .await
        .map_err(platform_payload);
    log_outcome("jira_mcp_search_issues", &result, |res| {
        format!("issues={} is_last={}", res.issues.len(), res.is_last)
    });
    result
}

#[tauri::command]
async fn jira_mcp_list_projects(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    account_id: String,
    cloud_id: String,
) -> Result<Vec<JiraMcpProject>, ErrorPayload> {
    log::debug!("jira_mcp_list_projects");
    let result = platform
        .0
        .jira_mcp_list_projects(&data_dir(&data), &account_id, &cloud_id)
        .await
        .map_err(platform_payload);
    log_outcome("jira_mcp_list_projects", &result, |items| {
        format!("count={}", items.len())
    });
    result
}

#[tauri::command]
async fn jira_mcp_list_transitions(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    account_id: String,
    cloud_id: String,
    key: String,
) -> Result<Vec<JiraMcpTransition>, ErrorPayload> {
    log::debug!("jira_mcp_list_transitions");
    let result = platform
        .0
        .jira_mcp_list_transitions(&data_dir(&data), &account_id, &cloud_id, &key)
        .await
        .map_err(platform_payload);
    log_outcome("jira_mcp_list_transitions", &result, |items| {
        format!("count={}", items.len())
    });
    result
}

#[tauri::command]
async fn jira_mcp_list_comments(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    account_id: String,
    cloud_id: String,
    key: String,
) -> Result<Vec<JiraMcpComment>, ErrorPayload> {
    log::debug!("jira_mcp_list_comments");
    let result = platform
        .0
        .jira_mcp_list_comments(&data_dir(&data), &account_id, &cloud_id, &key)
        .await
        .map_err(platform_payload);
    log_outcome("jira_mcp_list_comments", &result, |items| {
        format!("count={}", items.len())
    });
    result
}

#[tauri::command]
async fn jira_mcp_list_assignable_users(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    account_id: String,
    cloud_id: String,
    key: Option<String>,
) -> Result<Vec<JiraMcpUser>, ErrorPayload> {
    log::debug!("jira_mcp_list_assignable_users");
    let result = platform
        .0
        .jira_mcp_list_assignable_users(&data_dir(&data), &account_id, &cloud_id, key.as_deref())
        .await
        .map_err(platform_payload);
    log_outcome("jira_mcp_list_assignable_users", &result, |items| {
        format!("count={}", items.len())
    });
    result
}

#[tauri::command]
async fn jira_mcp_list_remote_links(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    account_id: String,
    cloud_id: String,
    key: String,
) -> Result<Vec<JiraMcpRemoteLink>, ErrorPayload> {
    log::debug!("jira_mcp_list_remote_links");
    let result = platform
        .0
        .jira_mcp_list_remote_links(&data_dir(&data), &account_id, &cloud_id, &key)
        .await
        .map_err(platform_payload);
    log_outcome("jira_mcp_list_remote_links", &result, |items| {
        format!("count={}", items.len())
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_mcp_add_or_edit_comment(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    account_id: String,
    cloud_id: String,
    key: String,
    body: String,
    comment_id: Option<String>,
) -> Result<JiraMcpComment, ErrorPayload> {
    log::debug!("jira_mcp_add_or_edit_comment");
    let result = platform
        .0
        .jira_mcp_add_or_edit_comment(
            &data_dir(&data),
            &account_id,
            &cloud_id,
            &key,
            &body,
            comment_id.as_deref(),
        )
        .await
        .map_err(platform_payload);
    log_outcome("jira_mcp_add_or_edit_comment", &result, |comment| {
        format!("id={}", comment.id)
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_mcp_transition_issue(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    account_id: String,
    cloud_id: String,
    key: String,
    transition_id: String,
) -> Result<(), ErrorPayload> {
    log::debug!("jira_mcp_transition_issue");
    let result = platform
        .0
        .jira_mcp_transition_issue(
            &data_dir(&data),
            &account_id,
            &cloud_id,
            &key,
            &transition_id,
        )
        .await
        .map_err(platform_payload);
    log_outcome("jira_mcp_transition_issue", &result, |()| String::new());
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_mcp_edit_issue(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    account_id: String,
    cloud_id: String,
    key: String,
    input: JiraMcpIssueEditInput,
) -> Result<(), ErrorPayload> {
    log::debug!("jira_mcp_edit_issue");
    let result = platform
        .0
        .jira_mcp_edit_issue(&data_dir(&data), &account_id, &cloud_id, &key, &input)
        .await
        .map_err(platform_payload);
    log_outcome("jira_mcp_edit_issue", &result, |()| String::new());
    result
}

#[tauri::command]
async fn jira_mcp_disconnect_account(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    account_id: String,
) -> Result<(), ErrorPayload> {
    log::debug!("jira_mcp_disconnect_account account_id={account_id}");
    let result = platform
        .0
        .jira_mcp_disconnect_account(&data_dir(&data), &account_id)
        .await
        .map_err(platform_payload);
    log_outcome("jira_mcp_disconnect_account", &result, |()| String::new());
    result
}

#[tauri::command]
async fn jira_mcp_disconnect(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
) -> Result<(), ErrorPayload> {
    log::debug!("jira_mcp_disconnect");
    let result = platform
        .0
        .jira_mcp_disconnect(&data_dir(&data))
        .await
        .map_err(platform_payload);
    log_outcome("jira_mcp_disconnect", &result, |()| String::new());
    result
}

#[tauri::command]
async fn atlassian_account_remove(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    account_id: String,
) -> Result<(), ErrorPayload> {
    log::debug!("atlassian_account_remove account_id={account_id}");
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || {
        service
            .atlassian_account_remove(&dir, &account_id)
            .map_err(CoreError::from)
    })
    .await;
    log_outcome("atlassian_account_remove", &result, |()| String::new());
    result
}

#[tauri::command]
async fn jira_connection_set_enabled(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    id: String,
    enabled: bool,
) -> Result<(), ErrorPayload> {
    log::debug!("jira_connection_set_enabled id={id} enabled={enabled}");
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || {
        service
            .jira_connection_set_enabled(&dir, &id, enabled)
            .map_err(CoreError::from)
    })
    .await;
    log_outcome("jira_connection_set_enabled", &result, |()| String::new());
    result
}

#[tauri::command]
async fn jira_repo_binding_get(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    repo_path: String,
) -> Result<Option<RepoJiraBinding>, ErrorPayload> {
    log::debug!("jira_repo_binding_get repo_path={repo_path}");
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || {
        service
            .jira_repo_binding_get(&dir, &repo_path)
            .map_err(CoreError::from)
    })
    .await;
    log_outcome("jira_repo_binding_get", &result, |binding| {
        format!("bound={}", binding.is_some())
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_repo_binding_set(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    repo_path: String,
    connection_id: String,
    project_keys: Vec<String>,
    default_board_id: Option<i64>,
    branch_template: String,
    auto_transition_on_branch: Option<String>,
) -> Result<RepoJiraBinding, ErrorPayload> {
    log::debug!(
        "jira_repo_binding_set repo_path={repo_path} connection_id={connection_id} projects={} default_board_id={default_board_id:?}",
        project_keys.len()
    );
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || {
        service
            .jira_repo_binding_set(
                &dir,
                &repo_path,
                &connection_id,
                &project_keys,
                default_board_id,
                &branch_template,
                auto_transition_on_branch.as_deref(),
            )
            .map_err(CoreError::from)
    })
    .await;
    log_outcome("jira_repo_binding_set", &result, |binding| {
        format!(
            "connection_id={} projects={}",
            binding.connection_id,
            binding.project_keys.len()
        )
    });
    result
}

#[tauri::command]
async fn jira_repo_binding_remove(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    repo_path: String,
) -> Result<(), ErrorPayload> {
    log::debug!("jira_repo_binding_remove repo_path={repo_path}");
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || {
        service
            .jira_repo_binding_remove(&dir, &repo_path)
            .map_err(CoreError::from)
    })
    .await;
    log_outcome("jira_repo_binding_remove", &result, |()| String::new());
    result
}

#[tauri::command]
async fn jira_boards_list(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    project_key: Option<String>,
    refresh: bool,
) -> Result<Vec<JiraBoard>, ErrorPayload> {
    log::debug!(
        "jira_boards_list connection_id={connection_id} project_key={project_key:?} refresh={refresh}"
    );
    let result = platform
        .0
        .jira_boards_list(
            &data_dir(&data),
            &connection_id,
            project_key.as_deref(),
            refresh,
        )
        .await
        .map_err(platform_payload);
    log_outcome("jira_boards_list", &result, |boards| {
        format!("boards={}", boards.len())
    });
    result
}

#[tauri::command]
async fn jira_board_snapshot(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    board_id: Option<i64>,
    sprint_id: Option<i64>,
) -> Result<JiraBoardSnapshot, ErrorPayload> {
    log::debug!(
        "jira_board_snapshot connection_id={connection_id} board_id={board_id:?} sprint_id={sprint_id:?}"
    );
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || {
        service
            .jira_board_snapshot(&dir, &connection_id, board_id, sprint_id)
            .map_err(CoreError::from)
    })
    .await;
    log_outcome("jira_board_snapshot", &result, |snapshot| {
        format!(
            "boards={} issues={} outbox={}",
            snapshot.boards.len(),
            snapshot.issues.len(),
            snapshot.pending_outbox.len()
        )
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_board_sync(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    board_id: Option<i64>,
    sprint_id: Option<i64>,
    force_full: bool,
) -> Result<JiraBoardSnapshot, ErrorPayload> {
    log::debug!(
        "jira_board_sync connection_id={connection_id} board_id={board_id:?} sprint_id={sprint_id:?} force_full={force_full}"
    );
    let result = platform
        .0
        .jira_board_sync(
            &data_dir(&data),
            &connection_id,
            board_id,
            sprint_id,
            force_full,
        )
        .await
        .map_err(platform_payload);
    log_outcome("jira_board_sync", &result, |snapshot| {
        format!(
            "boards={} issues={} outbox={}",
            snapshot.boards.len(),
            snapshot.issues.len(),
            snapshot.pending_outbox.len()
        )
    });
    result
}

#[tauri::command]
async fn jira_issue_get(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    issue_key: String,
    refresh: bool,
) -> Result<JiraIssueFull, ErrorPayload> {
    log::debug!(
        "jira_issue_get connection_id={connection_id} issue_key={issue_key} refresh={refresh}"
    );
    let result = platform
        .0
        .jira_issue_get(&data_dir(&data), &connection_id, &issue_key, refresh)
        .await
        .map_err(platform_payload);
    log_outcome("jira_issue_get", &result, |full| {
        format!(
            "key={} comments={} transitions={}",
            full.issue.key,
            full.comments.len(),
            full.transitions.len()
        )
    });
    result
}

#[tauri::command]
async fn jira_issue_transitions(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    issue_key: String,
) -> Result<Vec<JiraTransition>, ErrorPayload> {
    log::debug!("jira_issue_transitions connection_id={connection_id} issue_key={issue_key}");
    let result = platform
        .0
        .jira_issue_transitions(&data_dir(&data), &connection_id, &issue_key)
        .await
        .map_err(platform_payload);
    log_outcome("jira_issue_transitions", &result, |transitions| {
        format!("transitions={}", transitions.len())
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_issue_transition(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    issue_key: String,
    transition_id: String,
    to_status_id: String,
    to_status_name: String,
    to_status_category: JiraStatusCategory,
    client_op_id: Option<String>,
) -> Result<JiraIssueFull, ErrorPayload> {
    log::debug!(
        "jira_issue_transition connection_id={connection_id} issue_key={issue_key} transition_id={transition_id} to_status_id={to_status_id}"
    );
    let result = platform
        .0
        .jira_issue_transition_idempotent(
            &data_dir(&data),
            &connection_id,
            &issue_key,
            &transition_id,
            &to_status_id,
            &to_status_name,
            to_status_category,
            client_op_id.as_deref(),
        )
        .await
        .map_err(platform_payload);
    log_outcome("jira_issue_transition", &result, |full| {
        format!(
            "key={} status={} outbox={}",
            full.issue.key,
            full.issue.status,
            full.pending_outbox.len()
        )
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_comment_add(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    issue_key: String,
    body_text: String,
    client_op_id: Option<String>,
) -> Result<JiraIssueFull, ErrorPayload> {
    log::debug!(
        "jira_comment_add connection_id={connection_id} issue_key={issue_key} body_len={}",
        body_text.len()
    );
    let result = platform
        .0
        .jira_comment_add_idempotent(
            &data_dir(&data),
            &connection_id,
            &issue_key,
            &body_text,
            client_op_id.as_deref(),
        )
        .await
        .map_err(platform_payload);
    log_outcome("jira_comment_add", &result, |full| {
        format!(
            "key={} comments={} outbox={}",
            full.issue.key,
            full.comments.len(),
            full.pending_outbox.len()
        )
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_comment_edit(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    issue_key: String,
    comment_id: String,
    body_text: String,
    client_op_id: Option<String>,
) -> Result<JiraIssueFull, ErrorPayload> {
    log::debug!(
        "jira_comment_edit connection_id={connection_id} issue_key={issue_key} comment_id={comment_id} body_len={}",
        body_text.len()
    );
    let result = platform
        .0
        .jira_comment_edit_idempotent(
            &data_dir(&data),
            &connection_id,
            &issue_key,
            &comment_id,
            &body_text,
            client_op_id.as_deref(),
        )
        .await
        .map_err(platform_payload);
    log_outcome("jira_comment_edit", &result, |full| {
        format!(
            "key={} comments={} outbox={}",
            full.issue.key,
            full.comments.len(),
            full.pending_outbox.len()
        )
    });
    result
}

#[tauri::command]
async fn jira_comment_delete(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    issue_key: String,
    comment_id: String,
) -> Result<JiraIssueFull, ErrorPayload> {
    log::debug!(
        "jira_comment_delete connection_id={connection_id} issue_key={issue_key} comment_id={comment_id}"
    );
    let result = platform
        .0
        .jira_comment_delete(&data_dir(&data), &connection_id, &issue_key, &comment_id)
        .await
        .map_err(platform_payload);
    log_outcome("jira_comment_delete", &result, |full| {
        format!(
            "key={} comments={} outbox={}",
            full.issue.key,
            full.comments.len(),
            full.pending_outbox.len()
        )
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_issue_assign(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    issue_key: String,
    account_id: Option<String>,
    display_name: Option<String>,
    client_op_id: Option<String>,
) -> Result<JiraIssueFull, ErrorPayload> {
    log::debug!(
        "jira_issue_assign connection_id={connection_id} issue_key={issue_key} account_id={account_id:?}"
    );
    let result = platform
        .0
        .jira_issue_assign_idempotent(
            &data_dir(&data),
            &connection_id,
            &issue_key,
            account_id.as_deref(),
            display_name.as_deref(),
            client_op_id.as_deref(),
        )
        .await
        .map_err(platform_payload);
    log_outcome("jira_issue_assign", &result, |full| {
        format!(
            "key={} assignee={:?} outbox={}",
            full.issue.key,
            full.issue.assignee,
            full.pending_outbox.len()
        )
    });
    result
}

#[tauri::command]
async fn jira_assignable_users(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    project_key: String,
) -> Result<Vec<JiraAssignableUser>, ErrorPayload> {
    log::debug!("jira_assignable_users connection_id={connection_id} project_key={project_key}");
    let result = platform
        .0
        .jira_assignable_users(&data_dir(&data), &connection_id, &project_key)
        .await
        .map_err(platform_payload);
    log_outcome("jira_assignable_users", &result, |users| {
        format!("users={}", users.len())
    });
    result
}

#[tauri::command]
async fn jira_outbox_list(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    issue_key: Option<String>,
) -> Result<Vec<JiraOutboxItem>, ErrorPayload> {
    log::debug!("jira_outbox_list connection_id={connection_id} issue_key={issue_key:?}");
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || {
        service
            .jira_outbox_list(&dir, &connection_id, issue_key.as_deref())
            .map_err(CoreError::from)
    })
    .await;
    log_outcome("jira_outbox_list", &result, |items| {
        format!("items={}", items.len())
    });
    result
}

#[tauri::command]
async fn jira_outbox_flush(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
) -> Result<Vec<JiraOutboxItem>, ErrorPayload> {
    log::debug!("jira_outbox_flush connection_id={connection_id}");
    let result = platform
        .0
        .jira_outbox_flush(&data_dir(&data), &connection_id)
        .await
        .map_err(platform_payload);
    log_outcome("jira_outbox_flush", &result, |items| {
        format!("remaining={}", items.len())
    });
    result
}

#[tauri::command]
async fn jira_outbox_retry(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    outbox_id: String,
) -> Result<Vec<JiraOutboxItem>, ErrorPayload> {
    log::debug!("jira_outbox_retry connection_id={connection_id} outbox_id={outbox_id}");
    let result = platform
        .0
        .jira_outbox_retry(&data_dir(&data), &connection_id, &outbox_id)
        .await
        .map_err(platform_payload);
    log_outcome("jira_outbox_retry", &result, |items| {
        format!("remaining={}", items.len())
    });
    result
}

#[tauri::command]
async fn jira_outbox_discard(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    outbox_id: String,
) -> Result<(), ErrorPayload> {
    log::debug!("jira_outbox_discard outbox_id={outbox_id}");
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || {
        service
            .jira_outbox_discard(&dir, &outbox_id)
            .map_err(CoreError::from)
    })
    .await;
    log_outcome("jira_outbox_discard", &result, |()| String::new());
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_cloud_connect<R: Runtime>(
    app: AppHandle<R>,
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    opener: State<'_, BrowserOpener>,
    operations: State<'_, Operations>,
    run_id: String,
    site_url: Option<String>,
) -> Result<JiraCloudConnectResult, ErrorPayload> {
    log::debug!(
        "jira_cloud_connect run_id={run_id} has_site_url={}",
        site_url.is_some()
    );
    let token = operations.running.register(&run_id, CancelToken::new())?;
    let emitter = app.clone();
    let open = opener.0.clone();
    let operation = run_id.clone();
    let result = platform
        .0
        .jira_cloud_connect(
            &data_dir(&data),
            site_url.as_deref(),
            &token,
            &move |stage| {
                log::debug!(
                    "jira_cloud_connect run_id={operation} stage={}",
                    atlassian_oauth_stage_name(&stage)
                );
                let Some(stage) = sanitize_atlassian_oauth_stage(stage) else {
                    return;
                };
                if matches!(stage, AtlassianOAuthStage::Exchanging) {
                    focus_main_window(&emitter);
                }
                if let AtlassianOAuthStage::Browser { url } = &stage {
                    open(url);
                }
                let event = AtlassianOAuthEvent {
                    operation: operation.clone(),
                    stage,
                };
                if let Err(error) = emitter.emit(ATLASSIAN_OAUTH_STAGE_EVENT, event) {
                    log::warn!("could not emit {ATLASSIAN_OAUTH_STAGE_EVENT}: {error}");
                }
            },
        )
        .await
        .map_err(platform_payload);
    operations.running.finish(&run_id);
    log_outcome("jira_cloud_connect", &result, |outcome| {
        format!(
            "account_id={} connections={}",
            outcome.account.id,
            outcome.connections.len()
        )
    });
    result
}

#[tauri::command]
async fn jira_accounts_list(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
) -> Result<Vec<AtlassianAccountSummary>, ErrorPayload> {
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || service.jira_accounts_list(&dir).map_err(CoreError::from)).await;
    log_outcome("jira_accounts_list", &result, |accounts| {
        format!("accounts={}", accounts.len())
    });
    result
}

#[tauri::command]
async fn jira_account_disconnect(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    account_id: String,
) -> Result<(), ErrorPayload> {
    log::debug!("jira_account_disconnect account_id={account_id}");
    let result = platform
        .0
        .jira_account_disconnect(&data_dir(&data), &account_id)
        .await
        .map_err(platform_payload);
    log_outcome("jira_account_disconnect", &result, |()| String::new());
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_issues_search(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    query: Option<String>,
    project_key: Option<String>,
    jql: Option<String>,
    limit: Option<u32>,
) -> Result<JiraIssueList, ErrorPayload> {
    log::debug!(
        "jira_issues_search connection_id={connection_id} has_query={} has_jql={} limit={limit:?}",
        query.is_some(),
        jql.is_some()
    );
    let result = platform
        .0
        .jira_issues_search(
            &data_dir(&data),
            &connection_id,
            query.as_deref(),
            project_key.as_deref(),
            jql.as_deref(),
            limit.map(|v| v as usize),
        )
        .await
        .map_err(platform_payload);
    log_outcome("jira_issues_search", &result, |list| {
        format!("issues={} capped={}", list.issues.len(), list.capped)
    });
    result
}

#[tauri::command]
async fn jira_issue_update(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    issue_key: String,
    update: JiraIssueUpdateInput,
) -> Result<JiraIssueFull, ErrorPayload> {
    log::debug!("jira_issue_update connection_id={connection_id} issue_key={issue_key}");
    let result = platform
        .0
        .jira_issue_update(&data_dir(&data), &connection_id, &issue_key, &update)
        .await
        .map_err(platform_payload);
    log_outcome("jira_issue_update", &result, |full| {
        format!(
            "key={} outbox={}",
            full.issue.key,
            full.pending_outbox.len()
        )
    });
    result
}

#[tauri::command]
async fn jira_draft_get(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    issue_key: String,
    kind: String,
) -> Result<Option<JiraIssueDraft>, ErrorPayload> {
    log::debug!("jira_draft_get connection_id={connection_id} issue_key={issue_key} kind={kind}");
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || {
        service
            .jira_draft_get(&dir, &connection_id, &issue_key, &kind)
            .map_err(CoreError::from)
    })
    .await;
    log_outcome("jira_draft_get", &result, |draft| {
        format!("present={}", draft.is_some())
    });
    result
}

#[tauri::command]
async fn jira_draft_save(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    draft: JiraIssueDraft,
) -> Result<JiraIssueDraft, ErrorPayload> {
    log::debug!(
        "jira_draft_save connection_id={} issue_key={} kind={}",
        draft.connection_id,
        draft.issue_key,
        draft.kind
    );
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || {
        service
            .jira_draft_save(&dir, &draft)
            .map_err(CoreError::from)
    })
    .await;
    log_outcome("jira_draft_save", &result, |saved| {
        format!("updated_at={}", saved.updated_at)
    });
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn jira_draft_delete(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    issue_key: String,
    kind: String,
) -> Result<(), ErrorPayload> {
    log::debug!(
        "jira_draft_delete connection_id={connection_id} issue_key={issue_key} kind={kind}"
    );
    let service = platform.0.clone();
    let dir = data_dir(&data);
    let result = blocking(move || {
        service
            .jira_draft_delete(&dir, &connection_id, &issue_key, &kind)
            .map_err(CoreError::from)
    })
    .await;
    log_outcome("jira_draft_delete", &result, |()| String::new());
    result
}

#[tauri::command]
async fn jira_attachment_download(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    connection_id: String,
    issue_key: String,
    attachment_id: String,
) -> Result<JiraAttachmentDownload, ErrorPayload> {
    log::debug!(
        "jira_attachment_download connection_id={connection_id} issue_key={issue_key} attachment_id={attachment_id}"
    );
    let result = platform
        .0
        .jira_attachment_download(&data_dir(&data), &connection_id, &issue_key, &attachment_id)
        .await
        .map_err(platform_payload);
    log_outcome("jira_attachment_download", &result, |dl| {
        format!("mode={}", dl.mode)
    });
    result
}

#[tauri::command]
async fn jira_issue_branches(
    repo_path: String,
    issue_key: String,
) -> Result<Vec<JiraRelatedBranch>, ErrorPayload> {
    log::debug!("jira_issue_branches issue_key={issue_key}");
    let result =
        blocking(move || yforge_core::jira_branches_for_issue(Path::new(&repo_path), &issue_key))
            .await;
    log_outcome("jira_issue_branches", &result, |branches| {
        format!("branches={}", branches.len())
    });
    result
}

#[tauri::command]
async fn platform_my_pulls(
    data: State<'_, DataDir>,
    platform: State<'_, PlatformState>,
    id: String,
) -> Result<LaunchpadPulls, ErrorPayload> {
    log::debug!("platform_my_pulls id={id}");
    let dir = data_dir(&data);
    let service = platform.0.clone();
    let result = async {
        let pulls = service
            .my_pulls(&dir, &id)
            .await
            .map_err(platform_payload)?;
        blocking(move || {
            service
                .locate_pulls(&dir, &id, pulls)
                .map_err(CoreError::from)
        })
        .await
    }
    .await;
    log_outcome("platform_my_pulls", &result, |list| {
        format!(
            "pulls={} total={:?} capped={}",
            list.pulls.len(),
            list.total,
            list.capped
        )
    });
    result
}

#[tauri::command]
async fn launchpad_wips(data: State<'_, DataDir>) -> Result<Vec<yforge_core::Wip>, ErrorPayload> {
    let dir = data_dir(&data);
    let result = blocking(move || yforge_core::launchpad_wips(&dir)).await;
    log_outcome("launchpad_wips", &result, |wips| {
        format!("wips={}", wips.len())
    });
    result
}

pub fn register<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    register_with_secrets(builder, Arc::new(Secrets::new(None)))
}

pub fn register_with_secrets<R: Runtime>(
    builder: tauri::Builder<R>,
    secrets: Arc<Secrets>,
) -> tauri::Builder<R> {
    let credentials: Arc<dyn SecretStore> = Arc::new(CachedStore::new(Arc::new(
        SqliteSecrets::new(secrets.clone()),
    )));
    let passphrases = Arc::new(CachedPassphrases::new(Arc::new(SqlitePassphrases::new(
        secrets.clone(),
    ))));
    let registrations = GitHostRegistrations::from_build().unwrap_or_else(|error| {
        log::error!("Git host OAuth and Web sign-in are off: YFORGE_GIT_HOST_REGISTRATIONS is invalid: {error}");
        GitHostRegistrations::default()
    });
    register_parts(
        builder.manage(secrets),
        Ai::new(credentials.clone()),
        PlatformService::new(credentials),
        passphrases,
        GitHostAuth::new(
            Arc::new(yforge_core::KeychainHostCredentials::new()),
            registrations,
        ),
        Arc::new(open_in_browser),
    )
}

fn memory_git_hosts() -> GitHostAuth {
    GitHostAuth::new(
        Arc::new(yforge_core::MemoryHostCredentials::default()),
        GitHostRegistrations::default(),
    )
}

pub fn register_with<R: Runtime>(
    builder: tauri::Builder<R>,
    ai: Ai,
    platform: PlatformService,
) -> tauri::Builder<R> {
    register_with_git_hosts(
        builder,
        ai,
        platform,
        memory_git_hosts(),
        Arc::new(open_in_browser),
    )
}

pub fn register_with_git_hosts<R: Runtime>(
    builder: tauri::Builder<R>,
    ai: Ai,
    platform: PlatformService,
    git_hosts: GitHostAuth,
    opener: OpenUrl,
) -> tauri::Builder<R> {
    let secrets = Arc::new(Secrets::new(None));
    register_parts(
        builder.manage(secrets.clone()),
        ai,
        platform,
        Arc::new(CachedPassphrases::new(Arc::new(SqlitePassphrases::new(
            secrets,
        )))),
        git_hosts,
        opener,
    )
}

pub fn register_with_passphrases<R: Runtime>(
    builder: tauri::Builder<R>,
    ai: Ai,
    platform: PlatformService,
    passphrases: Arc<dyn PassphraseStore>,
) -> tauri::Builder<R> {
    register_parts(
        builder,
        ai,
        platform,
        passphrases,
        memory_git_hosts(),
        Arc::new(open_in_browser),
    )
}

fn register_parts<R: Runtime>(
    builder: tauri::Builder<R>,
    ai: Ai,
    platform: PlatformService,
    passphrases: Arc<dyn PassphraseStore>,
    git_hosts: GitHostAuth,
    opener: OpenUrl,
) -> tauri::Builder<R> {
    builder
        .manage(GitHostState(Arc::new(git_hosts)))
        .manage(BrowserOpener(opener))
        .manage(SshPassphrases(passphrases))
        .manage(update::PendingUpdate::default())
        .manage(AiState(ai))
        .manage(PlatformState(Arc::new(platform)))
        .manage(PredictionState(Arc::new(MergePredictor::default())))
        .manage(WatchState::default())
        .manage(Operations::default())
        .manage(lsp::Sessions::default())
        .manage(terminal::Terminals::default())
        .manage(preview::PreviewServers::default())
        .manage(ActivityLog::default())
        .plugin(
            tauri::plugin::Builder::<R>::new("preview-guard")
                .on_navigation(|webview, url| {
                    let Some(servers) = webview.app_handle().try_state::<preview::PreviewServers>()
                    else {
                        return true;
                    };
                    servers.navigation_allowed(url)
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            app_info,
            launch_path,
            repo_open,
            repo_graph,
            graph_ref_row,
            search_commits,
            diff_file,
            diff_numstat,
            stage_files,
            unstage_files,
            stage_all,
            unstage_all,
            discard_files,
            discard_staged_files,
            ignore_paths,
            stage_hunk,
            unstage_hunk,
            discard_hunk,
            stage_lines,
            unstage_lines,
            discard_lines,
            commit,
            edit_head_message,
            amend_info,
            commit_details,
            commit_file_diff,
            revision_file_diff,
            file_history,
            file_blame,
            commit_tree_paths,
            tracked_files,
            revert_hunk,
            file_at_revision,
            preview::preview_start,
            preview::preview_stop,
            worktree_files,
            file_editable,
            file_create,
            file_save,
            file_delete,
            discard_all,
            patch_create,
            patch_apply,
            maintenance_run,
            stash_details,
            stash_file_diff,
            repo_ui_prefs_load,
            repo_ui_prefs_save,
            app_ui_prefs_load,
            app_ui_prefs_save,
            cli_install,
            checkout,
            check_branch_name,
            resolve_start_point,
            create_branch,
            rename_branch,
            branch_delete_preview,
            delete_branch,
            delete_branches,
            delete_remote_branch,
            set_upstream,
            stash_push,
            stash_push_paths,
            stash_rename,
            switch_stashes,
            switch_stash_restore,
            switch_stash_dismiss,
            stash_apply,
            stash_pop,
            stash_drop,
            drop_stashes,
            fetch,
            pull,
            pull_with_autostash,
            push,
            push_to,
            publish,
            push_plan,
            push_force,
            operation_cancel,
            auth_respond,
            operation_continue,
            operation_skip,
            operation_abort,
            mark_resolved,
            integration_preview,
            incoming_commits,
            branch_comparison,
            merge_prediction,
            pull_request_template,
            merge,
            rebase,
            rebase_plan,
            rebase_interactive,
            author_edit_preview,
            author_edit_apply,
            squash_commits,
            recompose_preview,
            recompose_apply,
            fast_forward,
            cherry_pick,
            revert,
            reset,
            create_tag,
            move_tag,
            delete_tag,
            delete_tags,
            push_tag,
            force_push_tag,
            delete_remote_tag,
            delete_tag_everywhere,
            conflict_file,
            conflict_resolve,
            conflict_take_side,
            conflict_reset,
            repo_watch,
            repo_unwatch,
            ssh_keys_list,
            ssh_public_key,
            git_hosts_list,
            git_host_save,
            git_host_remove,
            git_host_sign_in_options,
            git_host_oauth_sign_in,
            git_host_open_token_page,
            git_host_token_sign_in,
            git_host_sign_out,
            git_host_field_problem,
            git_host_default_key_path,
            git_host_generate_key,
            git_identity_for_url,
            submodule_list,
            submodule_add,
            submodule_update,
            submodule_deinit,
            submodule_stage,
            hooks_flow::hooks_list,
            hooks_flow::optional_hooks,
            hooks_flow::hook_read,
            hooks_flow::hook_approve,
            hooks_flow::hook_run,
            hooks_flow::git_flow_config,
            hooks_flow::git_flow_init,
            hooks_flow::git_flow_start,
            hooks_flow::git_flow_finish,
            worktree_list,
            worktree_suggest_path,
            worktree_create,
            worktree_remove,
            worktree_integrate,
            reflog_refs,
            reflog_list,
            lost_commits,
            restore_as_branch,
            restore_checkout,
            restore_reset,
            snapshots_list,
            snapshot_files,
            snapshot_restore_files,
            snapshot_restore_all,
            snapshot_delete,
            clone_repo,
            init_repo,
            settings_load,
            settings_save,
            repo_settings_load,
            repo_settings_save,
            identity_read,
            object_format_read,
            object_format_write,
            avatar_url,
            avatar_initial,
            provider_field_problem,
            connection_field_problem,
            identity_write,
            remotes_list,
            remote_add,
            remote_edit,
            remote_remove,
            recents_list,
            recent_add,
            recent_remove,
            recent_statuses,
            repositories_list,
            folder_scan,
            scan_folder_save,
            scan_folder_rescan,
            scan_folder_remove,
            repository_remove,
            repository_restore,
            session_load,
            session_save,
            repo_aliases_list,
            repo_alias_set,
            update::update_check,
            update::update_install,
            menu::menu_update,
            open_path,
            open_url,
            external_tools_load,
            external_tools_save,
            external_tools_detected,
            external_tools_status,
            open_in_editor,
            open_in_diff_tool,
            open_in_merge_tool,
            profiles_list,
            profile_save,
            profile_delete,
            profile_switch,
            lfs_status,
            lfs_initialize,
            lfs_track,
            lfs_untrack,
            folder_git_configs_list,
            folder_git_config_save,
            folder_git_config_remove,
            signing_read,
            signing_write,
            signing_keys,
            activity_list,
            activity_history,
            activity_clear,
            crash_report,
            crash_list,
            crash_export,
            crash_clear,
            usage_list,
            usage_export,
            usage_clear,
            undo_last,
            redo_last,
            ai_providers_list,
            ai_provider_add,
            ai_provider_update,
            ai_provider_remove,
            ai_provider_test,
            ai_provider_sign_out,
            ai_models,
            ai_feature_config_list,
            ai_default_model,
            ai_default_model_set,
            ai_model_settings,
            ai_model_settings_set,
            ai_reconnect_key,
            ai_feature_config_set,
            ai_feature_config_enable,
            ai_feature_config_reset,
            ai_sign_in,
            ai_generate_commit_message,
            ai_generate_amend_message,
            lsp::lsp_start,
            lsp::lsp_send,
            lsp::lsp_stop,
            terminal::terminal_start,
            terminal::terminal_write,
            terminal::terminal_resize,
            terminal::terminal_stop,
            ai_explain_changes,
            ai_explain_commit,
            ai_compose_commits,
            compose_apply,
            ai_stash_message,
            ai_pull_request_context,
            ai_compose_pull_request,
            ai_propose_recompose,
            ai_propose_conflict,
            platform_connections_list,
            platform_connection_add,
            platform_oauth_sign_in,
            platform_connection_remove,
            platform_connection_test,
            platform_repo_match,
            platform_prs_list,
            platform_pr_detail,
            platform_pr_checks,
            platform_pr_create,
            platform_pr_merge,
            platform_my_pulls,
            jira_connections_list,
            jira_connection_add,
            jira_connection_remove,
            jira_connection_test,
            jira_field_problem,
            jira_my_issues,
            jira_issues_lookup,
            jira_issue_keys,
            jira_branch_name,
            atlassian_oauth_options,
            atlassian_accounts_list,
            atlassian_oauth_start,
            atlassian_oauth_cancel,
            jira_mcp_connect,
            jira_mcp_connect_cloud,
            jira_mcp_accounts,
            jira_mcp_site,
            jira_mcp_issue,
            jira_mcp_issue_detail,
            jira_mcp_search_issues,
            jira_mcp_list_projects,
            jira_mcp_list_transitions,
            jira_mcp_list_comments,
            jira_mcp_list_assignable_users,
            jira_mcp_list_remote_links,
            jira_mcp_add_or_edit_comment,
            jira_mcp_transition_issue,
            jira_mcp_edit_issue,
            jira_mcp_disconnect_account,
            jira_mcp_disconnect,
            atlassian_account_remove,
            jira_connection_set_enabled,
            jira_repo_binding_get,
            jira_repo_binding_set,
            jira_repo_binding_remove,
            jira_boards_list,
            jira_board_snapshot,
            jira_board_sync,
            jira_issue_get,
            jira_issue_transitions,
            jira_issue_transition,
            jira_comment_add,
            jira_comment_edit,
            jira_comment_delete,
            jira_issue_assign,
            jira_assignable_users,
            jira_outbox_list,
            jira_outbox_flush,
            jira_outbox_retry,
            jira_outbox_discard,
            jira_cloud_connect,
            jira_accounts_list,
            jira_account_disconnect,
            jira_issues_search,
            jira_issue_update,
            jira_draft_get,
            jira_draft_save,
            jira_draft_delete,
            jira_attachment_download,
            jira_issue_branches,
            launchpad_wips
        ])
}

fn normalize_data_dir_override(value: Option<OsString>) -> Option<PathBuf> {
    value.filter(|value| !value.is_empty()).map(PathBuf::from)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let default_filter = if cfg!(debug_assertions) {
        "warn,yforge_lib=debug"
    } else {
        "warn"
    };
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(default_filter))
        .init();
    #[cfg(target_os = "macos")]
    if let Err(error) = yforge_core::adopt_login_shell_path() {
        log::warn!("could not read PATH from the login shell: {error}");
    }
    let overridden_dir = normalize_data_dir_override(std::env::var_os(DATA_DIR_ENV));
    #[cfg(target_os = "macos")]
    let legacy = overridden_dir
        .is_none()
        .then(|| Box::new(yforge_core::NativeKeychain) as Box<dyn yforge_core::LegacyKeychain>);
    #[cfg(not(target_os = "macos"))]
    let legacy = None;
    let secrets = Arc::new(Secrets::new(legacy));
    register_with_secrets(
        tauri::Builder::default()
            .plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
                second_instance(app, &argv, &cwd);
            }))
            .plugin(tauri_plugin_dialog::init())
            .plugin(tauri_plugin_updater::Builder::new().build()),
        secrets.clone(),
    )
    .setup(move |app| {
        let dir = match overridden_dir {
            Some(dir) => dir,
            None => app.path().app_data_dir()?,
        };
        if let Some(moved) = yforge_core::start_storage(&dir)? {
            log::warn!(
                "diagnostics database was unreadable and was moved to {}",
                moved.display()
            );
        }
        secrets.bind(&dir)?;
        yforge_core::profile_activate(&dir)?;
        crash::seed_repositories(&dir);
        install_panic_hook(dir.clone());
        app.manage(DataDir(dir));
        if cfg!(target_os = "macos") {
            menu::install(app.handle())?;
        }
        Ok(())
    })
    .run(tauri::generate_context!())
    .expect("failed to run the YForge application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_override_normalization_keeps_native_selection_and_path_resolution_aligned() {
        assert_eq!(normalize_data_dir_override(None), None);
        assert_eq!(normalize_data_dir_override(Some(OsString::new())), None);
        assert_eq!(
            normalize_data_dir_override(Some(OsString::from("/synthetic/data"))),
            Some(PathBuf::from("/synthetic/data"))
        );
    }

    #[test]
    fn open_url_accepts_only_http_and_https_schemes_case_insensitively() {
        assert!(validate_open_url("https://example.com").is_ok());
        assert!(validate_open_url("HTTP://example.com").is_ok());
        assert_eq!(
            validate_open_url("javascript:alert(1)").unwrap_err().kind,
            ErrorKind::InvalidRequest
        );
        assert_eq!(
            validate_open_url("file:///etc/passwd").unwrap_err().kind,
            ErrorKind::InvalidRequest
        );
    }

    fn cwd() -> std::io::Result<PathBuf> {
        Ok(PathBuf::from("/work"))
    }

    #[test]
    fn launch_path_prefers_env_then_first_argument_then_a_current_directory_inside_a_repository() {
        let inside = |directory: &Path| directory == Path::new("/work");
        let chosen = choose_launch_path(Some("/env".into()), Some("/arg".into()), cwd(), inside);
        assert_eq!(chosen, Some(PathBuf::from("/env")));
        let chosen = choose_launch_path(None, Some("/arg".into()), cwd(), inside);
        assert_eq!(chosen, Some(PathBuf::from("/arg")));
        let chosen = choose_launch_path(Some("".into()), None, cwd(), inside);
        assert_eq!(chosen, Some(PathBuf::from("/work")));
    }

    #[test]
    fn launch_path_keeps_an_explicit_path_even_outside_a_repository() {
        let outside = |_: &Path| false;
        let chosen = choose_launch_path(Some("/env".into()), None, cwd(), outside);
        assert_eq!(chosen, Some(PathBuf::from("/env")));
        let chosen = choose_launch_path(None, Some("/arg".into()), cwd(), outside);
        assert_eq!(chosen, Some(PathBuf::from("/arg")));
    }

    #[test]
    fn launch_path_skips_a_current_directory_outside_a_repository_or_unreadable() {
        let finder_launch = choose_launch_path(None, None, Ok(PathBuf::from("/")), |_| false);
        assert_eq!(finder_launch, None);
        let unreadable =
            choose_launch_path(None, None, Err(std::io::Error::other("gone")), |_| true);
        assert_eq!(unreadable, None);
    }

    #[test]
    fn atlassian_oauth_stage_sanitization_allows_safe_consent_urls_and_blocks_unsafe_or_secret_urls(
    ) {
        let safe = sanitize_atlassian_oauth_stage(AtlassianOAuthStage::Browser {
            url: "https://auth.atlassian.com/authorize?client_id=cid&code_challenge=cc&state=st"
                .into(),
        });
        assert!(matches!(safe, Some(AtlassianOAuthStage::Browser { .. })));

        let loopback = sanitize_atlassian_oauth_stage(AtlassianOAuthStage::Browser {
            url: "http://127.0.0.1:4321/authorize?client_id=cid&state=st".into(),
        });
        assert!(matches!(
            loopback,
            Some(AtlassianOAuthStage::Browser { .. })
        ));

        assert!(
            sanitize_atlassian_oauth_stage(AtlassianOAuthStage::Browser {
                url: "javascript:alert(1)".into(),
            })
            .is_none()
        );
        assert!(
            sanitize_atlassian_oauth_stage(AtlassianOAuthStage::Browser {
                url: "https://auth.atlassian.com/authorize?client_secret=leaked".into(),
            })
            .is_none()
        );
        assert!(
            sanitize_atlassian_oauth_stage(AtlassianOAuthStage::Browser {
                url: "https://auth.atlassian.com/authorize?access_token=leaked".into(),
            })
            .is_none()
        );
        assert!(
            sanitize_atlassian_oauth_stage(AtlassianOAuthStage::Browser {
                url: "https://auth.atlassian.com/authorize?code_verifier=leaked".into(),
            })
            .is_none()
        );
        assert!(matches!(
            sanitize_atlassian_oauth_stage(AtlassianOAuthStage::Exchanging),
            Some(AtlassianOAuthStage::Exchanging)
        ));
        assert!(
            sanitize_atlassian_oauth_stage(AtlassianOAuthStage::Browser {
                url: "https://auth.atlassian.com/authorize?refresh_token=leaked".into(),
            })
            .is_none()
        );
    }

    #[test]
    fn jira_issue_branches_lookup_handles_empty_key_without_error() {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir.path())
            .status()
            .unwrap();
        assert!(status.success());
        let branches = yforge_core::jira_branches_for_issue(dir.path(), "   ").unwrap();
        assert!(branches.is_empty());
    }
}
