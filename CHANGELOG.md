# Changelog

## [0.5.0] - 2026-12-20

### Added

- Support native blame navigation across revisions and file renames using the path at the selected commit, while keeping editor drafts isolated by repository, path, and revision across view switches.
- Add direct Jira Cloud sign-in by site URL to scope sign-in to the selected site with Atlassian OAuth 2.0 (3LO) verification. One-click OAuth requires a configured hosted exchange; otherwise, configure a custom OAuth app under Advanced.
- Allow opening Recompose from the current tip commit or a contiguous selection of commits through HEAD.
- Show staged line counts in the workspace by batching line-change counts for faster graph and inspector updates.

### Changed

- Redesigned the desktop workspace, Changes inspector, Commit inspector, Settings view, and shared Select dropdown controls with unified design tokens, responsive layouts, and a compact status bar.
- Streamlined the sidebar by removing redundant Inspect & edit shortcuts while keeping Contributors, Repository, and deduplicated Changes counts.
- Updated graph ref navigation to jump directly to matching rows and refined panel transitions and keyboard focus handling.

### Fixed

- Prevented plain Escape key presses from minimizing the macOS window while preserving modified Escape shortcuts, IME composition, and inner control dismissal.
- Resolved Jira board initial-load races, preserved file focus and scroll position when inspecting commits from Changes, and prevented stale or unverified commit selection updates.

---

## [0.4.2] - 2026-12-13

### Added

- Sidebar → Remotes now lets you view all remotes, inspect a remote's fetch and push addresses, add new remotes, edit remote names and addresses, copy remote URLs, and remove remotes from the section header or a remote row's context menu.

### Fixed

- Deleting a branch from the timeline, sidebar, or command palette is now clickable when the branch is checked out in a linked worktree: YForge confirms removing the holding worktree (with dirty-worktree and unmerged-commit warnings) before deleting the branch, closes any open tab for that worktree, and shows tooltips on disabled context-menu items.

---

## [0.4.1] - 2026-12-13

### Fixed

- When a normal push is rejected because the remote branch is ahead or diverged, YForge prevents accidental overwrites and offers Pull to update as the safe default (honoring your pull policy, dirty-worktree guards, and conflict resolution without pushing automatically afterward). Review force-push appears only when target capability is positively verified, never on unknown capability, authentication, network, hash mismatch, remote policy/protection refusals, or default-branch labels alone.
- Force Push with Lease and push-rejection confirmations now wrap cleanly without horizontal overflow at narrow and normal window widths, keep full 40-character SHA-1 and 64-character SHA-256 commit IDs selectable and copyable, recheck live state and expected tips before acting, and dismiss cleanly on Cancel or Escape with no writes.
- Settings → AI now keeps prompt editors visible in shorter windows (720px height and below), aligns inputs, selects, and adjacent buttons in responsive field rows, prevents provider-row overflow, keeps Reset to default aligned when status notes appear, and restores keyboard focus when closing the provider dialog.

---

## [0.4.0] - 2026-12-13

### Added

- Sign in to Jira Cloud with Atlassian OAuth 2.0 (3LO), discover accessible Jira sites automatically, and store OAuth refresh tokens in the operating system's credential store instead of the local SQLite database. A user-configured OAuth app path and collapsible Data Center / API token fallback stay available alongside one-click sign-in.
- Open a repository's Jira Board directly inside the YForge workspace (from the Sidebar, Launchpad, or Command Palette) with Kanban and Scrum columns, sprint switching, filters, linked Git branch and pull request badges, keyboard and drag-and-drop status transitions, delta JQL sync, and a durable outbox with retry and discard controls.
- Inspect any Jira issue interactively in the workspace inspector: view rendered ADF descriptions, transition issue status, change assignees, browse linked branches, commits, and pull requests, and add, edit, or delete live comments.
- Choose SHA-1 or SHA-256 hash algorithms when initializing a repository or configuring repository settings, with remote object-format compatibility checks on fetch, pull, and push.

### Changed

- Redesigned Settings → Repository and Settings → Jira with carded sections, a 4-column Remotes grid, balanced Git Flow fields, semantic LFS status pills, per-repository Jira board bindings, and scope-preserving navigation between All repositories and This repository.

