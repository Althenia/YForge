import { FitAddon } from "@xterm/addon-fit";
import { Terminal, type ITheme } from "@xterm/xterm";
import { createSignal, type Accessor } from "solid-js";
import { client } from "../ipc/client";
import { failureNotice } from "./errorNotice";
import { exitLine, type TerminalStatus } from "./terminalModel";

export type TerminalSession = {
  status: Accessor<TerminalStatus>;
  attach: (container: HTMLElement) => void;
  detach: () => void;
  fit: () => void;
  focus: () => void;
  setTheme: (theme: ITheme) => void;
  restart: () => void;
  dispose: () => void;
};

const css = (name: string): string => getComputedStyle(document.documentElement).getPropertyValue(name).trim();

export function terminalTheme(): ITheme {
  return {
    background: css("--colors-canvas"),
    foreground: css("--colors-text"),
    cursor: css("--colors-accent"),
    cursorAccent: css("--colors-canvas"),
    selectionBackground: css("--colors-selection"),
  };
}

export function createXtermSession(path: string): TerminalSession {
  const host = document.createElement("div");
  host.className = "terminal-host";
  const [status, setStatus] = createSignal<TerminalStatus>({ kind: "starting" });
  let term: Terminal | undefined;
  let fitter: FitAddon | undefined;
  let id: string | undefined;
  let generation = 0;
  let started = false;

  const fail = (failure: unknown) => setStatus({ kind: "failed", message: failureNotice(failure) });

  function ensure(): Terminal {
    if (term !== undefined) return term;
    const created = new Terminal({
      cursorBlink: true,
      fontFamily: css("--typography-code-font-family") || "ui-monospace, Menlo, monospace",
      fontSize: 13,
      macOptionIsMeta: true,
      scrollback: 10_000,
      theme: terminalTheme(),
    });
    fitter = new FitAddon();
    created.loadAddon(fitter);
    created.open(host);
    created.onData((data) => {
      if (id !== undefined) client.terminalWrite(id, data).catch(fail);
    });
    created.onResize(({ cols, rows }) => {
      if (id !== undefined) client.terminalResize(id, cols, rows).catch(fail);
    });
    term = created;
    return created;
  }

  async function start(): Promise<void> {
    const shell = ensure();
    const mine = (generation += 1);
    id = undefined;
    setStatus({ kind: "starting" });
    try {
      const startedId = await client.terminalStart(
        path,
        Math.max(shell.cols, 1),
        Math.max(shell.rows, 1),
        (bytes) => {
          if (mine === generation) shell.write(bytes);
        },
        (exit) => {
          if (mine !== generation) return;
          id = undefined;
          shell.write(exitLine(exit.code));
          setStatus({ kind: "exited", code: exit.code });
        },
      );
      if (mine !== generation) {
        await client.terminalStop(startedId);
        return;
      }
      if (status().kind === "starting") {
        id = startedId;
        setStatus({ kind: "running" });
      }
    } catch (failure) {
      if (mine === generation) fail(failure);
    }
  }

  function stop(): void {
    generation += 1;
    const running = id;
    id = undefined;
    if (running !== undefined) void client.terminalStop(running).catch(fail);
  }

  function fit(): void {
    if (term === undefined || host.isConnected === false || host.clientWidth === 0) return;
    fitter?.fit();
  }

  return {
    status,
    attach(container) {
      container.appendChild(host);
      ensure();
      fit();
      if (!started) {
        started = true;
        void start();
      }
    },
    detach() {
      host.remove();
    },
    fit,
    focus: () => term?.focus(),
    setTheme(theme) {
      if (term !== undefined) term.options.theme = theme;
    },
    restart() {
      stop();
      term?.reset();
      void start();
    },
    dispose() {
      stop();
      term?.dispose();
      term = undefined;
      host.remove();
    },
  };
}
