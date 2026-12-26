# YForge Ubuntu Continuation Guide (22.04 LTS / 24.04 LTS)

Baseline Jira workflow revision: `23f5a7b99fbbde444d3309d6746eb048f5d21160` (`23f5a7b`) on `main` (verified as an ancestor of `HEAD` after checkout).

---

## 1. Platform Compatibility Notes (Verified Against Primary Sources)

### `/usr/bin/open` and Browser Launch (`xdg-utils` vs `kbd`)
- YForge's Tauri backend invokes `Command::new("open").arg(url)` in `app/src-tauri/src/lib.rs:3416` (`open_url`) and `app/src-tauri/src/lib.rs:4993` (`open_in_browser`) for Jira Cloud OAuth consent and external links.
- On **Ubuntu 22.04 LTS (Jammy)** (`xdg-utils 1.1.3-4.1ubuntu3~22.04.1`) and **Ubuntu 24.04 LTS (Noble)** (`xdg-utils 1.1.3-4.1ubuntu3`), `xdg-utils` (since Debian `1.1.3-3` / Ubuntu 21.10, Launchpad bug `#342584`) registers `/usr/bin/xdg-open` for `/usr/bin/open` through `update-alternatives(1)`.
- In default automatic mode with `xdg-utils` installed, `/usr/bin/open -> /etc/alternatives/open -> /usr/bin/xdg-open` takes precedence over `run-mailcap` and legacy `kbd` (`openvt`). **No Rust code patch is required on a standard Ubuntu 22.04/24.04 desktop where `xdg-utils` is installed and the `open` alternative points to `/usr/bin/xdg-open`.**
- On minimal/server installs without `xdg-utils`, or if `open` was manually reconfigured to another binary (such as `openvt`), browser launch will fail until `xdg-utils` is installed and the `open` alternative points to `/usr/bin/xdg-open`. Verify this explicitly in Section 2.
- Hardening `lib.rs` to call `xdg-open` directly under `#[cfg(target_os = "linux")]` remains a good future cross-distro improvement, but is not a blocker on Ubuntu 22.04/24.04.

### Known macOS-Only Paths on Linux (Non-Blocking for Core Jira Workflow)
- **Tauri release bundle config (`app/src-tauri/tauri.conf.json`):** `bundle.targets` is `["app", "dmg"]`. `pnpm tauri dev` and `cargo build` work on Linux; for a Linux bundle pass `--bundles deb,appimage` to `pnpm tauri build`.
- **Git hosting OAuth (`app/src-tauri/src/lib.rs:7681`):** `GitHostAuth` uses `KeychainHostCredentials`, which returns a macOS-only error on Linux (`crates/yforge-core/src/host_credentials.rs:370-387`). Jira Cloud OAuth/MCP uses `PlatformSecureCredentials` (`crates/yforge-platform/src/service.rs:209`), which implements Linux Secret Service via `secret-tool` (`crates/yforge-core/src/host_credentials.rs:59-128`).
- **Reveal in Finder / Terminal (`app/src-tauri/src/open.rs:56-65`):** Reveal-in-Finder returns `InvalidRequest` on Linux, and Open-in-Terminal requires setting a custom terminal command in Settings.
- **Native top menu bar (`app/src-tauri/src/lib.rs:8172`):** Installed only when `cfg!(target_os = "macos")`.
- **Claude Code keychain import (`crates/yforge-ai/src/secret.rs:8,100`):** Calls `/usr/bin/security` (macOS-only).
- **Large-data browser render scripts (`scripts/verify-repository-render.mjs:14`, `scripts/verify-workspace-transitions.mjs:197`):** Hardcode `/Applications/Google Chrome.app/Contents/MacOS/Google Chrome` at `23f5a7b`.
- **Release contract tests (`app/src/release.test.ts`, `app/src/releaseAssets.test.ts`, `.github/workflows/build.yml`):** Target `macos-15` (`aarch64-apple-darwin` and `x86_64-apple-darwin`) and `.dmg` assets.

---

## 2. Ubuntu 22.04 / 24.04 Prerequisites

All commands below assume an interactive Bash shell on Ubuntu 22.04 LTS or 24.04 LTS with `sudo` access.

### 2.1 System Packages (Tauri 2 + Rust Native Crates + Secret Service)
Packages combine the official Tauri 2 Debian/Ubuntu prerequisites (`libwebkit2gtk-4.1-dev`, `build-essential`, `curl`, `wget`, `file`, `libxdo-dev`, `libssl-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`) with YForge's Rust workspace and desktop dependencies (`pkg-config`, `cmake` for `aws-lc-sys`, `libdbus-1-dev` for `tauri-plugin-single-instance`/`dbus`, `libsecret-tools` + `gnome-keyring` for `PlatformSecureCredentials`, `xdg-utils` for `/usr/bin/open`, `ca-certificates`, `git`, `python3`):

