import { createEffect, createSignal, Index, Match, on, Show, Switch } from "solid-js";
import yforgeMarkUrl from "../../../brand/yforge-app-icon-small.svg";
import { basename } from "../format";
import { useApp } from "../state/app";
import { beginPointerDrag } from "../state/pointerDrag";
import type { Anchor } from "../state/repoActions";
import { SHORTCUTS } from "../state/shortcuts";
import { tabDragHit } from "../state/tabDrag";
import { repoName, tabLabel, type SegmentCluster, type SegmentTab, type Tab, type TabDragHit, type TabDragSource, type TabSegment, type UserGroup } from "../state/tabs";
import { Icon } from "./Icon";
import { anchorBelow, laneOf, opensMenu, tabCountText, TabGroupLayer, type TabGroupOverlay } from "./TabGroupLayer";
import { tip } from "./Tooltip";

export type TabBarProps = {
  count?: number;
  onPalette?: () => void;
  onToggleSidebar?: () => void;
  sidebarOpen?: boolean;
  onToggleInspector?: () => void;
  inspectorOpen?: boolean;
  onToggleTerminal?: () => void;
  terminalOpen?: boolean;
  showPanelToggles?: boolean;
};

function YForgeMark() {
  return <img class="brand-mark" src={yforgeMarkUrl} alt="" width="28" height="28" aria-hidden="true" />;
}

function PanelIcon(props: { side: "left" | "right" }) {
  return (
    <svg class="icon" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <path d={props.side === "left" ? "M9 4v16" : "M15 4v16"} />
    </svg>
  );
}

type GroupSegment = Extract<TabSegment, { kind: "group" }>;

const groupSegment = (segment: TabSegment): GroupSegment | undefined => (segment.kind === "group" ? segment : undefined);

const clusterSegment = (segment: TabSegment): SegmentCluster | undefined => (segment.kind === "cluster" ? segment.cluster : undefined);

const marksEnd = (hit: TabDragHit | undefined, count: number): boolean => hit?.kind === "end" || (hit?.kind === "before" && hit.index >= count);

const marksTab = (hit: TabDragHit | undefined, index: number): boolean => hit?.kind === "before" && hit.index === index;

const marksChip = (hit: TabDragHit | undefined, index: number): boolean => hit?.kind === "group" && hit.index === index;

const repositoryPath = (tab: Tab): string | undefined => (tab.kind === "repo" ? tab.path : undefined);

function TabItem(props: {
  entry: SegmentTab;
  count: number | undefined;
  drop: () => TabDragHit | undefined;
  onMenu: (path: string, anchor: Anchor) => void;
  onAlias: (path: string, anchor: Anchor) => void;
  onDragStart: (event: PointerEvent, source: TabDragSource, label: string, element: Element) => void;
}) {
  const app = useApp();
  const settingsOpen = () => app.screen().kind === "settings";
  const active = () => props.entry.index === app.tabs().active && !settingsOpen() && !app.launchpadOpen();
  const path = () => repositoryPath(props.entry.tab);
  const aliased = () => {
    const repository = path();
    return repository !== undefined && app.aliasOf(repository) !== undefined;
  };
  const openMenu = (anchor: Anchor) => {
    const repository = path();
    if (repository !== undefined) props.onMenu(repository, anchor);
  };
  return (
    <span
      class="tab"
      data-tab-index={props.entry.index}
      classList={{ active: active(), linked: props.entry.linked, "drop-before": marksTab(props.drop(), props.entry.index) }}
      onContextMenu={(event) => {
        if (path() === undefined) return;
        event.preventDefault();
        openMenu({ left: event.clientX, top: event.clientY });
      }}
    >
      <button
        type="button"
        class="tab-main"
        role="tab"
        aria-selected={active()}
        aria-current={active() ? "page" : undefined}
        data-tip={path()}
        aria-description={aliased() ? basename(path() ?? "") : undefined}
        onPointerDown={(event) => {
          const repository = path();
          if (repository === undefined || event.button !== 0) return;
          props.onDragStart(event, { kind: "tab", path: repository }, tabLabel(props.entry.tab, app.aliases()), event.currentTarget);
        }}
        onClick={() => app.activate(props.entry.index)}
        onDblClick={(event) => {
          const repository = path();
          if (repository === undefined) return;
          event.preventDefault();
          props.onAlias(repository, anchorBelow(event.currentTarget));
        }}
        onKeyDown={(event) => {
          if (!opensMenu(event)) return;
          event.preventDefault();
          openMenu(anchorBelow(event.currentTarget));
        }}
      >
        <Show when={path() !== undefined} fallback={<Icon name="plus" />}>
          <Show when={props.entry.linked}>
            <Icon name="worktree" />
          </Show>
        </Show>
        <span class="tab-label">{tabLabel(props.entry.tab, app.aliases())}</span>
        <Show when={active() && path() !== undefined && props.count !== undefined}>
          <span class="tab-count">
            {props.count} {props.count === 1 ? "worktree" : "worktrees"}
          </span>
        </Show>
      </button>
      <button
        type="button"
        class="tab-close"
        {...tip("Close tab", active() ? "⌘W" : undefined, `Close ${tabLabel(props.entry.tab, app.aliases())}`)}
        onClick={() => app.closeTabAt(props.entry.index)}
      >
        <Icon name="close" />
      </button>
    </span>
  );
}