---

## [0.3.27] - 2026-12-12

### Fixed

- In the conflict resolver, click a line number or focus it and press Space or Enter to include or remove that line from Output.
- Scrolling Yours, Theirs, or Output keeps the other panes aligned through wrapped lines, unequal hunks, and manual edits.

---

## [0.3.26] - 2026-12-12

### Fixed

- The open Changes inspector now picks up external edits and staging changes even if a filesystem notification is missed. Repository watchers also refresh status when the operating system requests a rescan.

---

## [0.3.24] - 2026-12-08

### Added

- Each repository tab has its own terminal, opened in the repository or worktree folder. Show it as a resizable panel at the bottom of the tab (⌘J) or as a full view in place of the sidebar, graph, and inspector (⇧⌘J). Both views share one shell and its scrollback, and closing the tab ends the shell.
- Settings → External tools chooses which terminal Open in terminal uses: the YForge terminal (default) or an external terminal app. A Terminal shell setting picks the shell command; empty uses your login shell.
- Moving a tag can also force-push it to the remote (origin when present), so the remote is re-tagged at the new commit. The option is on by default and runs only after the local move succeeds.

### Fixed

- Open repo search and the repository list in the palette no longer offer linked worktrees or repositories whose folder no longer exists, such as removed worktrees. Opening a worktree no longer adds it to recent repositories.

---

## [0.3.23] - 2026-12-03

### Added

- Edit the author name and email for one commit from its history menu or for several selected commits from the selection bar. The preview shows the local branch, selected commits, and affected descendants. Confirm to rewrite the branch and save its previous tip for recovery.
- Author edits preserve file contents, commit messages, original author dates, committer metadata, and unselected authors. YForge accepts only linear history unique to the checked-out local branch according to local refs. It refuses signed commits, merges in the affected range, dirty worktrees, active Git operations, and stale previews. It never pushes the rewrite.

---

## [0.3.22] - 2026-12-02

### Added

- Choose Force Push with Lease from the Push menu on a tracked branch, including when the branch is behind or diverged. The confirmation shows the exact remote branch, both commit IDs, and the remote-only commits that would be discarded.

### Fixed

- Ordinary Push uses a normal Git push and points to the explicit menu action when the remote rejects a non-fast-forward update. If the reviewed remote tip changes, the force push stops and asks you to fetch and review a new lease.

---

## [0.3.21] - 2026-12-02

### Added

- Settings → AI now has an app-wide default provider and model. All eight AI tools can inherit that choice or keep their own provider and model.
- Set the context window and supported reasoning effort once per provider and model. Tools inherit those settings unless you set a tool-specific override.
- Reconnect an existing AI provider from its settings card. Reconnecting is separate from refreshing its model list.

### Fixed

- The update dialog now receives the release notes from GitHub before an update is offered.

---

## [0.3.19] - 2026-12-02

### Added
+ Drag a local tag badge from the commit graph or its overflow popover onto another commit. The confirmation shows the old and new commit IDs. Lightweight and unsigned annotated tags retain their type, and annotated tags keep their tagger and message. YForge refuses to move signed tags or tags that changed while you were confirming.

---

## [0.3.18] - 2026-12-02

### Added
+ Select multiple remote branches in the Remotes sidebar and delete them from the context menu with one confirmation. Shift-click selects a range of visible branches, and Command-click or Control-click toggles individual branches. The confirmation lists every branch and its remote. If a remote rejects a deletion, the branch stays selected and YForge reports how many deletions succeeded.

---

## [0.3.17] - 2026-11-30

### Added
+ The commit inspector header shows the selected commit's abbreviated SHA; its tooltip and accessible name carry the full 40-character SHA.
+ The commit context menu offers Copy commit SHA, which copies the full 40-character SHA even when the row shows an abbreviated one.
+ Remove worktree offers an unchecked "Also delete the branch". The branch is deleted only after the removal succeeds, and only when Git considers it fully merged; an unmerged branch stays and the notice says why. The option is disabled with its reason for a detached HEAD, the main worktree's branch, the branch checked out here, and a branch checked out in another worktree. A failed removal leaves the branch untouched.
+ Delete tag offers "Also delete the tag from origin", on by default, and deletes the exact `refs/tags/<name>` ref after the local tag. The notice states whether the tag was deleted on both, deleted locally because origin is missing or has no copy, or deleted locally while origin rejected the deletion. The check for a missing remote copy looks at every push destination the deletion uses, including each `remote.origin.pushurl`.

