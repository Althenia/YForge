import { Show } from "solid-js";
import type { AppInfo } from "../ipc/bindings/AppInfo";
import { useApp } from "../state/app";
import { entriesFor } from "../state/activityModel";
import { Icon } from "./Icon";
import { tip } from "./Tooltip";

function KeyboardIcon() {
  return (
    <svg class="icon" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="2.5" y="5.5" width="19" height="13" rx="2" />
      <path d="M6.5 9.5h.01M10 9.5h.01M13.5 9.5h.01M17 9.5h.01M6.5 13h.01M17 13h.01M9.5 15h5" />
    </svg>
  );
}

export function ActivityBar(props: { info: AppInfo; root: string; onOpenShortcuts?: () => void }) {
  const app = useApp();
  const latest = () => entriesFor(app.activity(), props.root).at(-1);
  return (
    <div class="bar activity">
      <span class="chip activity-version">
        YForge {props.info.app_version} · git <code>{props.info.git_version}</code>
      </span>
      <button type="button" class="chip activity-toggle" aria-expanded={app.drawerOpen()} aria-controls="activity-drawer" data-tip="Toggle the Activity drawer (⌘⇧Y)" onClick={app.toggleDrawer}>
        <Icon name="activity" />
        Activity
        <Show when={latest()}>{(entry) => <span class="activity-latest">· {entry().summary}</span>}</Show>
      </button>
      <span class="spacer" />
      <span class="path-line" data-tip={props.root}>
        <bdi dir="ltr">{props.root}</bdi>
      </span>
      <Show when={props.onOpenShortcuts}>
        {(open) => (
          <button type="button" class="icon-btn dense shortcuts-btn" {...tip("Keyboard shortcuts")} onClick={open()}>
            <KeyboardIcon />
          </button>
        )}
      </Show>
    </div>
  );
}
