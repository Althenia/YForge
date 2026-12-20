import { createSignal, onCleanup, onMount, type JSX } from "solid-js";
import type { Anchor } from "../state/repoActions";

const MARGIN = 8;

export function Popover(props: { anchor: Anchor; label: string; onClose: () => void; children: JSX.Element }) {
  const [position, setPosition] = createSignal(props.anchor);
  const opener = document.activeElement;
  let element: HTMLDivElement | undefined;

  onMount(() => {
    if (element === undefined) return;
    const rect = element.getBoundingClientRect();
    setPosition({
      left: Math.max(MARGIN, Math.min(props.anchor.left, window.innerWidth - rect.width - MARGIN)),
      top: Math.max(MARGIN, Math.min(props.anchor.top, window.innerHeight - rect.height - MARGIN)),
    });
    if (!element.contains(document.activeElement)) {
      const target =
        element.querySelector<HTMLElement>("input:not(:disabled), select:not(:disabled), [data-autofocus]") ??
        element.querySelector<HTMLElement>('button:not(:disabled):not([aria-disabled="true"]):not(.danger)') ??
        element;
      target.focus();
    }
    const dismiss = (event: PointerEvent) => {
      if (event.target instanceof Node && !element?.contains(event.target)) props.onClose();
    };
    document.addEventListener("pointerdown", dismiss, true);
    onCleanup(() => {
      document.removeEventListener("pointerdown", dismiss, true);
      if (opener instanceof HTMLElement && opener.isConnected && (element?.contains(document.activeElement) || document.activeElement === document.body || document.activeElement === null)) opener.focus();
    });
  });

  return (
    <div
      class="popover"
      role="dialog"
      aria-label={props.label}
      tabindex="-1"
      ref={element}
      style={{ left: `${position().left}px`, top: `${position().top}px` }}
      onContextMenu={(event) => event.preventDefault()}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          props.onClose();
        }
      }}
    >
      {props.children}
    </div>
  );
}