---

## [0.3.16] - 2026-11-26

### Added
+ Commit and Push to… offer Skip optional hooks, which skips the Git hooks that repository or organization policy marks optional (`yforge.optionalHook`) for that one commit or push. It starts off each time, turns off again after the operation runs, names the hooks it skips beforehand, and is recorded in the Activity log. Mandatory and unclassified hooks, and scripts in the hooks folder, always run. It needs Git 2.54 or later.

---

## [0.3.15] - 2026-11-26

Tagged but not released: its build stopped in verification because a release check had no response for the new optional-hooks command. Everything it contained ships in 0.3.16.

---

## [0.3.14] - 2026-11-20

### Added
+ Git hosts in Settings can be signed in with OAuth, Web (device sign-in), or a pasted token, so HTTPS fetch, pull, and push to that host stop prompting. Each method opens the browser and the host shows as signed in once its user API accepts the grant; a host says which methods are not available for it. Sign-ins are kept in the macOS Keychain and removed on sign-out, host removal, or rename.
+ Platform connections sign in with OAuth in the browser (GitHub also by device code) and renew their tokens automatically.
+ Folder Git rules apply Git settings to every repository under a chosen folder.
+ ⌘1 to ⌘9 show the first nine visible tabs, and ⇧⌘[ / ⇧⌘] show the previous and next tab.

### Changed
+ The conflict resolver picks lines one at a time in order, scrolls its three panes together, shows Base on request, steps between conflicted files, and completes the merge, rebase, cherry-pick, or revert.
+ AI, platform, Jira, and SSH passphrase secrets are stored in YForge's local database, readable only by your account, and are moved there once from the Keychain.
+ Git hooks and other tools YForge runs find programs on your login shell PATH.
+ Workspace controls around merge resolution, the sidebar, the state strip, and the tabs use YForge's own glyphs, tooltips, and multi-line fields at consistent heights.

### Fixed
+ Open repo (⇧⌘O) lists only repository roots: linked worktrees no longer appear in the list or match the search, and typing a worktree's full path still opens it.
+ A nested worktree's files no longer show up in its parent's status, snapshots, Stage all, or Discard all.
+ Git actions in one repository no longer race with background fetches.
+ Fast-forwarding a branch that is not checked out, deleting a branch another worktree holds, checking out a remote tracking branch, removing a submodule worktree, and empty amends and squashes no longer fail.
+ Blame keeps its commit gutter and line numbers in place while the code scrolls sideways, so the start of each line no longer slides under the gutter.
+ The blame highlight for the selected commit spans each whole line instead of stopping partway across long lines.
+ Long lines in blame, the file view, and the Inline diff scroll sideways with the view's own scrollbar at the bottom of the pane, instead of a scrollbar hidden below the last line.
+ The Preview and Source buttons of a Markdown, HTML, or image file in file history no longer collapse over the file.
+ For the commit that deleted a file, the file view and Blame say "<file> was deleted in <commit>." instead of showing an error.
+ File history opened from a commit lists that commit's history and selects it, even when the commit is on another branch, instead of falling back to the newest commit on the checked-out branch.
+ Choosing a blame entry selects that commit in the history list and keeps the Blame view, which reloads at that commit.
+ Revert hunk in file history reverts the hunk of the commit whose diff is on screen, even while the next commit's diff is still loading.

---

## [0.3.13] - 2026-10-17

### Added
+ ⌘F finds in the view in front of the graph (diff, file, file history, blame, editor, worktrees, recovery, rebase, recompose, pull request, conflict resolver): every line counts, including lines not yet scrolled into view, matches are marked, and Enter or ⌘G steps through them.
+ Branch and tag menus offer Create worktree from <ref>…, Copy branch or tag name, Copy commit SHA, Edit commit message (for the checked-out branch), and Hide in graph / Show in graph; graph settings list hidden refs with Show and Show all.
+ Cherry-pick and Revert work on merge commits: a menu asks which parent is the mainline.