```bash
sudo apt-get update
sudo apt-get install -y \
  build-essential \
  pkg-config \
  cmake \
  curl \
  wget \
  file \
  ca-certificates \
  git \
  python3 \
  libwebkit2gtk-4.1-dev \
  libxdo-dev \
  libssl-dev \
  libayatana-appindicator3-dev \
  librsvg2-dev \
  libdbus-1-dev \
  libsecret-tools \
  gnome-keyring \
  xdg-utils
```

Verify WebKitGTK 4.1 discovery and `/usr/bin/open` alternative registration:

```bash
pkg-config --modversion webkit2gtk-4.1
update-alternatives --display open
readlink -f "$(command -v open)"
```

Expected: `pkg-config` prints a version (e.g. `2.44.x`+), and `readlink -f "$(command -v open)"` prints `/usr/bin/xdg-open`. If `open` points elsewhere (for example `openvt` or `run-mailcap`), switch it to `xdg-open`:

```bash
sudo update-alternatives --set open /usr/bin/xdg-open
update-alternatives --display open
```

### 2.2 Git >= 2.39
YForge enforces Git `>= 2.39` (`crates/yforge-core/src/git.rs`, `ensure_supported()`).
- **Ubuntu 24.04 LTS** ships Git 2.43+ natively.
- **Ubuntu 22.04 LTS** ships Git 2.34.1 and requires upgrading via the official Git Core PPA:

```bash
git --version
```

Run only if `git --version` is below `2.39` (Ubuntu 22.04):

```bash
sudo apt-get install -y software-properties-common
sudo add-apt-repository -y ppa:git-core/ppa
sudo apt-get update
sudo apt-get install -y git
git --version
```

### 2.3 Node.js 24 LTS and pnpm 12.4.1
Ubuntu 22.04/24.04 default apt archives ship older Node.js releases (12.x / 18.x). Install Node.js 24 LTS from the official NodeSource 24.x APT repository:

```bash
curl -fsSL https://deb.nodesource.com/setup_24.x -o /tmp/nodesource_setup.sh
sudo -E bash /tmp/nodesource_setup.sh
sudo apt-get install -y nodejs
node --version
```

Node.js 24.x bundles `corepack` (Corepack is distributed with Node.js `14.19.0` up to `<25.0.0` and removed starting in Node.js 25). Enable Corepack and activate the pinned `pnpm@12.4.1` (matching `.github/workflows/build.yml` and `app/pnpm-lock.yaml`):

```bash
sudo corepack enable
corepack prepare pnpm@12.4.1 --activate
pnpm --version
```

If you prefer not to use Corepack (or if a custom Node.js packaging omits it), install the exact version directly via npm instead:

```bash
sudo npm install -g pnpm@12.4.1
pnpm --version
```

### 2.4 Rust 1.98.1 (`rustfmt` and `clippy`)
The repository has no `rust-toolchain.toml`; `.github/workflows/build.yml` pins Rust `1.98.1`:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain 1.98.1
source "$HOME/.cargo/env"
rustup component add rustfmt clippy
rustc --version
cargo --version
```

---

## 3. Repository Checkout and Non-Destructive `main` Recovery

Choose a workspace path and export it for the rest of this session:

```bash
export YFORGE_DIR="$HOME/src/YForge"
mkdir -p "$(dirname "$YFORGE_DIR")"
```

### Option A: Clean `main`-Branch Checkout
Clone from the public HTTPS repository (or use SSH `git@github.com:Althenia/YForge.git` as an alternative) and verify that baseline commit `23f5a7b99fbbde444d3309d6746eb048f5d21160` is in `HEAD` ancestry:

```bash
git clone https://github.com/Althenia/YForge.git "$YFORGE_DIR"
git -C "$YFORGE_DIR" checkout main
git -C "$YFORGE_DIR" rev-parse HEAD
git -C "$YFORGE_DIR" merge-base --is-ancestor 23f5a7b99fbbde444d3309d6746eb048f5d21160 HEAD
```

(SSH alternative: replace `https://github.com/Althenia/YForge.git` with `git@github.com:Althenia/YForge.git`.)

### Option B: Non-Destructive Recovery of an Existing Checkout on `main`
If `"$YFORGE_DIR"` already exists and may contain uncommitted edits or local commits, preserve everything without `git reset --hard` or `git clean -f`:

```bash
# 1. Record a safety branch at the current HEAD before moving anything
BACKUP_BRANCH="backup/main-$(date +%Y%m%d-%H%M%S)"
git -C "$YFORGE_DIR" branch "$BACKUP_BRANCH" HEAD

# 2. Stash tracked and untracked changes if the working tree is dirty
if [ -n "$(git -C "$YFORGE_DIR" status --porcelain)" ]; then
  git -C "$YFORGE_DIR" stash push --include-untracked -m "pre-sync-$(date +%Y%m%d-%H%M%S)"
fi

# 3. Fetch and fast-forward main cleanly
git -C "$YFORGE_DIR" fetch origin main
git -C "$YFORGE_DIR" checkout main
git -C "$YFORGE_DIR" merge --ff-only origin/main

# 4. Verify baseline commit is in ancestry
git -C "$YFORGE_DIR" rev-parse HEAD
git -C "$YFORGE_DIR" merge-base --is-ancestor 23f5a7b99fbbde444d3309d6746eb048f5d21160 HEAD
```

If `git merge --ff-only origin/main` refuses because local `main` diverged, your local commits remain safely on `$BACKUP_BRANCH` and your edits remain in `git -C "$YFORGE_DIR" stash list`; inspect `git -C "$YFORGE_DIR" log --oneline --left-right HEAD...origin/main` before rebasing or cherry-picking.

---

## 4. Verification Commands (Frontend, Rust, and Tauri)

All commands below use subshells or explicit paths so they work from any current directory once `YFORGE_DIR` is exported.

### 4.1 Frontend Install, Typecheck, Targeted Jira/UI Vitest Suite, and Build
```bash
(
  cd "$YFORGE_DIR/app"
  pnpm install --frozen-lockfile
  pnpm typecheck
  pnpm vitest run --maxWorkers=2 \
    src/components/JiraAcceptance.test.tsx \
    src/components/JiraBoard.test.tsx \
    src/components/JiraIssueInspector.test.tsx \
    src/components/JiraSettings.test.tsx \
    src/components/Launchpad.test.tsx \
    src/components/SettingsView.test.tsx \
    src/components/Sidebar.test.tsx \
    src/state/jiraIssues.test.tsx \
    src/state/jiraModel.test.ts \
    src/state/launchpadModel.test.ts \
    src/styles/tokens.test.ts
  pnpm build
)
```

### 4.2 Rust Workspace Checks and Jira/Core/Platform/Tauri Tests
`.cargo/config.toml` sets `target-dir = "target"` relative to the workspace root.

```bash
(
  cd "$YFORGE_DIR"
  cargo fmt --all -- --check
  cargo clippy --locked --workspace --all-targets -- -D warnings
  cargo test --locked -p yforge-core --test bindings --test jira --test store
  cargo test --locked -p yforge-platform --lib
  cargo test --locked -p yforge-platform --test atlassian_jira_sync --test jira --test oauth
  cargo test --locked -p yforge-ai --no-fail-fast
  cargo test --locked -p yforge --test jira --test phase4
)
```

Note: `crates/yforge-ai/tests/live.rs` contains 1 `#[ignore]` live network test, which is expected to show as ignored in `cargo test -p yforge-ai`.

---

## 5. Isolated Debug App Launch (Synthetic Fixture + Desktop Secret Service)

### 5.1 Prepare a Synthetic Fixture Repository and Isolated `YFORGE_DATA_DIR`
This creates a throwaway Git repository (with repo-local identity and a sample branch) and an isolated data directory without modifying existing data if either already exists:

```bash
export YFORGE_FIXTURE_ROOT="$HOME/yforge-ubuntu-fixture"
export YFORGE_FIXTURE_REPO="$YFORGE_FIXTURE_ROOT/repo"
export YFORGE_FIXTURE_DATA="$YFORGE_FIXTURE_ROOT/data-dir"

mkdir -p "$YFORGE_FIXTURE_REPO" "$YFORGE_FIXTURE_DATA"

if [ ! -d "$YFORGE_FIXTURE_REPO/.git" ]; then
  git -C "$YFORGE_FIXTURE_REPO" init -b main
  git -C "$YFORGE_FIXTURE_REPO" config user.name "Synthetic Developer"
  git -C "$YFORGE_FIXTURE_REPO" config user.email "dev@example.invalid"
  printf '# Synthetic Fixture\n' > "$YFORGE_FIXTURE_REPO/README.md"
  git -C "$YFORGE_FIXTURE_REPO" add README.md
  git -C "$YFORGE_FIXTURE_REPO" commit -m "chore: initial synthetic commit"
  git -C "$YFORGE_FIXTURE_REPO" checkout -b feature/DEMO-101-sample
  printf 'sample change\n' > "$YFORGE_FIXTURE_REPO/sample.txt"
  git -C "$YFORGE_FIXTURE_REPO" add sample.txt
  git -C "$YFORGE_FIXTURE_REPO" commit -m "DEMO-101: sample feature commit"
  git -C "$YFORGE_FIXTURE_REPO" checkout main
fi

git -C "$YFORGE_FIXTURE_REPO" status --short --branch
```

