import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { render } from "solid-js/web";
import { EditorView } from "@codemirror/view";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { createRoot } from "solid-js";
import { App } from "./App";
import { flush, testSession } from "./components/testkit";
import type { RepoSnapshot } from "./ipc/bindings/RepoSnapshot";
import { createFileOps, unsavedEditorFile } from "./state/fileOps";
import { stubScrollLayout } from "./components/virtualTestkit";
import { defaultSettings } from "./state/settingsModel";

class ResizeObserverStub {
  observe = () => undefined;
  unobserve = () => undefined;
  disconnect = () => undefined;
}

let dispose: (() => void) | undefined;
let restoreLayout: (() => void) | undefined;

Element.prototype.scrollIntoView = () => undefined;

const settle = (event: Event) => event.preventDefault();

beforeEach(() => {
  restoreLayout = stubScrollLayout({ viewport: 400, row: 32, total: 20_000 });
  vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
  vi.stubGlobal("ResizeObserver", ResizeObserverStub);
  vi.stubEnv("DEV", false);
  mockWindows("main");
  window.addEventListener("error", settle);
  window.scrollTo = () => undefined;
  window.matchMedia = (() => ({ matches: true, addEventListener: () => undefined, removeEventListener: () => undefined })) as unknown as typeof window.matchMedia;
});

afterEach(async () => {
  window.removeEventListener("error", settle);
  dispose?.();
  dispose = undefined;
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
  restoreLayout?.();
  await flush();
  document.body.innerHTML = "";
  clearMocks();
});

