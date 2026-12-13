import { render } from "solid-js/web";
import { afterEach, describe, expect, it } from "vitest";
import { deleteRemoteBranchesCopy, forcePushCopy, pushBlockedCopy, type ConfirmCopy } from "../state/confirmCopy";
import { ConfirmDialog } from "./ConfirmDialog";

let dispose: (() => void) | undefined;

afterEach(() => {
  dispose?.();
  dispose = undefined;
  document.body.innerHTML = "";
});

const names = (count: number) => Array.from({ length: count }, (_, index) => `abc000${index} Commit ${index}`);

function mount(
  copy: ConfirmCopy,
  onConfirm: (option: boolean) => void = () => undefined,
  onSecondary?: () => void,
  onCancel: () => void = () => undefined,
) {
  const host = document.createElement("div");
  document.body.append(host);
  dispose = render(() => <ConfirmDialog copy={copy} onConfirm={onConfirm} onSecondary={onSecondary} onCancel={onCancel} />, host);
  return host;
}

const base: ConfirmCopy = { title: "Rebase?", consequences: [], names: [], confirmLabel: "Rebase" };

describe("ConfirmDialog name list", () => {
  it("counts the names it does not show from the names it was given", () => {
    const host = mount({ ...base, names: names(20) });

    expect(host.querySelectorAll(".dialog-names li.ref")).toHaveLength(8);
    expect(host.querySelector(".dialog-names li:not(.ref)")?.textContent).toBe("and 12 more");
  });

  it("counts the names it does not show from the true total when the list is only a preview", () => {
    const host = mount({ ...base, names: names(20), total: 5000 });

    expect(host.querySelector(".dialog-names li:not(.ref)")?.textContent).toBe("and 4,992 more");
  });

  it("keeps every target in a large remote deletion visible or reachable by keyboard", () => {
    const refs = Array.from({ length: 12 }, (_, index) => `origin/branch-${index}`);
    const host = mount(deleteRemoteBranchesCopy(refs));
    const list = host.querySelector<HTMLUListElement>(".dialog-names");
    expect([...host.querySelectorAll(".dialog-names li")].map((entry) => entry.textContent)).toEqual(refs);
    document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true }));
    expect(document.activeElement).toBe(list);
  });

  it("applies the true total to the second list too", () => {
    const host = mount({ ...base, names: ["x"], also: { heading: "Left without a name", names: names(20), total: 1500 } });

    expect(host.querySelector(".dialog-names li:not(.ref)")?.textContent).toBe("and 1,492 more");
  });
});

describe("ConfirmDialog option", () => {
  const option = { label: "Also delete tag v1 from origin", checked: true, detail: { on: "origin loses v1.", off: "origin keeps v1." } };
  const checkbox = (host: HTMLElement) => host.querySelector<HTMLInputElement>(".dialog input[type=checkbox]");
  const confirmButton = (host: HTMLElement) => host.querySelector<HTMLButtonElement>(".foot .btn:last-child");

  it("shows no checkbox when the copy has no option", () => {
    expect(checkbox(mount(base))).toBeNull();
  });

  it("starts as the copy says, names the consequence of the current state, and hands the choice to the confirmation", () => {
    const chosen: boolean[] = [];
    const host = mount({ ...base, option }, (value) => chosen.push(value));

    expect(checkbox(host)?.checked).toBe(true);
    expect(host.querySelector("label.check")?.textContent).toContain("Also delete tag v1 from origin");
    expect(host.querySelector(".dialog-option-detail")?.textContent).toBe("origin loses v1.");

    checkbox(host)?.click();
    expect(host.querySelector(".dialog-option-detail")?.textContent).toBe("origin keeps v1.");
    confirmButton(host)?.click();
    expect(chosen).toEqual([false]);
  });

  it("shows the reason instead of the consequence and confirms false when the option is unavailable", () => {
    const chosen: boolean[] = [];
    const host = mount({ ...base, option: { ...option, checked: false, disabledReason: "This repository has no origin remote" } }, (value) => chosen.push(value));

    expect(checkbox(host)?.disabled).toBe(true);
    expect(checkbox(host)?.checked).toBe(false);
    expect(host.querySelector(".dialog-option-detail")?.textContent).toBe("This repository has no origin remote");
    confirmButton(host)?.click();
    expect(chosen).toEqual([false]);
  });
});

