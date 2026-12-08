import "@xterm/xterm/css/xterm.css";
import { createEffect, createSignal, on, onCleanup, onMount, Show } from "solid-js";
import { clampHeight, statusText, TERMINAL_HEIGHT, type TerminalPlacement } from "../state/terminalModel";
import { terminalTheme } from "../state/terminalSession";
import type { Terminals } from "../state/terminals";
import { SHORTCUTS } from "../state/shortcuts";
import { Icon } from "./Icon";
import { tip } from "./Tooltip";

export function TerminalPanel(props: { path: string; placement: TerminalPlacement; terminals: Terminals; theme: () => string }) {
  const terminals = props.terminals;
  const session = terminals.session(props.path);
  const [preview, setPreview] = createSignal<number | undefined>();
  const height = () => preview() ?? terminals.height(props.path);
  const available = () => window.innerHeight;
  let screen: HTMLDivElement | undefined;
  let drag: { y: number; height: number } | undefined;

  onMount(() => {
    if (screen === undefined) return;
    session.attach(screen);
    const observer = new ResizeObserver(() => session.fit());
    observer.observe(screen);
    queueMicrotask(() => session.focus());
    onCleanup(() => {
      observer.disconnect();
      session.detach();
    });
  });

  createEffect(
    on(
      props.theme,
      () => requestAnimationFrame(() => session.setTheme(terminalTheme())),
      { defer: true },
    ),
  );

  const commit = (next: number) => terminals.setHeight(props.path, clampHeight(next, available()));
  const other: TerminalPlacement = props.placement === "bottom" ? "view" : "bottom";
  const moveLabel = props.placement === "bottom" ? "Open terminal as a full view" : "Dock terminal at the bottom";
  const moveShortcut = props.placement === "bottom" ? SHORTCUTS.terminalView : SHORTCUTS.toggleTerminal;

  return (
    <section
      class="panel terminal-panel"
      classList={{ bottom: props.placement === "bottom", view: props.placement === "view" }}
      style={props.placement === "bottom" ? { height: `${height()}px` } : undefined}
      aria-label="Terminal"
    >
      <Show when={props.placement === "bottom"}>
        <span
          class="terminal-resize"
          role="separator"
          aria-orientation="horizontal"
          aria-label="Resize terminal"
          aria-valuenow={height()}
          aria-valuemin={TERMINAL_HEIGHT.min}
          tabindex="0"
          onPointerDown={(event) => {
            event.preventDefault();
            event.currentTarget.setPointerCapture?.(event.pointerId);
            drag = { y: event.clientY, height: height() };
          }}
          onPointerMove={(event) => {
            if (drag !== undefined) setPreview(clampHeight(drag.height + drag.y - event.clientY, available()));
          }}
          onPointerUp={() => {
            const next = preview();
            drag = undefined;
            setPreview(undefined);
            if (next !== undefined) commit(next);
          }}
          onPointerCancel={() => {
            drag = undefined;
            setPreview(undefined);
          }}
          onDblClick={() => commit(TERMINAL_HEIGHT.initial)}
          onKeyDown={(event) => {
            const step = event.key === "ArrowUp" ? 1 : event.key === "ArrowDown" ? -1 : undefined;
            if (step !== undefined) {
              event.preventDefault();
              commit(height() + step * TERMINAL_HEIGHT.step);
            } else if (event.key === "Home") {
              event.preventDefault();
              commit(TERMINAL_HEIGHT.initial);
            }
          }}
        />
      </Show>
      <div class="rhead terminal-head">
        <Icon name="terminal" />
        <span>Terminal</span>
        <span class="mono dim terminal-path" title={props.path}>{props.path}</span>
        <span class="spacer" />
        <span class="terminal-status" role="status" classList={{ error: session.status().kind === "failed" }}>
          {statusText(session.status())}
        </span>
        <Show when={session.status().kind === "exited" || session.status().kind === "failed"}>
          <button type="button" class="btn sm" onClick={() => session.restart()}>
            Restart shell
          </button>
        </Show>
        <button type="button" class="icon-btn" {...tip(moveLabel, moveShortcut)} onClick={() => terminals.show(props.path, other)}>
          <Icon name={props.placement === "bottom" ? "open" : "minus"} />
        </button>
        <button type="button" class="icon-btn" {...tip("Hide terminal; the shell keeps running", SHORTCUTS.toggleTerminal, "Hide terminal")} onClick={() => terminals.hide(props.path)}>
          <Icon name="chevron" />
        </button>
        <button type="button" class="icon-btn" {...tip("Close terminal and end the shell", undefined, "Close terminal")} onClick={() => terminals.close(props.path)}>
          <Icon name="close" />
        </button>
      </div>
      <div class="terminal-screen" ref={screen} />
    </section>
  );
}