function ClusterView(props: {
  cluster: SegmentCluster;
  count: number | undefined;
  drop: () => TabDragHit | undefined;
  onMenu: (path: string, anchor: Anchor) => void;
  onAlias: (path: string, anchor: Anchor) => void;
  onDragStart: (event: PointerEvent, source: TabDragSource, label: string, element: Element) => void;
}) {
  const shown = () => props.cluster.tabs.filter((entry) => !entry.hidden);
  return (
    <Show when={shown().length > 0}>
      <span
        class="tab-group"
        classList={{ grouped: shown().length > 1 }}
        role={shown().length > 1 ? "group" : undefined}
        aria-label={shown().length > 1 ? `${basename(props.cluster.main)} and its worktrees` : undefined}
      >
        <Index each={shown()}>{(entry) => <TabItem entry={entry()} count={props.count} drop={props.drop} onMenu={props.onMenu} onAlias={props.onAlias} onDragStart={props.onDragStart} />}</Index>
      </span>
    </Show>
  );
}

function GroupChip(props: { index: number; group: UserGroup; drop: () => TabDragHit | undefined; onMenu: (anchor: Anchor) => void; onDragStart: (event: PointerEvent, source: TabDragSource, label: string, element: Element) => void }) {
  const app = useApp();
  const openName = () => {
    if (!props.group.collapsed) return undefined;
    const tab = app.tabs().tabs[app.tabs().active];
    if (tab?.kind !== "repo" || !props.group.tabs.includes(tab.path)) return undefined;
    return repoName(tab.path, app.aliases());
  };
  const count = () => tabCountText(props.group.tabs.length);
  return (
    <button
      type="button"
      class={`gchip lane-${laneOf(props.group.color)}`}
      classList={{ "drop-target": marksChip(props.drop(), props.index) }}
      data-group={props.index}
      data-drop="chip"
      aria-expanded={!props.group.collapsed}
      aria-current={openName() === undefined ? undefined : "true"}
      aria-label={openName() === undefined ? undefined : `${props.group.name}, ${count()}, open repository ${openName()}`}
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        props.onDragStart(event, { kind: "group", index: props.index }, props.group.name, event.currentTarget);
      }}
      onClick={() => app.toggleTabGroup(props.index)}
      onContextMenu={(event) => {
        event.preventDefault();
        props.onMenu({ left: event.clientX, top: event.clientY });
      }}
      onKeyDown={(event) => {
        if (!opensMenu(event)) return;
        event.preventDefault();
        props.onMenu(anchorBelow(event.currentTarget));
      }}
    >
      {props.group.name}
      <Show when={props.group.collapsed}>
        {" "}
        <span class="count">
          · {count()}
          <Show when={openName()}>{(name) => <> · {name()}</>}</Show>
        </span>
      </Show>
    </button>
  );
}