### Fixed
+ The diff's Previous and Next hunk buttons move one hunk at a time from the current or visible hunk, instead of jumping to the first or last hunk.
+ ⌘F no longer opens the commit search over a view that covers the graph.
+ The commit search runs again after the graph refreshes, so its marks and Next/Previous keep pointing at the matching commits.
+ Revealing HEAD, a branch, or a commit from the palette, the menu, or the state strip closes a covering diff, file, history, worktrees, or recovery view so the graph shows it.
+ Palette Skip step and Continue operation are disabled with the reason when the operation cannot skip or still has conflicts, matching the operation banner.
+ Unsaved edits in the file editor survive switching tabs and opening Settings; closing the tab or opening another file with Edit file… asks before discarding them.
+ The conflict resolver no longer lets Mark resolved or ⌘S write the previous file's result into the next file while it loads, and drops an AI proposal that returns after the file changed.
+ Amend turns off when HEAD moves, so the next commit no longer amends a different commit with a stale message.
+ Next and Previous change in a diff start from the top of a newly shown file instead of the previous file's position.
+ End and ↑ in a long graph load, select, and scroll to the last commit.
+ The file view's Open in editor uses the chosen editor and is disabled with its reason for a commit, stash, or staged revision.
+ Edit history from a commit opens with that commit focused.
+ The conflict resolver keeps your choices and hand edits when it reads the file again unchanged; it reloads only when the file itself changed.

---

## [0.3.12] - 2026-10-16

### Fixed
+ Commit nodes in the graph show the author's profile picture as soon as it loads, instead of keeping the initials.
+ The window no longer flashes blank while a profile picture, a commit message, a pull request description, a Markdown file preview, or the external tool status loads: selecting a commit, opening a diff, switching repository tabs, and returning from Settings or the Launchpad keep the view on screen.
+ Switching to a repository tab that has not loaded yet keeps the previous tab on screen until the new graph shows its commits or its placeholder rows, instead of fading to an empty graph.
+ Typing in the Jira and platform connection forms after a first connect attempt keeps the field focused and Settings on screen, and opening a Git host no longer flashes the page.

---

## [0.3.11] - 2026-10-15

### Fixed
+ Virtual file lists (Changes, commit files, stashes) re-check their scroll position and place in the panel when the panel or the content above them changes size, so the list no longer opens with a blank band above its first visible rows.
+ Long branch names in the commit inspector's Refs stay inside the row: the pull request badge narrows to its glyph and the name truncates instead of covering the Refs label.

---

## [0.3.10] - 2026-10-13

### Changed
+ Rotated the updater trust key; existing installations must manually install 0.3.10 before automatic updates resume.

---

## [0.3.9] - 2026-10-12

### Changed
+ Toasts are short: they name branches, worktrees, patches, and files by their short names and never show a full path, URL, command, or Git output. Full details stay in Activity.
+ Opening a folder that is not a Git repository asks whether to initialize one there instead of showing an error.
+ An empty repository can always make its first commit: the composer stays open on a branch with no commits, and with no files it creates an empty first commit.
+ Pull request rows in the sidebar show their state as a glyph instead of a button-like chip, and row actions no longer cover the title.
+ The pull request inspector renders the description as Markdown and shows the state as plain text.

### Fixed
+ Markdown tables no longer squeeze a column to one character per line; wide tables scroll inside their frame.
+ A refused pull request merge reports the platform's status and message in its toast.

---

## [0.3.8] - 2026-10-12

### Changed
+ The Launchpad no longer lists linked worktrees, including deleted ones still remembered from being opened; open a worktree from its repository's Worktrees panel.
+ The Launchpad's Repositories table supports multi-select, with Remove from list (and Undo) for every selected row, and a Rescan folders button rescans every scanned folder.
+ The Changes panel shows only Unstaged and Staged lists: untracked files are listed in Unstaged with their Untracked icon, and the Unstaged header has a Discard all control that keeps staged changes.
+ Activating a branch fast-forwards it when that is safe: a remote branch fast-forwards its local branch and checks it out, and a local branch checks out and fast-forwards to its upstream.
+ The commit inspector's Refs show the pull request badge of a branch that has one.

