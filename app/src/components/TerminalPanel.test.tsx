import { createRoot, createSignal, type Setter } from "solid-js";
import { render } from "solid-js/web";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { TerminalPlacement, TerminalStatus } from "../state/terminalModel";
import type { TerminalSession } from "../state/terminalSession";
import { createTerminals, type Terminals } from "../state/terminals";
import { TerminalPanel } from "./TerminalPanel";

class ResizeObserverStub {
  observe() {}
  disconnect() {}
}

let dispose: (() => void) | undefined;

afterEach(() => {
  dispose?.();
  dispose = undefined;
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
});

function mount(placement: TerminalPlacement) {
  vi.stubGlobal("ResizeObserver", ResizeObserverStub);
  const log: string[] = [];
  let setStatus!: Setter<TerminalStatus>;
  let terminals!: Terminals;
  createRoot(() => {
    terminals = createTerminals(() => {
      const [status, set] = createSignal<TerminalStatus>({ kind: "running" });
      setStatus = set;
      return {
        status,
        attach: (container) => log.push(`attach ${container.className}`),
        detach: () => log.push("detach"),
        fit: () => undefined,
        focus: () => undefined,
        setTheme: () => undefined,
        restart: () => log.push("restart"),
        dispose: () => log.push("dispose"),
      } satisfies TerminalSession;
    });
  });
  terminals.show("/w/repo", placement);
  const host = document.createElement("div");
  document.body.append(host);
  dispose = render(() => <TerminalPanel path="/w/repo" placement={placement} terminals={terminals} theme={() => "dark"} />, host);
  const button = (name: string) => host.querySelector<HTMLButtonElement>(`button[aria-label="${name}"]`);
  return { host, log, terminals, button, setStatus: (status: TerminalStatus) => setStatus(status) };
}

describe("terminal panel", () => {
  it("opens the shell in the repository folder at the bottom with a row resizer and its controls", () => {
    const { host, log, button } = mount("bottom");

    expect(host.querySelector('[aria-label="Terminal"]')?.classList.contains("bottom")).toBe(true);
    expect(host.querySelector(".terminal-path")?.textContent).toBe("/w/repo");
    expect(host.querySelector('[role="separator"][aria-label="Resize terminal"]')?.getAttribute("aria-orientation")).toBe("horizontal");
    expect(host.querySelector('[role="status"]')?.textContent).toBe("Running");
    expect(button("Open terminal as a full view")?.dataset.shortcut).toBe("⌘⇧J");
    expect(button("Hide terminal")?.dataset.shortcut).toBe("⌘J");
    expect(log).toEqual(["attach terminal-screen"]);
  });

  it("resizes the bottom panel from the keyboard and resets it with Home", () => {
    const { host, terminals } = mount("bottom");
    const handle = host.querySelector<HTMLElement>('[aria-label="Resize terminal"]') as HTMLElement;

    handle.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }));
    expect(terminals.height("/w/repo")).toBe(296);
    handle.dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true }));
    expect(terminals.height("/w/repo")).toBe(280);
  });

  it("moves to the full view and back, hides without ending the shell, and closes by ending it", () => {
    const { button, terminals, log } = mount("view");

    expect(button("Dock terminal at the bottom")?.dataset.shortcut).toBe("⌘J");
    button("Dock terminal at the bottom")?.click();
    expect(terminals.placement("/w/repo")).toBe("bottom");
    button("Hide terminal")?.click();
    expect(terminals.placement("/w/repo")).toBeUndefined();
    expect(log).not.toContain("dispose");
    button("Close terminal")?.click();
    expect(log).toContain("dispose");
    expect(terminals.running("/w/repo")).toBe(false);
  });

  it("offers Restart shell only after the shell exits or fails to start", () => {
    const { host, log, setStatus } = mount("bottom");
    const restart = () => [...host.querySelectorAll("button")].find((entry) => entry.textContent?.trim() === "Restart shell");

    expect(restart()).toBeUndefined();
    setStatus({ kind: "exited", code: 1 });
    expect(host.querySelector('[role="status"]')?.textContent).toBe("Shell exited with code 1");
    restart()?.click();
    setStatus({ kind: "failed", message: "no such file" });
    expect(host.querySelector('[role="status"]')?.classList.contains("error")).toBe(true);

    expect(log).toContain("restart");
  });
});