describe("shell sheets and the repository search palette", () => {
  function mountApp(extra: Record<string, unknown> = {}) {
    mockIPC(
      (cmd, args) => {
        if (cmd in extra) return typeof extra[cmd] === "function" ? (extra[cmd] as (args: unknown) => unknown)(args) : extra[cmd];
        if (cmd === "repo_open") throw { kind: "not_a_repository", message: "not a repository", output: null };
        if (cmd === "settings_load") return defaultSettings;
        if (cmd === "repo_aliases_list") return [];
        if (cmd === "session_load") return { tabs: [], active: 0, groups: [] };
        if (cmd === "launch_path") return "/nowhere";
        if (cmd === "activity_list" || cmd === "recents_list") return [];
        return null;
      },
      { shouldMockEvents: true },
    );
    window.location.hash = "#/launcher";
    const host = document.createElement("div");
    document.body.append(host);
    dispose = render(() => <App />, host);
    return host;
  }

  it("opens the palette scoped to repositories with ⇧⌘O, listing the known repositories", async () => {
    const host = mountApp({ recents_list: [{ path: "/work/api", opened_at: 1 }], repositories_list: { folders: [], repos: [{ path: "/work/api", folder: null, opened_at: 1, exists: true }, { path: "/scan/web", folder: "/scan", opened_at: null, exists: true }] } });
    await flush(80);

    document.dispatchEvent(new KeyboardEvent("keydown", { key: "O", metaKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    await flush(80);

    expect(host.querySelector(".palette .pal-chip.scope")?.textContent).toContain("Open repo");
    expect(host.querySelector<HTMLInputElement>('.palette input[aria-label="Command"]')?.placeholder).toBe("Search for a repository to open");
    expect([...host.querySelectorAll(".palette .pal-item .pal-label")].map((label) => label.textContent)).toEqual(["/work/api", "/scan/web"]);
  });

  it("lists only repository roots in Open repo, matches no linked worktree, and opens one from its typed path", async () => {
    const opened: string[] = [];
    const tokens = document.createElement("style");
    tokens.textContent = readFileSync(resolve(import.meta.dirname, "styles/tokens.css"), "utf8");
    document.head.append(tokens);
    onTestFinished(() => tokens.remove());
    const host = mountApp({
      launch_path: null,
      app_info: { app_version: "0.1.0", git_version: "2.50.0" },
      session_load: { tabs: ["/work/api", "/work/api-linked"], active: 0, groups: [] },
      repo_open: (args: { path: string }) => {
        opened.push(args.path);
        return { root: args.path, main_root: "/work/api", head: { kind: "unborn", branch: "main" }, files: [], counts: {}, remotes: [], branches: [], tags: [], stashes: [], worktrees: [], operation: null, upstream: null };
      },
      recents_list: [{ path: "/work/api-linked", opened_at: 3 }, { path: "/work/api", opened_at: 2 }, { path: "/old/linked", opened_at: 1 }],
      recent_add: [{ path: "/work/api-linked", opened_at: 4 }, { path: "/work/api", opened_at: 2 }],
      repositories_list: { folders: [], repos: [{ path: "/work/api", folder: null, opened_at: 2, exists: true }, { path: "/scan/web", folder: "/scan", opened_at: null, exists: true }] },
    });
    await flush(80);
    const labels = () => [...host.querySelectorAll(".palette .pal-item .pal-label")].map((label) => label.textContent);
    const input = () => host.querySelector<HTMLInputElement>('.palette input[aria-label="Command"]');
    const typeQuery = (text: string) => {
      const field = input();
      if (field === null) throw new Error("no palette input");
      field.value = text;
      field.dispatchEvent(new InputEvent("input", { bubbles: true }));
    };

    document.dispatchEvent(new KeyboardEvent("keydown", { key: "O", metaKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    await flush(80);
    expect(labels()).toEqual(["/work/api", "/scan/web"]);

    typeQuery("linked");
    await flush();
    expect(labels()).toEqual([]);

    typeQuery("/work/api-linked");
    await flush();
    expect(labels()).toEqual(["/work/api-linked"]);
    opened.length = 0;
    input()?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    await flush(80);

    expect(opened).toEqual(["/work/api-linked"]);
    expect(host.querySelector(".palette")).toBeNull();
  });

  it("confirms before initializing a launch folder that is not a repository and opens it after Initialize repository", async () => {
    const initialized: unknown[] = [];
    let ready = false;
    const host = mountApp({
      launch_path: "/plain",
      repo_open: () => {
        if (ready) return { root: "/plain", main_root: "/plain", head: { kind: "unborn", branch: "main" }, files: [], counts: {}, remotes: [], branches: [], tags: [], stashes: [], worktrees: [], operation: null, upstream: null };
        throw { kind: "uninitialized_folder", message: "/plain is not inside a Git repository", output: null };
      },
      init_repo: () => {
        ready = true;
        initialized.push("/plain");
        return "/plain";
      },
    });
    await flush(80);

        const dialog = host.querySelector('[role="alertdialog"]');
    expect(dialog?.querySelector("h3")?.textContent).toBe("Initialize a Git repository?");
    expect(dialog?.textContent).toContain("/plain");
    expect(initialized).toEqual([]);
    [...(dialog?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find((button) => button.textContent === "Initialize repository")?.click();
    await flush(120);

    expect(initialized).toEqual(["/plain"]);
    expect(host.querySelector('[role="alertdialog"]')).toBeNull();
  });

  it("asks with the editor's discard copy before File → Close Tab closes a repository with unsaved edits", async () => {
    const plain = { root: "/plain", main_root: "/plain", head: { kind: "unborn", branch: "main" }, files: [], counts: {}, remotes: [], branches: [], tags: [], stashes: [], worktrees: [], operation: null, upstream: null };
    const tokens = document.createElement("style");
    tokens.textContent = readFileSync(resolve(import.meta.dirname, "styles/tokens.css"), "utf8");
    document.head.append(tokens);
    onTestFinished(() => tokens.remove());
    const host = mountApp({ launch_path: "/plain", repo_open: plain, app_info: { app_version: "0.1.0", git_version: "2.50.0" }, file_editable: { text: "one\n", eol: "\n", size: 4 } });
    await flush(120);
    const files = createRoot(() => createFileOps(testSession("/plain", plain as unknown as RepoSnapshot), { confirm: () => undefined, fail: () => undefined }));
    await files.editFile("a.txt");
    await flush(40);
    const editor = EditorView.findFromDOM(host.querySelector<HTMLElement>(".cm-editor") as HTMLElement) as EditorView;
    editor.dispatch({ changes: { from: 0, to: 0, insert: "zero\n" } });
    await flush();
    const repoTab = () => [...host.querySelectorAll('[role="tab"]')].find((tab) => tab.getAttribute("data-tip") === "/plain");
    expect(repoTab()?.getAttribute("aria-selected")).toBe("true");

    await emit("menu-action", "tab.close");
    await flush(40);

    const dialog = host.querySelector('[role="alertdialog"]');
    expect(dialog?.querySelector("h3")?.textContent).toBe("Discard unsaved edits to a.txt?");
    expect(repoTab()).not.toBeUndefined();
    [...(dialog?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find((button) => button.textContent === "Discard edits")?.click();
    await flush(40);

    expect(host.querySelector('[role="alertdialog"]')).toBeNull();
    expect(repoTab()).toBeUndefined();
    expect(unsavedEditorFile("/plain")).toBeUndefined();
    expect(files.editing()).toBeUndefined();
  });

  it("shows the keyboard shortcuts sheet for Help → Keyboard Shortcuts and closes it with Escape", async () => {
    const host = mountApp();
    await flush(80);

    await emit("menu-action", "help.shortcuts");
    await flush(80);

    expect(host.querySelector('[role="dialog"] h3')?.textContent).toBe("Keyboard shortcuts");
    expect(host.querySelector(".palette")).toBeNull();
    expect(host.querySelectorAll(".shortcut-group li").length).toBeGreaterThan(20);
    host.querySelector('[role="dialog"]')?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await flush();
    expect(host.querySelector('[role="dialog"]')).toBeNull();
  });

  it("shows the logs sheet from the palette's Error log command", async () => {
    const host = mountApp({ crash_list: [] });
    await flush(80);

    document.dispatchEvent(new KeyboardEvent("keydown", { key: "k", metaKey: true, bubbles: true, cancelable: true }));
    await flush(40);
    const input = host.querySelector<HTMLInputElement>('.palette input[aria-label="Command"]');
    if (input === null) throw new Error("no palette");
    input.value = "error log";
    input.dispatchEvent(new InputEvent("input", { bubbles: true }));
    await flush(40);
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    await flush(80);

    expect(host.querySelector('[role="dialog"] h3')?.textContent).toBe("Logs");
    expect(host.querySelector('.logs-tabs [role="tab"][aria-selected="true"]')?.textContent).toBe("Error log");
  });
});
