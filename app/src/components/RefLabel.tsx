import { Show, type JSX } from "solid-js";
import { beginLabelDrag, beginTagDrag, labelAt, registerLabel, type CommitHit } from "../graph/labelDrag";
import { refTarget, type LabelGroup } from "../graph/refLabels";
import type { RefTarget } from "../state/refMenu";
import type { RepoActions } from "../state/repoActions";
import { Icon } from "./Icon";
import { anchorBelow } from "./TabGroupLayer";

export function RefLabel(props: { group: LabelGroup; sha: string | null; actions: RepoActions; onHighlight?: (sha: string | undefined) => void; onDone?: () => void; tagDropAt: (x: number, y: number) => CommitHit | undefined; note?: string; children?: JSX.Element }) {
  const target = (): RefTarget | undefined => (props.sha === null ? undefined : refTarget(props.group, props.sha));
  return (
    <span
      class="label"
      classList={{ active: props.group.head, tag: props.group.tag }}
      title={props.note === undefined ? props.group.title : `${props.group.title} · ${props.note}`}
      data-ref-label
      data-ref-draggable={target() !== undefined && (!props.group.tag || props.group.tagOid !== undefined) ? "" : undefined}
      ref={(element) => registerLabel(element, target)}
      onPointerEnter={() => props.onHighlight?.(props.group.tag || props.sha === null ? undefined : props.sha)}
      onPointerLeave={() => props.onHighlight?.(undefined)}
      onPointerDown={(event) => {
        const current = target();
        if (current === undefined) return;
        if (current.kind !== "tag") {
          beginLabelDrag(event, current, labelAt, (dragged, dropped, at) => void props.actions.openDropMenu(dragged, dropped, at), props.group.title);
          return;
        }
        const oid = props.group.tagOid;
        if (oid === undefined) return;
        beginTagDrag(event, current.name, current.startPoint, props.tagDropAt, (to) => {
          props.onDone?.();
          props.actions.moveTag(current.name, oid, current.startPoint, to);
        });
      }}
      onContextMenu={(event) => {
        const current = target();
        if (current === undefined) return;
        event.preventDefault();
        event.stopPropagation();
        props.actions.openRefMenu(current, { left: event.clientX, top: event.clientY });
      }}
      onDblClick={(event) => {
        const current = target();
        if (current === undefined) return;
        event.stopPropagation();
        props.actions.activateRef(current, anchorBelow(event.currentTarget));
        props.onDone?.();
      }}
    >
      <Show when={props.group.head}>
        <Icon name="check" size={14} />
      </Show>
      <span class="name">{props.group.name}</span>
      {props.children}
      <Show when={props.group.local}>
        <Icon name="local" size={14} />
      </Show>
      <Show when={props.group.remote}>
        <Icon name="remote" size={14} />
      </Show>
      <Show when={props.group.tag}>
        <Icon name="tag" size={14} />
      </Show>
    </span>
  );
}
