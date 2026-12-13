import type { ForcePushPlan } from "../ipc/bindings/ForcePushPlan";
import type { ForcePushProtection } from "../ipc/bindings/ForcePushProtection";
import type { PullMode } from "../ipc/bindings/PullMode";
import type { RepoSnapshot } from "../ipc/bindings/RepoSnapshot";
import type { IpcError } from "../ipc/client";

const HEX_HASH = /^[0-9a-f]{4,64}$/i;
const HASH_MISMATCH = /mismatched algorithms|does not support this repository's (?:object format|hash algorithm)/i;
const REMOTE_REJECTED = /\[\s*remote rejected\s*\]/i;
const PROTECTION_OR_POLICY =
  /protected branch|pre-receive hook|hook declined|denynonfastforwards|cannot force[- ]push|force[- ]push(?:es|ing)? (?:is |are )?(?:not allowed|disabled|prohibited|forbidden)|GH006/i;
const NON_FAST_FORWARD_REJECTED = /\[\s*rejected\s*\].*\((?:non-fast-forward|fetch first)\)/i;
const STALE_LEASE_REJECTED = /\[\s*rejected\s*\].*\(stale info\)/i;

const errorText = (error: Pick<IpcError, "message" | "output">): string => `${error.output ?? ""}\n${error.message}`;

export function isHashMismatchFailure(error: Pick<IpcError, "kind" | "message" | "output">): boolean {
  return (error.kind as string) === "algorithm_mismatch" || HASH_MISMATCH.test(errorText(error));
}

export function isBranchProtectionRejection(error: Pick<IpcError, "kind" | "message" | "output">): boolean {
  if (error.kind !== "push_rejected") return false;
  const text = errorText(error);
  return REMOTE_REJECTED.test(text) || PROTECTION_OR_POLICY.test(text);
}

export function isAuthoritativeNonFastForward(error: Pick<IpcError, "kind" | "message" | "output">): boolean {
  if (error.kind === "cancelled" || error.kind === "auth_failed" || error.kind === "network") return false;
  if (isHashMismatchFailure(error)) return false;
  if (isBranchProtectionRejection(error)) return false;
  if (error.kind === "not_fast_forward") return true;
  if (error.kind !== "push_rejected") return false;
  return NON_FAST_FORWARD_REJECTED.test(error.output ?? "");
}

export function isStaleLeaseRejection(error: Pick<IpcError, "kind" | "message" | "output">): boolean {
  return error.kind === "push_rejected" && STALE_LEASE_REJECTED.test(error.output ?? "");
}

export function isValidCommitHash(sha: string): boolean {
  return HEX_HASH.test(sha);
}

export function isSharedDefaultBranchRef(remoteRef: string): boolean {
  const short = remoteRef.startsWith("refs/heads/") ? remoteRef.slice("refs/heads/".length) : remoteRef;
  return (
    short === "main" ||
    short === "master" ||
    short === "trunk" ||
    short === "develop" ||
    short === "production" ||
    short.startsWith("release/")
  );
}

export type ResolvedProtection = {
  kind: ForcePushProtection;
  label: string;
  tone: "default" | "attention" | "danger";
};

export function resolveBranchProtection(plan: ForcePushPlan): ResolvedProtection {
  const short = plan.lease.remote_ref.startsWith("refs/heads/")
    ? plan.lease.remote_ref.slice("refs/heads/".length)
    : plan.lease.remote_ref;
  const rawKind: ForcePushProtection =
    plan.capability === "disallowed"
      ? "disallowed"
      : plan.protection ?? (isSharedDefaultBranchRef(plan.lease.remote_ref) ? "default_branch" : "unknown");
  const kind: ForcePushProtection =
    rawKind === "unprotected" && plan.capability !== "verified" ? "unknown" : rawKind;
  if (kind === "disallowed") {
    return {
      kind,
      tone: "danger",
      label: `Force-pushing ${short} is disallowed by the remote configuration.`,
    };
  }
  if (kind === "default_branch") {
    return {
      kind,
      tone: "attention",
      label:
        plan.capability === "verified"
          ? `Default or shared branch (${short}). Rewriting shared history affects collaborators.`
          : `Protected or default branch (${short}). Remote protection cannot be verified locally; rewriting shared history affects collaborators and server rules may reject this push.`,
    };
  }
  if (kind === "unprotected") {
    return {
      kind,
      tone: "default",
      label: "No branch protection or receive hooks found on this local remote.",
    };
  }
  return {
    kind,
    tone: "default",
    label: "Remote branch protection cannot be verified locally. Server protection rules and hooks still apply.",
  };
}

export type PlanCheck = { ok: true; plan: ForcePushPlan } | { ok: false; reason: string };

export function validateForcePushPlan(
  plan: ForcePushPlan,
  snapshot: RepoSnapshot,
  options: { requireVerifiedCapability?: boolean } = {},
): PlanCheck {
  if (snapshot.operation !== null) {
    return { ok: false, reason: "Finish the operation in progress before reviewing a force push." };
  }
  if (snapshot.head.kind !== "branch" || snapshot.upstream === null) {
    return { ok: false, reason: "Force Push with Lease requires a checked-out branch with a tracked remote upstream." };
  }
  if (plan.capability === "disallowed" || plan.protection === "disallowed") {
    return { ok: false, reason: "The remote disallows non-fast-forward pushes on this branch." };
  }
  if (
    plan.lease.branch !== snapshot.head.name ||
    plan.lease.local_sha !== snapshot.head.sha ||
    plan.upstream !== snapshot.upstream.name
  ) {
    return { ok: false, reason: "The branch or local tip changed while checking the remote." };
  }
  if (
    plan.lease.remote.trim() === "" ||
    !plan.lease.remote_ref.startsWith("refs/heads/") ||
    !isValidCommitHash(plan.lease.local_sha) ||
    !isValidCommitHash(plan.lease.expected_sha) ||
    plan.lease.expected_sha === plan.lease.local_sha ||
    plan.replaced.count <= 0
  ) {
    return { ok: false, reason: "Remote status could not be verified for Force Push with Lease." };
  }
  if (options.requireVerifiedCapability && plan.capability !== "verified") {
    return {
      ok: false,
      reason:
        "Remote force-push capability and branch protection could not be independently verified for this target, so Review force-push is withheld.",
    };
  }
  return { ok: true, plan };
}

export function validateForcePushReview(plan: ForcePushPlan, snapshot: RepoSnapshot): PlanCheck {
  return validateForcePushPlan(plan, snapshot, { requireVerifiedCapability: true });
}

export function pullPolicyLabel(mode: PullMode): string {
  switch (mode) {
    case "fast_forward_only":
      return "Fast-forward only";
    case "fast_forward_or_merge":
      return "Fast-forward, merge if needed";
    case "rebase":
      return "Rebase";
  }
}
