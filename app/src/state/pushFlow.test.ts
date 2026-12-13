import { describe, expect, it } from "vitest";
import type { ForcePushPlan } from "../ipc/bindings/ForcePushPlan";
import type { RepoSnapshot } from "../ipc/bindings/RepoSnapshot";
import {
  isAuthoritativeNonFastForward,
  isBranchProtectionRejection,
  isHashMismatchFailure,
  isStaleLeaseRejection,
  pullPolicyLabel,
  resolveBranchProtection,
  validateForcePushPlan,
  validateForcePushReview,
} from "./pushFlow";

const SHA1_LOCAL = "a".repeat(40);
const SHA1_REMOTE = "b".repeat(40);
const SHA256_LOCAL = "1".repeat(64);
const SHA256_REMOTE = "2".repeat(64);

const baseSnapshot = (overrides: Partial<RepoSnapshot> = {}): RepoSnapshot => ({
  root: "/r",
  main_root: "/r",
  head: { kind: "branch", name: "main", sha: SHA1_LOCAL },
  upstream: { name: "origin/main", ahead_behind: { ahead: 1, behind: 1 } },
  counts: { modified: 0, added: 0, deleted: 0, renamed: 0, untracked: 0, conflicted: 0 },
  files: [],
  operation: null,
  operation_detail: null,
  last_fetch: null,
  worktrees: [],
  branches: ["main"],
  remote_branches: ["origin/main"],
  remotes: ["origin"],
  tags: [],
  stashes: [],
  ...overrides,
});

const basePlan = (overrides: Partial<ForcePushPlan> = {}): ForcePushPlan => ({
  lease: {
    remote: "origin",
    branch: "main",
    remote_ref: "refs/heads/main",
    local_sha: SHA1_LOCAL,
    expected_sha: SHA1_REMOTE,
  },
  upstream: "origin/main",
  replaced: {
    count: 1,
    commits: [{ sha: SHA1_REMOTE, summary: "Remote commit" }],
  },
  capability: "verified",
  protection: "default_branch",
  ...overrides,
});

describe("pushFlow error classification", () => {
  it("recognizes authoritative non-fast-forward and fetch-first push rejections", () => {
    expect(
      isAuthoritativeNonFastForward({
        kind: "push_rejected",
        message: "The remote rejected the push",
        output: "! [rejected]        main -> main (non-fast-forward)",
      }),
    ).toBe(true);
    expect(
      isAuthoritativeNonFastForward({
        kind: "push_rejected",
        message: "The remote rejected the push",
        output: "! [rejected]        feature -> feature (fetch first)",
      }),
    ).toBe(true);
    expect(
      isAuthoritativeNonFastForward({
        kind: "not_fast_forward",
        message: "Not fast-forward",
        output: null,
      }),
    ).toBe(true);
  });

  it("never classifies auth, network, cancelled, hash mismatch, protection, or unknown rejections as force-push candidates", () => {
    const forbidden = [
      { kind: "auth_failed" as const, message: "Authentication failed for origin", output: "Permission denied" },
      { kind: "network" as const, message: "Could not resolve host", output: "fatal: unable to access" },
      { kind: "cancelled" as const, message: "Cancelled", output: null },
      { kind: "git_failed" as const, message: "fatal: mismatched algorithms: client sha1; server sha256", output: "fatal: mismatched algorithms: client sha1; server sha256" },
      { kind: "push_rejected" as const, message: "Protected branch", output: "! [remote rejected] main -> main (protected branch hook declined)" },
      { kind: "push_rejected" as const, message: "Protected branch", output: "remote: error: GH006: Protected branch update failed for refs/heads/main." },
      { kind: "push_rejected" as const, message: "Denied", output: "! [remote rejected] main -> main (non-fast-forward)" },
      { kind: "push_rejected" as const, message: "Push rejected", output: null },
      { kind: "push_rejected" as const, message: "Push rejected", output: "! [rejected] main -> main (stale info)" },
    ];
    for (const error of forbidden) {
      expect(isAuthoritativeNonFastForward(error)).toBe(false);
    }
    expect(
      isHashMismatchFailure({
        kind: "git_failed",
        message: "mismatched algorithms",
        output: "fatal: mismatched algorithms: client sha1; server sha256",
      }),
    ).toBe(true);
    expect(
      isBranchProtectionRejection({
        kind: "push_rejected",
        message: "Protected",
        output: "! [remote rejected] main -> main (pre-receive hook declined)",
      }),
    ).toBe(true);
    expect(
      isStaleLeaseRejection({
        kind: "push_rejected",
        message: "Stale lease",
        output: "! [rejected] main -> main (stale info)",
      }),
    ).toBe(true);
  });
});