### Fixed
+ Pull request, issue, and release-notes links open in the default browser.
+ The connect cards on the My pull requests and My issues tabs lay out their Connect buttons in one row instead of stretched list rows.
+ A pull request badge no longer squeezes the branch name in the graph or the sidebar; the badge narrows to its glyph first.

---

## [0.3.7] - 2026-10-11

### Changed
+ The Strata layout uses 15px UI text, 18px panel titles, and roomier, flat panels while keeping commit summaries at 14px and the graph layout unchanged.
+ Narrow windows use a repository navigation rail with an expandable sidebar and an inspector drawer.
+ File statuses and change counts use labeled icons instead of letter badges.
+ Failure notices show a concise operation and cause; full diagnostics remain in Activity.
+ Push on a diverged branch opens the force-push-with-lease confirmation directly. Push and Force push no longer leave a success chip in the state strip.
+ Commit bodies and Markdown file previews render front matter, GitHub-flavored tables and task lists, alerts, footnotes, syntax-highlighted code, and heading anchors. Relative file links open at the same revision, and embedded HTML is sanitized to keep previews passive.

---

## [0.3.6] - 2026-10-10

### Changed
+ A worktree is no longer locked to its branch: checking out a local branch that another worktree also has checked out switches the current worktree to it instead of refusing or opening another tab.
+ The command bar breadcrumb reads repository › branch in the main worktree, and names a linked worktree by its folder, with the full path as the tooltip.
+ Failures appear in the top-right toast stack with the same three-second lifetime as other toasts.

### Fixed
+ The active tab keeps its worktree count while a worktree tab that has not been opened yet loads, and opening a repository no longer reads it twice or flashes the loading screen.

## [0.3.5] - 2026-10-09

The v0.3.3 and v0.3.4 tags did not produce a published release. This release includes their changes.

### Fixed
+ Linked worktrees located inside the repository (for example under `.worktrees/`) no longer appear as untracked changes or count toward the change totals, and Stage all no longer stages them as embedded repositories.

## [0.3.2] - 2026-10-08

### Added
+ Pull request compose view replaces the create-pull-request dialog, with branch comparison, incoming commits, and PR checks for the selected branch.
+ AI-drafted pull request titles and bodies from the branch context.
+ Merge prediction that forecasts conflicting files before a pull request is created or a branch is published.

### Changed
+ Views swap with a fade-out of the held content while the replacement appears immediately.
+ Pending indicators appear after 150ms and remain for at least 400ms; commit details and workspace loading show skeleton screens.
+ Publish accepts a target branch and shows richer status labels.

### Fixed
+ Cached repository tabs stay visible while asynchronous reads run, and viewport reads queued during a failed graph refresh resume afterward.
+ Graph column width limits follow the rendered lanes rather than off-screen cached history, and saved widths are preserved.

## [0.3.1] - 2026-10-07

The v0.3.0 tag did not produce a published release. This release includes its changes and the additional virtual-list fix below.

### Added
+ Eight additional themes: Classic Dark, Ocean, Eighties, Gruvbox, Nord, Dracula, Monokai, and Woodland, selected from the Theme dropdown in Settings.
+ Vim mode in the file editor and support for explicitly starting configured, installed language servers, with definition and reference navigation.
+ Image, rendered Markdown, and sandboxed HTML previews from the selected revision, with Source view for Markdown and HTML.
+ AI message drafts for Amend and Edit message on HEAD, with cancellation and Restore my text.

### Changed
+ Push and Publish are split buttons with a Push to… target picker; commit inspector actions use compact icon controls with named tooltips.
+ Repository tabs no longer display the YForge mark; linked worktree tabs retain their worktree glyph.
+ Graph rows show lane-tinted bands and the first nonblank commit-body line beside the summary. The graph column defaults to 56px, grows for active lanes, and can be resized with its width saved per repository.
+ Blame highlights lines belonging to the selected commit.
+ UI text is larger, and long repository and branch names truncate without hiding toolbar actions.
+ Settings, repository dialogs, and the composer show busy feedback and guard against overlapping submissions. Composer fields and busy icon controls stay within their panels.
+ The macOS app icon uses a smaller mark inside the existing rounded plate and transparent margin.