export function TabBar(props: TabBarProps) {
  const app = useApp();
  const [overlay, setOverlay] = createSignal<TabGroupOverlay | undefined>();
  const [drop, setDrop] = createSignal<TabDragHit | undefined>();
  const startDrag = (event: PointerEvent, source: TabDragSource, label: string, element: Element) => {
    beginPointerDrag(event, {
      source: element,
      ghost: () => label,
      hit: (x, y) => tabDragHit(document.elementFromPoint(x, y), x),
      mark: setDrop,
      drop: (hit) => app.applyTabDrag(source, hit),
    });
  };
  const settingsOpen = () => app.screen().kind === "settings";
  const tabMenu = (path: string, anchor: Anchor) => setOverlay({ kind: "tab-menu", path, anchor });
  const aliasTab = (path: string, anchor: Anchor) => setOverlay({ kind: "alias", path, anchor });
  const showPanels = () => props.showPanelToggles ?? (app.activePath() !== undefined && !settingsOpen() && !app.launchpadOpen());
  const sidebarOpen = () => props.sidebarOpen ?? !app.sidebarHidden();
  const inspectorOpen = () => props.inspectorOpen ?? !app.inspectorHidden();
  const terminalOpen = () => {
    if (props.terminalOpen !== undefined) return props.terminalOpen;
    const path = app.activePath();
    return path !== undefined && app.terminals.placement(path) !== undefined;
  };
  const toggleSidebar = () => {
    if (props.onToggleSidebar !== undefined) props.onToggleSidebar();
    else app.uiPrefs.update((prefs) => ({ ...prefs, sidebar_hidden: !prefs.sidebar_hidden }));
  };
  const toggleInspector = () => {
    if (props.onToggleInspector !== undefined) props.onToggleInspector();
    else app.uiPrefs.update((prefs) => ({ ...prefs, inspector_hidden: !prefs.inspector_hidden }));
  };
  const toggleTerminal = () => {
    if (props.onToggleTerminal !== undefined) {
      props.onToggleTerminal();
      return;
    }
    const path = app.activePath();
    if (path !== undefined) app.terminals.toggle(path);
  };
  const openPalette = () => {
    if (props.onPalette !== undefined) props.onPalette();
    else app.setPaletteOpen(true);
  };
  let scroller: HTMLDivElement | undefined;
  const returnFocus = (closed: TabGroupOverlay) => {
    if (document.activeElement !== null && document.activeElement !== document.body) return;
    const tabs = scroller?.parentElement;
    const origin =
      "group" in closed
        ? tabs?.querySelector<HTMLElement>(`.gchip[data-group="${closed.group}"]`)
        : "path" in closed
          ? [...(tabs?.querySelectorAll<HTMLElement>('[role="tab"]') ?? [])].find((tab) => tab.getAttribute("title") === closed.path)
          : undefined;
    (origin ?? tabs?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]') ?? tabs?.querySelector<HTMLElement>('button.gchip[aria-current="true"]') ?? tabs?.querySelector<HTMLElement>('[role="tab"]'))?.focus();
  };
  const launchpadTip = () => {
    const profile = app.activeProfile();
    return profile === undefined ? "Launchpad" : `Launchpad · profile ${profile.name}`;
  };
  createEffect(
    on(overlay, (current, previous) => {
      if (current === undefined && previous !== undefined) queueMicrotask(() => returnFocus(previous));
    }),
  );
  createEffect(
    on(
      () => [app.tabs().active, settingsOpen(), app.launchpadOpen(), app.tabSegments(), app.aliases(), props.count] as const,
      () => (scroller?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')?.closest(".tab") ?? scroller?.querySelector<HTMLElement>('button.gchip[aria-current="true"]'))?.scrollIntoView?.({ inline: "nearest", block: "nearest" }),
    ),
  );
  return (
    <>
      <div class="bar tabbar" role="tablist" aria-label="Repositories">
        <button
          type="button"
          class="brand-btn"
          classList={{ on: app.launchpadOpen() }}
          {...tip(launchpadTip(), undefined, "Launchpad")}
          aria-current={app.launchpadOpen() ? "page" : undefined}
          onClick={() => (app.launchpadOpen() ? app.closeSettings() : app.openLaunchpad())}
        >
          <YForgeMark />
          <strong>YForge</strong>
        </button>
        <span class="bar-div" aria-hidden="true" />
        <Show when={showPanels()}>
          <button
            type="button"
            class="icon-btn"
            classList={{ on: sidebarOpen() }}
            {...tip("Toggle sidebar", SHORTCUTS.toggleSidebar)}
            aria-pressed={sidebarOpen()}
            onClick={toggleSidebar}
          >
            <PanelIcon side="left" />
          </button>
        </Show>
        <div
          class="tab-scroll"
          classList={{ "drop-end": marksEnd(drop(), app.tabs().tabs.length) }}
          ref={scroller}
          onWheel={(event) => {
            if (Math.abs(event.deltaY) > Math.abs(event.deltaX)) event.currentTarget.scrollLeft += event.deltaY;
          }}
        >
          <Index each={app.tabSegments()}>
            {(segment) => (
              <Switch>
                <Match when={groupSegment(segment())}>
                  {(grouped) => (
                    <span class="tgroup" role="group" aria-label={`${grouped().group.name} tab group`}>
                      <GroupChip index={grouped().index} group={grouped().group} drop={drop} onMenu={(anchor) => setOverlay({ kind: "chip-menu", group: grouped().index, anchor })} onDragStart={startDrag} />
                      <Index each={grouped().clusters}>{(cluster) => <ClusterView cluster={cluster()} count={props.count} drop={drop} onMenu={tabMenu} onAlias={aliasTab} onDragStart={startDrag} />}</Index>
                    </span>
                  )}
                </Match>
                <Match when={clusterSegment(segment())}>{(cluster) => <ClusterView cluster={cluster()} count={props.count} drop={drop} onMenu={tabMenu} onAlias={aliasTab} onDragStart={startDrag} />}</Match>
              </Switch>
            )}
          </Index>
        </div>
        <button type="button" class="icon-btn" {...tip("New tab", SHORTCUTS.newTab)} onClick={app.openLauncher}>
          <Icon name="plus" />
        </button>
        <button
          type="button"
          class="cmd tabbar-search"
          aria-label="Open the command palette"
          onClick={openPalette}
        >
          <Icon name="search" />
          <span class="cmd-text">Search or run a command</span>
          <span class="kbd">{SHORTCUTS.palette}</span>
        </button>
        <span class="spacer" />
        <div class="tabbar-trailing">
          <Show when={app.activePath() !== undefined || props.onToggleTerminal !== undefined}>
            <button
              type="button"
              class="icon-btn"
              classList={{ on: terminalOpen() }}
              {...tip("Terminal", SHORTCUTS.toggleTerminal)}
              aria-pressed={terminalOpen()}
              onClick={toggleTerminal}
            >
              <Icon name="terminal" />
            </button>
          </Show>
          <button
            type="button"
            class="icon-btn"
            classList={{ on: app.drawerOpen() }}
            {...tip("Activity", SHORTCUTS.activity)}
            aria-expanded={app.drawerOpen()}
            aria-controls="activity-drawer"
            onClick={app.toggleDrawer}
          >
            <Icon name="activity" />
          </button>
          <button
            type="button"
            class="icon-btn"
            {...tip("Toggle theme")}
            onClick={() => void app.saveSettings({ ...app.settings(), theme: document.documentElement.dataset.theme === "dark" ? "light" : "dark" }).then((problem) => problem === undefined || app.setNotice(problem))}
          >
            <Icon name="theme" />
          </button>
          <button
            type="button"
            class="icon-btn"
            classList={{ on: settingsOpen() }}
            {...tip("Settings", SHORTCUTS.settings)}
            aria-current={settingsOpen() ? "page" : undefined}
            onClick={() => (settingsOpen() ? app.closeSettings() : app.openSettings("general"))}
          >
            <Icon name="settings" />
          </button>
          <Show when={showPanels()}>
            <span class="bar-div" aria-hidden="true" />
            <button
              type="button"
              class="icon-btn"
              classList={{ on: inspectorOpen() }}
              {...tip("Toggle inspector", SHORTCUTS.toggleInspector)}
              aria-pressed={inspectorOpen()}
              onClick={toggleInspector}
            >
              <PanelIcon side="right" />
            </button>
          </Show>
        </div>
      </div>
      <Show when={app.tabGroupSaveFailure()}>
        {(message) => (
          <div class="tab-alert" role="alert">
            <strong>The tab groups could not be saved</strong>
            <p>{message()}</p>
            <p>Your tabs and groups stay as they are now; after a restart they return to the last saved state.</p>
            <div class="acts">
              <button type="button" class="btn sm" onClick={() => app.retryTabGroupSave()}>
                Try again
              </button>
            </div>
          </div>
        )}
      </Show>
      <TabGroupLayer overlay={overlay()} onClose={() => setOverlay(undefined)} onOpen={setOverlay} />
    </>
  );
}