describe("pushFlow plan validation and branch protection", () => {
  it("accepts verified SHA-1 and SHA-256 force-push review plans matching the live snapshot", () => {
    expect(validateForcePushReview(basePlan(), baseSnapshot())).toMatchObject({ ok: true });

    const sha256Snap = baseSnapshot({
      head: { kind: "branch", name: "feature/topic", sha: SHA256_LOCAL },
      upstream: { name: "origin/feature/topic", ahead_behind: { ahead: 2, behind: 1 } },
    });
    const sha256Plan = basePlan({
      lease: {
        remote: "origin",
        branch: "feature/topic",
        remote_ref: "refs/heads/feature/topic",
        local_sha: SHA256_LOCAL,
        expected_sha: SHA256_REMOTE,
      },
      upstream: "origin/feature/topic",
      replaced: { count: 1, commits: [{ sha: SHA256_REMOTE, summary: "Remote SHA-256 commit" }] },
      capability: "verified",
      protection: "unprotected",
    });
    expect(validateForcePushReview(sha256Plan, sha256Snap)).toMatchObject({ ok: true });
  });

  it("withholds Review force-push when capability is unknown or omitted, even with default_branch or unprotected labels", () => {
    const sha256Snap = baseSnapshot({
      head: { kind: "branch", name: "feature/topic", sha: SHA256_LOCAL },
      upstream: { name: "origin/feature/topic", ahead_behind: { ahead: 2, behind: 1 } },
    });
    const unknownSha256 = basePlan({
      lease: {
        remote: "origin",
        branch: "feature/topic",
        remote_ref: "refs/heads/feature/topic",
        local_sha: SHA256_LOCAL,
        expected_sha: SHA256_REMOTE,
      },
      upstream: "origin/feature/topic",
      replaced: { count: 1, commits: [{ sha: SHA256_REMOTE, summary: "Remote SHA-256 commit" }] },
      capability: "unknown",
      protection: "unknown",
    });
    expect(validateForcePushReview(unknownSha256, sha256Snap)).toMatchObject({ ok: false });
    expect(
      validateForcePushReview({ ...unknownSha256, capability: undefined }, sha256Snap),
    ).toMatchObject({ ok: false });
    expect(
      validateForcePushReview({ ...unknownSha256, capability: "unknown", protection: "unprotected" }, sha256Snap),
    ).toMatchObject({ ok: false });

    // A default-branch label alone never establishes force-push permission.
    expect(
      validateForcePushReview(basePlan({ capability: "unknown", protection: "default_branch" }), baseSnapshot()),
    ).toMatchObject({ ok: false });
    expect(
      validateForcePushReview(basePlan({ capability: undefined, protection: "default_branch" }), baseSnapshot()),
    ).toMatchObject({ ok: false });
  });

  it("rejects plans when operation is in progress, capability or protection is disallowed, tips changed, or replaced count is zero", () => {
    expect(validateForcePushPlan(basePlan(), baseSnapshot({ operation: "rebase" }))).toMatchObject({ ok: false });
    expect(validateForcePushPlan(basePlan({ protection: "disallowed" }), baseSnapshot())).toMatchObject({ ok: false });
    expect(validateForcePushPlan(basePlan({ capability: "disallowed", protection: "unknown" }), baseSnapshot())).toMatchObject({ ok: false });
    expect(
      validateForcePushPlan(
        basePlan(),
        baseSnapshot({ head: { kind: "branch", name: "main", sha: "c".repeat(40) } }),
      ),
    ).toMatchObject({ ok: false });
    expect(
      validateForcePushPlan(
        basePlan(),
        baseSnapshot({ head: { kind: "branch", name: "other", sha: SHA1_LOCAL } }),
      ),
    ).toMatchObject({ ok: false });
    expect(
      validateForcePushPlan(
        basePlan(),
        baseSnapshot({ upstream: { name: "upstream/main", ahead_behind: { ahead: 1, behind: 1 } } }),
      ),
    ).toMatchObject({ ok: false });
    expect(
      validateForcePushPlan(
        basePlan({ replaced: { count: 0, commits: [] } }),
        baseSnapshot(),
      ),
    ).toMatchObject({ ok: false });
    expect(
      validateForcePushPlan(
        basePlan({
          lease: { ...basePlan().lease, expected_sha: SHA1_LOCAL },
        }),
        baseSnapshot(),
      ),
    ).toMatchObject({ ok: false });
  });

  it("surfaces branch protection awareness for unprotected, default, disallowed, and unknown targets", () => {
    expect(resolveBranchProtection(basePlan({ capability: "verified", protection: "unprotected" }))).toMatchObject({
      kind: "unprotected",
      tone: "default",
    });
    expect(resolveBranchProtection(basePlan({ capability: "unknown", protection: "unprotected" }))).toMatchObject({
      kind: "unknown",
      tone: "default",
    });
    expect(resolveBranchProtection(basePlan({ capability: "verified", protection: "default_branch" }))).toMatchObject({
      kind: "default_branch",
      tone: "attention",
    });
    expect(resolveBranchProtection(basePlan({ capability: "unknown", protection: "default_branch" }))).toMatchObject({
      kind: "default_branch",
      tone: "attention",
    });
    expect(resolveBranchProtection(basePlan({ capability: "disallowed", protection: "disallowed" }))).toMatchObject({
      kind: "disallowed",
      tone: "danger",
    });
    expect(
      resolveBranchProtection(
        basePlan({
          lease: { ...basePlan().lease, remote_ref: "refs/heads/feature/x" },
          capability: undefined,
          protection: undefined,
        }),
      ),
    ).toMatchObject({ kind: "unknown", tone: "default" });
    expect(
      resolveBranchProtection(
        basePlan({
          lease: { ...basePlan().lease, remote_ref: "refs/heads/release/2.0" },
          capability: undefined,
          protection: undefined,
        }),
      ),
    ).toMatchObject({ kind: "default_branch", tone: "attention" });
  });

  it("formats all pull policies clearly", () => {
    expect(pullPolicyLabel("fast_forward_only")).toBe("Fast-forward only");
    expect(pullPolicyLabel("fast_forward_or_merge")).toBe("Fast-forward, merge if needed");
    expect(pullPolicyLabel("rebase")).toBe("Rebase");
  });
});
