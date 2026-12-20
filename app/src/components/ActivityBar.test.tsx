import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ActivityEntry } from "../ipc/bindings/ActivityEntry";
import type { AppInfo } from "../ipc/bindings/AppInfo";
import { defaultSettings } from "../state/settingsModel";
import { ActivityBar } from "./ActivityBar";
import { flush, mountWithApp } from "./testkit";

let dispose: (() => void) | undefined;

afterEach(async () => {
  dispose?.();
  dispose = undefined;
  await flush();
  document.body.innerHTML = "";
  clearMocks();
});

const info: AppInfo = { app_version: "0.4.0", git_version: "2.47.0" };

const entry = (id: number, repo: string, summary: string): ActivityEntry => ({
  id,
  repo,
  operation: "Commit",
  summary,
  started_at: 1000 + id,
  duration_ms: 12,
  ok: true,
  local: true,
  toast: false,
  error: null,
  commands: [],
  undo: { kind: "unavailable", reason: "" },
});

async function mountActivity(entries: ActivityEntry[] = [], onOpenShortcuts?: () => void) {
  mockIPC(
    (cmd) => {
      if (cmd === "settings_load") return defaultSettings;
      if (cmd === "session_load") return { tabs: ["/work/repo"], active: 0, groups: [] };
      if (cmd === "activity_list") return entries;
      if (cmd === "recents_list" || cmd === "repo_aliases_list") return [];
      if (cmd === "profiles_list" || cmd === "launch_path") return null;
      if (cmd === "repo_open") return { root: "/work/repo", main_root: "/work/repo" };
      return null;
    },
    { shouldMockEvents: true },
  );
  const mounted = mountWithApp(() => <ActivityBar info={info} root="/work/repo" {...(onOpenShortcuts === undefined ? {} : { onOpenShortcuts })} />);
  dispose = mounted.dispose;
  await mounted.app.boot();
  await flush();
  return mounted;
}

describe("ActivityBar", () => {
  it("shows app and git versions, repository root with ltr bdi, and only the latest activity for the current repo", async () => {
    const { host, app } = await mountActivity([
      entry(1, "/work/repo", "Fetched origin"),
      entry(2, "/work/other", "Committed elsewhere"),
      entry(3, "/work/repo", "Staged 2 files"),
    ]);

    expect(host.textContent).toContain("YForge 0.4.0");
    expect(host.querySelector(".activity-version")).not.toBeNull();
    expect(host.querySelector(".activity code")?.textContent).toBe("2.47.0");
    expect(host.querySelector(".path-line bdi")?.getAttribute("dir")).toBe("ltr");
    expect(host.querySelector(".path-line bdi")?.textContent).toBe("/work/repo");
    expect(host.querySelector(".activity-latest")?.textContent).toContain("Staged 2 files");
    expect(host.textContent).not.toContain("Committed elsewhere");

    const toggle = host.querySelector<HTMLButtonElement>("button.activity-toggle");
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");
    expect(toggle?.getAttribute("aria-controls")).toBe("activity-drawer");
    toggle?.click();
    await flush();
    expect(app.drawerOpen()).toBe(true);
    expect(toggle?.getAttribute("aria-expanded")).toBe("true");
  });

  it("renders a Keyboard shortcuts trigger when onOpenShortcuts is provided", async () => {
    const openShortcuts = vi.fn();
    const { host } = await mountActivity([], openShortcuts);

    const shortcuts = host.querySelector<HTMLButtonElement>('button[aria-label="Keyboard shortcuts"]');
    expect(shortcuts).not.toBeNull();
    shortcuts?.click();
    expect(openShortcuts).toHaveBeenCalledOnce();
  });
});