### 5.2 Desktop Secret Service & Single-Instance Requirements
- **Desktop Secret Service (Jira Cloud OAuth/MCP):** `PlatformSecureCredentials` on Linux calls `secret-tool` against your logged-in desktop session's D-Bus Secret Service (`gnome-keyring-daemon` or KWallet Secret Service portal), unlocked automatically by your normal desktop login password. Never unlock a keyring with a blank password or shell-eval daemon output.
  - Check Secret Service availability from your desktop terminal before testing Jira Cloud OAuth:
    ```bash
    secret-tool lookup service dev.yforge.desktop.atlassian-oauth account connectivity-check
    ```
    Exit code `1` with no error message means the Secret Service is reachable and unlocked (and no probe item exists). Exit code `0` means an entry was found. Any D-Bus or keyring error means the desktop Secret Service is not running or is locked.
  - Jira Data Center PATs and legacy API tokens are stored in `yforge.db` inside `YFORGE_DATA_DIR`, so Data Center testing works even without Secret Service.
- **Single-instance handling:** `tauri-plugin-single-instance` (`app/src-tauri/src/lib.rs:8149`) claims the session D-Bus name `dev.yforge.desktop` independently of `YFORGE_DATA_DIR`. Quit any running YForge instance before launching the debug app, or the new launch will forward to the existing window and ignore `YFORGE_REPO` and `YFORGE_DATA_DIR`.

### 5.3 Launch `pnpm tauri dev` Against the Fixture
Run from an active X11 or Wayland desktop terminal:

```bash
(
  cd "$YFORGE_DIR/app"
  YFORGE_REPO="$YFORGE_FIXTURE_REPO" \
  YFORGE_DATA_DIR="$YFORGE_FIXTURE_DATA" \
  pnpm tauri dev
)
```

If you encounter a blank WebKitGTK window on NVIDIA proprietary drivers, retry with `WEBKIT_DISABLE_DMABUF_RENDERER=1` prefixed to the `pnpm tauri dev` command.

For a self-contained Linux package build instead of the macOS-default `.app`/`.dmg` targets:

```bash
(
  cd "$YFORGE_DIR/app"
  pnpm tauri build --bundles deb,appimage
)
```

---

## 6. Verification Status: Checked on macOS vs. Unverified on Ubuntu

| Area | Status at `23f5a7b` | Boundary / Evidence Type |
| --- | --- | --- |
| Rust workspace (`yforge-core`, `yforge-platform`, `yforge-ai`, `yforge`) tests, SQLite migrations, loopback HTTP Jira/OAuth tests | **Checked on macOS** | Observed locally on macOS; **unverified on Ubuntu** (native Linux compilation/linking against `webkit2gtk-4.1`, `soup3`, `gtk3`, `aws-lc-sys`, `dbus`) |
| SolidJS UI + `client.ts` + `jiraModel.ts` Vitest suite | **Checked on macOS** | Simulated Tauri IPC boundary via `@tauri-apps/api/mocks`; **unverified on Ubuntu** |
| Linux `PlatformSecureCredentials` (`secret-tool` + desktop D-Bus Secret Service) | **Unverified on Ubuntu** | Code-inspected (`crates/yforge-core/src/host_credentials.rs:59-128`); requires live Ubuntu desktop Secret Service run |
| Live Ubuntu desktop window boot (`pnpm tauri dev` with `YFORGE_REPO` + `YFORGE_DATA_DIR`), `tauri-plugin-single-instance` D-Bus behavior, and `/usr/bin/open` -> `xdg-open` browser launch | **Unverified on Ubuntu** | Requires live Ubuntu desktop session |
| Live Atlassian Cloud OAuth consent against `https://mcp.atlassian.com/v2/mcp` | **Unverified (live external)** | Intentionally excluded from automated tests; verify manually in a desktop session |
| Large-data Playwright render scripts (`scripts/verify-repository-render.mjs`, `scripts/verify-workspace-transitions.mjs`) | **macOS-only at `23f5a7b`** | Hardcodes macOS Google Chrome executable path; requires Linux Chrome path support to run on Ubuntu |
