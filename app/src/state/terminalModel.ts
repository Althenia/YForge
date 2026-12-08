export type TerminalPlacement = "bottom" | "view";

export type TerminalStatus = { kind: "starting" } | { kind: "running" } | { kind: "exited"; code: number | null } | { kind: "failed"; message: string };

export type TerminalLayout = { placement: TerminalPlacement | undefined; height: number };

export const TERMINAL_HEIGHT = { initial: 280, min: 120, step: 16, reserve: 200 } as const;

export const closedLayout: TerminalLayout = { placement: undefined, height: TERMINAL_HEIGHT.initial };

export const toggled = (layout: TerminalLayout): TerminalLayout => ({ ...layout, placement: layout.placement === undefined ? "bottom" : undefined });

export const placed = (layout: TerminalLayout, placement: TerminalPlacement | undefined): TerminalLayout => ({ ...layout, placement });

export function clampHeight(height: number, available: number): number {
  const max = Math.max(TERMINAL_HEIGHT.min, available - TERMINAL_HEIGHT.reserve);
  return Math.round(Math.min(Math.max(height, TERMINAL_HEIGHT.min), max));
}

export function statusText(status: TerminalStatus): string {
  switch (status.kind) {
    case "starting":
      return "Starting shell…";
    case "running":
      return "Running";
    case "exited":
      return status.code === null ? "Shell exited" : `Shell exited with code ${status.code}`;
    case "failed":
      return `Could not start the shell: ${status.message}`;
  }
}

export const exitLine = (code: number | null): string => `\r\n[${code === null ? "Shell exited" : `Shell exited with code ${code}`}. Restart to start a new shell.]\r\n`;