describe("ConfirmDialog details, secondary action, and safe keyboard focus", () => {
  it("renders full 40-char SHA-1 and 64-char SHA-256 tips in code elements and defaults focus to Cancel on destructive force push", () => {
    const sha1Local = "a".repeat(40);
    const sha1Remote = "b".repeat(40);
    const sha256Local = "1".repeat(64);
    const sha256Remote = "2".repeat(64);

    const first = mount(
      forcePushCopy({
        lease: {
          remote: "origin",
          branch: "main",
          remote_ref: "refs/heads/main",
          local_sha: sha1Local,
          expected_sha: sha1Remote,
        },
        upstream: "origin/main",
        replaced: { count: 1, commits: [{ sha: sha1Remote, summary: "Remote SHA-1" }] },
        capability: "verified",
        protection: "default_branch",
      }),
    );
    const codes1 = [...first.querySelectorAll("code.dialog-code")].map((el) => el.textContent);
    expect(codes1).toContain("origin · refs/heads/main");
    expect(codes1).toContain(sha1Local);
    expect(codes1).toContain(sha1Remote);
    expect(first.querySelector(".dialog-detail.attention dd")?.textContent).toContain("Default or shared branch");
    expect(document.activeElement?.textContent).toBe("Cancel");

    dispose?.();
    document.body.innerHTML = "";

    const second = mount(
      forcePushCopy({
        lease: {
          remote: "origin",
          branch: "feature/very-long-branch-name-for-sha256-overflow-check",
          remote_ref: "refs/heads/feature/very-long-branch-name-for-sha256-overflow-check",
          local_sha: sha256Local,
          expected_sha: sha256Remote,
        },
        upstream: "origin/feature/very-long-branch-name-for-sha256-overflow-check",
        replaced: { count: 1, commits: [{ sha: sha256Remote, summary: "Remote SHA-256" }] },
        capability: "verified",
        protection: "unprotected",
      }),
    );
    const codes2 = [...second.querySelectorAll("code.dialog-code")].map((el) => el.textContent);
    expect(codes2).toContain(sha256Local);
    expect(codes2).toContain(sha256Remote);
    expect(document.activeElement?.textContent).toBe("Cancel");
  });

  it("never defaults focus to confirm on a non-neutral danger dialog even when defaultFocus is confirm", () => {
    mount({ ...base, neutral: false, defaultFocus: "confirm", confirmLabel: "Delete" });
    expect(document.activeElement?.textContent).toBe("Cancel");
  });

  it("defaults focus to Pull to update on neutral push-blocked recovery, supports Review force-push…, Tab cycling, and Escape", () => {
    const events: string[] = [];
    const host = mount(
      pushBlockedCopy({
        branch: "feature/topic",
        upstream: "origin/feature/topic",
        remote: "origin",
        remoteRef: "refs/heads/feature/topic",
        pullMode: "rebase",
        ahead: 2,
        behind: 1,
        dirtyFiles: 2,
        canReviewForcePush: true,
      }),
      () => events.push("confirm"),
      () => events.push("secondary"),
      () => events.push("cancel"),
    );

    const buttons = [...host.querySelectorAll<HTMLButtonElement>(".foot button")];
    expect(buttons.map((b) => b.textContent)).toEqual(["Cancel", "Review force-push…", "Pull to update"]);
    expect(document.activeElement).toBe(buttons[2]);
    expect(host.querySelector(".dialog")?.classList.contains("neutral")).toBe(true);
    expect(host.querySelector(".dialog-detail.attention dd")?.textContent).toContain("2 local files have uncommitted changes");

    document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    expect(document.activeElement).toBe(buttons[0]);
    document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    expect(document.activeElement).toBe(buttons[1]);
    document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true }));
    expect(document.activeElement).toBe(buttons[0]);

    buttons[1]?.click();
    buttons[2]?.click();
    document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(events).toEqual(["secondary", "confirm", "cancel"]);
  });

  it("omits the secondary button when force-push review is withheld", () => {
    const host = mount(
      pushBlockedCopy({
        branch: "main",
        upstream: "origin/main",
        remote: "origin",
        remoteRef: "refs/heads/main",
        pullMode: "fast_forward_only",
        ahead: 1,
        behind: 1,
        dirtyFiles: 0,
        canReviewForcePush: false,
        forcePushWithheldReason: "The remote disallows non-fast-forward pushes on this branch.",
      }),
    );
    const buttons = [...host.querySelectorAll<HTMLButtonElement>(".foot button")];
    expect(buttons.map((b) => b.textContent)).toEqual(["Cancel", "Pull to update"]);
    expect(document.activeElement).toBe(buttons[1]);
  });
});
