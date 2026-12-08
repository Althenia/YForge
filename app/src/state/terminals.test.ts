import { createRoot, createSignal } from "solid-js";
import { describe, expect, it } from "vitest";
import { clampHeight, exitLine, statusText, TERMINAL_HEIGHT, type TerminalStatus } from "./terminalModel";
import type { TerminalSession } from "./terminalSession";
import { createTerminals } from "./terminals";

function fakeSession(log: string[], path: string): TerminalSession {
  const [status] = createSignal<TerminalStatus>({ kind: "running" });
  return {
    status,
    attach: () => log.push(`attach ${path}`),
    detach: () => log.push(`detach ${path}`),
    fit: () => undefined,
    focus: () => undefined,
    setTheme: () => undefined,
    restart: () => log.push(`restart ${path}`),
    dispose: () => log.push(`dispose ${path}`),
  };
}

function setup() {
  const log: string[] = [];
  const created: string[] = [];
  const terminals = createRoot(() =>
    createTerminals((path) => {
      created.push(path);
      return fakeSession(log, path);
    }),
  );
  return { terminals, log, created };
}

describe("repository terminals", () => {
  it("keeps one terminal per repository folder and toggles it at the bottom", () => {
    const { terminals, created } = setup();

    expect(terminals.placement("/r")).toBeUndefined();
    terminals.toggle("/r");
    expect(terminals.placement("/r")).toBe("bottom");
    expect(terminals.placement("/other")).toBeUndefined();
    expect(terminals.session("/r")).toBe(terminals.session("/r"));
    terminals.toggle("/r");

    expect(terminals.placement("/r")).toBeUndefined();
    expect(terminals.running("/r")).toBe(true);
    expect(created).toEqual(["/r"]);
  });

  it("moves the same shell between the bottom panel and the full view, and hiding keeps it running", () => {
    const { terminals, log } = setup();
    const shell = terminals.session("/r");

    terminals.show("/r", "view");
    expect(terminals.placement("/r")).toBe("view");
    terminals.show("/r", "bottom");
    terminals.hide("/r");

    expect(terminals.placement("/r")).toBeUndefined();
    expect(terminals.session("/r")).toBe(shell);
    expect(log).toEqual([]);
  });

  it("ends the shell on close and when its repository tab is no longer open", () => {
    const { terminals, log } = setup();
    terminals.session("/a");
    terminals.session("/b");
    terminals.show("/b", "bottom");
    terminals.setHeight("/b", 400);

    terminals.close("/a");
    terminals.prune(["/c"]);

    expect(log).toEqual(["dispose /a", "dispose /b"]);
    expect(terminals.running("/b")).toBe(false);
    expect(terminals.placement("/b")).toBeUndefined();
    expect(terminals.height("/b")).toBe(TERMINAL_HEIGHT.initial);
  });

  it("keeps the bottom panel between its minimum and the room the window leaves", () => {
    expect(clampHeight(40, 900)).toBe(TERMINAL_HEIGHT.min);
    expect(clampHeight(320.4, 900)).toBe(320);
    expect(clampHeight(2000, 900)).toBe(900 - TERMINAL_HEIGHT.reserve);
    expect(clampHeight(500, 250)).toBe(TERMINAL_HEIGHT.min);
  });

  it("states the shell status in text and tells how to start a new shell after an exit", () => {
    expect(statusText({ kind: "exited", code: 2 })).toBe("Shell exited with code 2");
    expect(statusText({ kind: "exited", code: null })).toBe("Shell exited");
    expect(statusText({ kind: "failed", message: "no such file" })).toBe("Could not start the shell: no such file");
    expect(exitLine(0)).toBe("\r\n[Shell exited with code 0. Restart to start a new shell.]\r\n");
  });
});