### Fixed
+ Virtual file lists reconcile their rendered window when focus changes after an implicit native scroll-offset reset, preventing an off-screen range from leaving the Changes list blank.
+ Returning to a repository tab displays its cached graph while refresh runs; refreshing a shortened history no longer leaves visible pages blank.
+ Returning from Diff to Graph restores visible rows after scrolling.
+ Commit details and changed-file lists no longer fail when a worktree filename matches the requested commit ID or an empty-tree ID.
+ Invalid or unreadable launch folders now show a notice without blocking startup or losing saved tabs. A folder that stops being a Git repository shows the invalid-folder state instead of stale Git actions.
+ Repositories without commits keep the first-commit action visible while their file list scrolls, support keyboard navigation, and no longer label staged files as untracked.
+ Settings text fields retain typed values while a save is pending or refused.

---

## [0.2.0] - 2026-10-03

### Added
+ The Launchpad is the landing screen and the New tab page, with a Repositories tab that lists every repository YForge knows, with its branch and status.
    + Add folder… scans a folder for Git repositories; scanned folders can be rescanned or stopped, and a repository can be removed from the list with Undo.
    + Open…, Clone…, and Create… sit in its header, and a folder dropped on it opens as a repository.
+ Settings has a search field that finds any setting, a Repositories section for scanned folders, and an External tools section.
+ External tools: choose an external merge tool, diff tool, and editor from the tools installed on the Mac, Git's configured tool, or a custom editor command.
    + Open in editor, Open in external diff tool, and Open in external merge tool on file rows, diffs, and conflicted files.
    + ⇧⌘E opens the repository in the external editor.
+ ⇧⌘O opens a repository search in the command palette.
+ The command palette covers the GitKraken palette: zoom (⌘=, ⌘−, ⌘0), Toggle sidebar (⌘\), Toggle inspector (⌥⌘\), Toggle syntax highlighting, Toggle theme, keyboard shortcuts, history and blame of any file, annotated tags, file create, delete, view, and edit, patches, repository maintenance, and the activity, error, and performance logs.
+ Redo, from the toolbar, the palette, and ⇧⌘Z, re-applies what the last Undo reverted.
+ File history and blame for any file, opened from a diff or a commit's files, with Revert hunk.
+ A Merge Tool for conflicts: Yours and Theirs side by side, take either side per conflict, previous and next conflict, and an editable result.
+ Multi-select in the Unstaged, Untracked, and Staged lists, with Stage, Discard, Ignore, and Stash for the selected files and Create patch from their changes.
+ A Path or Tree view for every file list, and Stage, Unstage, Stash, and Discard for a whole folder from its menu.
+ Git hooks in the sidebar: View, Run, and Test each hook. Test runs it in a temporary worktree and leaves the repository unchanged.
+ Git Flow: initialize it in Settings, then start and finish features, releases, and hotfixes from the sidebar, with Undo.
+ Git LFS settings: initialize LFS for a repository and track or untrack patterns.
+ Commit signing settings for OpenPGP, SSH, or X.509 keys, for all repositories or one.
+ Profiles, each with its own author name, email, and open tabs. YForge's commits use the active profile's author without changing your Git config.
+ AI features: explain changes, explain a commit, compose commits from your changes, and generate a stash message.
+ Submodules in the sidebar: list, add, update, deinit, and stage them.
+ Tabs can be dragged to reorder them within and across tab groups.

### Changed
+ A new solid charcoal look in both themes, with no gradient background.
+ The Changes panel is icon-driven, with Commit and Stash tabs in the composer.
+ AI actions are icon buttons with tooltips.
+ The toolbar has separate Fetch, Pull, and Push controls instead of one Sync menu.
+ Worktrees sits directly under Remotes in the sidebar, and the sidebar tree uses plain vertical guides.
+ The app icon sits on the same rounded plate with a margin as the other Y apps.
+ Right-clicking anywhere opens YForge's own menu or nothing; the browser menu no longer appears.

### Fixed
+ YForge asked for the macOS Keychain password on every AI request or fetch. It now reads each stored key, token, and SSH passphrase once per launch.
+ Diff line colors now reach the end of long lines.
+ Collapsing a tab group now hides every tab in it, including the open repository.

---
