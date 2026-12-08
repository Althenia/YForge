import { createSignal } from "solid-js";
import { closedLayout, placed, toggled, type TerminalLayout, type TerminalPlacement } from "./terminalModel";
import { createXtermSession, type TerminalSession } from "./terminalSession";

export type Terminals = ReturnType<typeof createTerminals>;

export function createTerminals(createSession: (path: string) => TerminalSession = createXtermSession) {
  const [layouts, setLayouts] = createSignal<Record<string, TerminalLayout>>({});
  const sessions = new Map<string, TerminalSession>();

  const layout = (path: string): TerminalLayout => layouts()[path] ?? closedLayout;
  const update = (path: string, change: (current: TerminalLayout) => TerminalLayout) => setLayouts((all) => ({ ...all, [path]: change(all[path] ?? closedLayout) }));

  function session(path: string): TerminalSession {
    const existing = sessions.get(path);
    if (existing !== undefined) return existing;
    const created = createSession(path);
    sessions.set(path, created);
    return created;
  }

  function close(path: string): void {
    sessions.get(path)?.dispose();
    sessions.delete(path);
    setLayouts((all) => {
      const { [path]: _closed, ...rest } = all;
      return rest;
    });
  }

  return {
    placement: (path: string): TerminalPlacement | undefined => layout(path).placement,
    height: (path: string): number => layout(path).height,
    setHeight: (path: string, height: number) => update(path, (current) => ({ ...current, height })),
    toggle: (path: string) => update(path, toggled),
    show: (path: string, placement: TerminalPlacement) => update(path, (current) => placed(current, placement)),
    hide: (path: string) => update(path, (current) => placed(current, undefined)),
    session,
    running: (path: string): boolean => sessions.has(path),
    close,
    prune(open: readonly string[]): void {
      const keep = new Set(open);
      for (const path of [...sessions.keys(), ...Object.keys(layouts())]) if (!keep.has(path)) close(path);
    },
  };
}
