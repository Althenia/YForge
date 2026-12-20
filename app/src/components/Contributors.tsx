import { createMemo, createSignal, For, Show } from "solid-js";
import { PAGE_SIZE } from "../graph/graphStore";
import { formatAbsolute } from "../format";
import type { GraphRow } from "../ipc/bindings/GraphRow";
import type { GraphVisibility } from "../ipc/bindings/GraphVisibility";
import { client } from "../ipc/client";
import { failureNotice } from "../state/errorNotice";
import { useQuery } from "../state/query";
import { repoKeys } from "../state/queryKeys";
import { visibilityKey } from "../state/repoUiPrefs";
import type { RepoSession } from "../state/repoSession";
import { AuthorBadge } from "./AuthorBadge";
import { Icon } from "./Icon";
import { Select } from "./Select";

function dayOf(row: GraphRow) {
  if (row.time === null) return "";
  const date = new Date(row.time * 1000);
  return Number.isFinite(date.getTime()) ? date.toISOString().slice(0, 10) : "";
}

function contributors(rows: GraphRow[]) {
  const people = new Map<string, { email: string; names: Set<string>; commits: GraphRow[] }>();
  for (const row of rows) {
    if (row.author === null || row.sha === null || row.kind === "stash") continue;
    const { name, email } = row.author;
    const key = email.trim() || `\0${row.sha}`;
    const person = people.get(key) ?? { email, names: new Set<string>(), commits: [] as GraphRow[] };
    person.names.add(name);
    person.commits.push(row);
    people.set(key, person);
  }
  return [...people.values()].sort((a, b) => b.commits.length - a.commits.length);
}

export function Contributors(props: { session: RepoSession; visibility: GraphVisibility; onClose: () => void; onSelect: (sha: string) => void }) {
  const [offset, setOffset] = createSignal(0);
  const [filter, setFilter] = createSignal("");
  const [day, setDay] = createSignal("");
  const page = useQuery(() => {
    const visibility = props.visibility;
    const start = offset();
    return {
      queryKey: repoKeys.read(props.session.path, "contributors", visibilityKey(visibility), String(start)),
      queryFn: () => client.repoGraph(props.session.path, start, PAGE_SIZE, visibility),
      gcTime: 0,
    };
  });
  const rows = createMemo(() => (page.data?.rows ?? []).filter((row) => row.kind === "commit" || row.kind === "merge"));
  const days = createMemo(() => [...new Set(rows().map(dayOf).filter(Boolean))].sort().reverse());
  const visible = createMemo(() => {
    const needle = filter().trim().toLowerCase();
    return contributors(rows().filter((row) => {
      if (day() && dayOf(row) !== day()) return false;
      return !needle || `${row.author?.name} <${row.author?.email}>`.toLowerCase().includes(needle);
    }));
  });
  const move = (delta: number) => {
    setDay("");
    setOffset((start) => Math.max(0, start + delta));
  };
  const end = () => offset() + (page.data?.rows.length ?? 0);
  return (
    <section class="panel rpanel contributors" aria-label="Contributors" aria-busy={page.isFetching}>
      <div class="rhead">
        <Icon name="identity" /> Contributors
        <span class="spacer" />
        <button class="icon-btn" type="button" aria-label="Close contributors" onClick={props.onClose}><Icon name="close" /></button>
      </div>
      <div class="rbody">
        <label class="input"><Icon name="search" /><input type="search" aria-label="Filter signatures" placeholder="Filter by name or email" value={filter()} onInput={(e) => setFilter(e.currentTarget.value)} /></label>
        <Select label="Commit day (UTC)" value={day()} onChange={setDay} options={[
          { label: "All days (UTC)", value: "" },
          ...days().map((value) => ({ value, label: value })),
        ]} />
        <Show when={page.isPending}><p role="status">Reading commit authors…</p></Show>
        <Show when={page.error}>{(error) => <p role="alert">{failureNotice(error())} <button class="btn" onClick={() => void page.refetch()}>Retry</button></p>}</Show>
        <Show when={page.data}>{(data) => <>
          <p class="dim" role="status">{visible().length} {visible().length === 1 ? "contributor" : "contributors"} · {data().total ? `History rows ${Math.min(offset() + 1, end())}–${end()} of ${data().total}` : "No history"}</p>
          <p class="dim">Commit authors only. Names are linked by matching Git email, not by display name.</p>
          <Show when={offset() > 0 || end() < data().total}>
            <button type="button" class="btn sm" disabled={!offset()} onClick={() => move(-PAGE_SIZE)}>Previous</button>
            <button type="button" class="btn sm" disabled={end() >= data().total} onClick={() => move(PAGE_SIZE)}>Next</button>
          </Show>
          <For each={visible()} fallback={<p>No matching signatures in this range.</p>}>{(person) => {
            const [open, setOpen] = createSignal(false);
            const name = [...person.names].join(" · ");
            return <div class="contributor">
              <button type="button" class="contributor-toggle" aria-expanded={open()} onClick={() => setOpen(!open())}>
                <AuthorBadge name={name} email={person.email} />
                <span>{name}<small>{person.email || "No Git email"}</small></span>
                <span class="count">{person.commits.length}</span><Icon name="chevron" />
              </button>
              <Show when={open()}>
                <For each={person.commits}>{(row) => <button class="contributor-commit" type="button" onClick={() => row.sha && props.onSelect(row.sha)}>
                  <code>{row.sha?.slice(0, 8)}</code><span>{row.summary}</span><small>{row.author?.name} · {row.time === null ? "" : formatAbsolute(row.time)}</small>
                </button>}</For>
              </Show>
            </div>;
          }}</For>
        </>}</Show>
      </div>
    </section>
  );
}
