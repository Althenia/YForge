import { createUniqueId, onCleanup, onMount, type JSX } from "solid-js";
import { Icon } from "./Icon";
import { tip } from "./Tooltip";

const SAFE_FOCUS =
  'input:not(:disabled), textarea:not(:disabled), select:not(:disabled), [data-autofocus], button:not(:disabled):not([aria-disabled="true"]):not(.danger):not(.dialog-close)';

export function DialogFrame(props: { title: string; children: JSX.Element; onEscape: () => void; ref?: (dialog: HTMLDivElement) => void }) {
  const titleId = createUniqueId();
  const opener = document.activeElement;
  let dialog: HTMLDivElement | undefined;

  onMount(() => {
    if (dialog !== undefined && !dialog.contains(document.activeElement)) {
      const target =
        dialog.querySelector<HTMLElement>(SAFE_FOCUS) ??
        dialog.querySelector<HTMLElement>('button:not(:disabled):not([aria-disabled="true"]):not(.danger)') ??
        dialog;
      target.focus();
    }
    onCleanup(() => {
      if (opener instanceof HTMLElement && opener.isConnected && (dialog?.contains(document.activeElement) || document.activeElement === document.body || document.activeElement === null)) {
        opener.focus();
      }
    });
  });

  return (
    <div
      class="scrim"
      onPointerDown={(event) => event.target === event.currentTarget && props.onEscape()}
      onContextMenu={(event) => event.preventDefault()}
    >
      <div
        ref={(element) => {
          dialog = element;
          props.ref?.(element);
        }}
        class="dialog entry-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabindex="-1"
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            props.onEscape();
          }
        }}
      >
        <div class="dialog-head">
          <h3 id={titleId} class="dialog-title-text">
            {props.title}
          </h3>
          <button type="button" class="icon-btn dense dialog-close" {...tip("Close", "Esc")} onClick={props.onEscape}>
            <Icon name="close" size={16} />
          </button>
        </div>
        {props.children}
      </div>
    </div>
  );
}
