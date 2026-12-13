import { createSignal, createUniqueId, For, onCleanup, onMount, Show } from "solid-js";
import type { ConfirmCopy } from "../state/confirmCopy";
import { Icon } from "./Icon";

const MAX_NAMES = 8;

const moreCount = (total: number) => (total - MAX_NAMES).toLocaleString("en-US");

export function ConfirmDialog(props: { copy: ConfirmCopy; onConfirm: (option: boolean) => void; onSecondary?: () => void; onCancel: () => void }) {
  const titleId = createUniqueId();
  const bodyId = createUniqueId();
  let dialog: HTMLDivElement | undefined;
  let cancel: HTMLButtonElement | undefined;
  let confirmButton: HTMLButtonElement | undefined;
  const opener = document.activeElement;
  const shownNames = () => props.copy.showAllNames ? props.copy.names : props.copy.names.slice(0, MAX_NAMES);
  const scrollNames = () => props.copy.showAllNames === true && props.copy.names.length > MAX_NAMES;
  const unavailable = props.copy.option?.disabledReason !== undefined;
  const [option, setOption] = createSignal(!unavailable && props.copy.option?.checked === true);
  const safeDefaultConfirm = () => props.copy.defaultFocus === "confirm" && props.copy.neutral === true;

  onMount(() => (safeDefaultConfirm() ? confirmButton : cancel)?.focus());
  onCleanup(() => {
    if (opener instanceof HTMLElement) opener.focus();
  });

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      props.onCancel();
    } else if (event.key === "Tab") {
      event.preventDefault();
      const stops = Array.from(dialog?.querySelectorAll<HTMLElement>("input:not(:disabled), button:not(:disabled), .dialog-names[tabindex]") ?? []);
      if (stops.length === 0) return;
      const current = stops.indexOf(document.activeElement as HTMLElement);
      const next = current < 0 ? (event.shiftKey ? stops.length - 1 : 0) : (current + (event.shiftKey ? -1 : 1) + stops.length) % stops.length;
      stops[next]?.focus();
    }
  };

  return (
    <div class="scrim" onPointerDown={(event) => event.target === event.currentTarget && props.onCancel()}>
      <div class="dialog confirm-dialog" classList={{ neutral: props.copy.neutral === true }} ref={dialog} role="alertdialog" aria-modal="true" aria-labelledby={titleId} aria-describedby={bodyId} onKeyDown={onKeyDown}>
        <h3 id={titleId}>
          {props.copy.warning && <Icon name="warning" />}
          <span class="dialog-title-text">{props.copy.title}</span>
        </h3>
        <div id={bodyId} class="dialog-body">
          {props.copy.lead !== undefined && <p>{props.copy.lead}</p>}
          <Show when={props.copy.details !== undefined && props.copy.details.length > 0}>
            <dl class="dialog-details">
              <For each={props.copy.details}>
                {(detail) => (
                  <div class="dialog-detail" classList={{ attention: detail.tone === "attention", danger: detail.tone === "danger" }}>
                    <dt>{detail.label}</dt>
                    <dd>
                      <Show when={detail.mono} fallback={<span>{detail.value}</span>}>
                        <code class="dialog-code">{detail.value}</code>
                      </Show>
                    </dd>
                  </div>
                )}
              </For>
            </dl>
          </Show>
          {props.copy.namesHeading !== undefined && <p class="dialog-heading">{props.copy.namesHeading}</p>}
          {props.copy.names.length > 0 && (
            <ul class="dialog-names" classList={{ scrollable: scrollNames() }} tabIndex={scrollNames() ? 0 : undefined}>
              <For each={shownNames()}>{(name) => <li class="ref">{name}</li>}</For>
              {!props.copy.showAllNames && (props.copy.total ?? props.copy.names.length) > MAX_NAMES && <li>and {moreCount(props.copy.total ?? props.copy.names.length)} more</li>}
            </ul>
          )}
          {props.copy.also !== undefined && (
            <>
              <p class="dialog-heading">{props.copy.also.heading}</p>
              <ul class="dialog-names">
                <For each={props.copy.also.names.slice(0, MAX_NAMES)}>{(name) => <li class="ref">{name}</li>}</For>
                {(props.copy.also.total ?? props.copy.also.names.length) > MAX_NAMES && <li>and {moreCount(props.copy.also.total ?? props.copy.also.names.length)} more</li>}
              </ul>
            </>
          )}
          <For each={props.copy.consequences}>{(line) => <p>{line}</p>}</For>
          <Show when={props.copy.option}>
            {(choice) => (
              <div class="dialog-option">
                <label class="check">
                  <input type="checkbox" checked={option()} disabled={unavailable} onChange={(event) => setOption(event.currentTarget.checked)} />
                  <span class="dialog-option-label">{choice().label}</span>
                </label>
                <p class="dialog-option-detail">{choice().disabledReason ?? (option() ? choice().detail.on : choice().detail.off)}</p>
              </div>
            )}
          </Show>
        </div>
        <div class="foot">
          <button type="button" class="btn" ref={cancel} onClick={props.onCancel}>
            Cancel
          </button>
          <Show when={props.copy.secondaryAction !== undefined && props.onSecondary !== undefined}>
            <button
              type="button"
              class="btn"
              classList={{ danger: props.copy.secondaryAction?.tone === "danger" }}
              onClick={() => props.onSecondary?.()}
            >
              {props.copy.secondaryAction?.label}
            </button>
          </Show>
          <button
            type="button"
            class="btn"
            ref={confirmButton}
            classList={{ danger: props.copy.neutral !== true, primary: props.copy.neutral === true }}
            onClick={() => props.onConfirm(option())}
          >
            {props.copy.confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
