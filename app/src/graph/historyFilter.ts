import type { Author } from "../ipc/bindings/Author";
import type { GraphRow } from "../ipc/bindings/GraphRow";
import type { PlacedEdge } from "./laneArt";

export type HistoryFilterMode = "all" | "highlights" | "merges" | "releases";

export const HISTORY_FILTER_CHOICES: ReadonlyArray<{ mode: HistoryFilterMode; label: string; note: string }> = [
  { mode: "all", label: "All commits", note: "full repository history" },
  { mode: "highlights", label: "Highlights", note: "HEAD, branches, tags, merges, and folded ancestry" },
  { mode: "merges", label: "Merges", note: "merge commits" },
  { mode: "releases", label: "Releases", note: "tagged or release commits" },
];

export type AuthorSignatureFilter = {
  name: string;
  email: string;
};

export type AuthorSignatureOption = AuthorSignatureFilter & {
  count: number;
};

export type FilteredGraph = {
  indices: number[];
  rows: Map<number, GraphRow>;
  edges: PlacedEdge[];
  foldedCount: number;
  scannedCount: number;
  hasMore: boolean;
  hasGap: boolean;
};

export type HistoryFilterOptions = {
  mode: HistoryFilterMode;
  headSha: string | null;
  author: AuthorSignatureFilter | null;
  scopeEnd?: number;
  total?: number;
};

export const authorSignatureKey = (author: Pick<Author, "name" | "email">): string => `${author.name} <${author.email}>`;

export const matchesAuthorSignature = (row: GraphRow, filter: AuthorSignatureFilter): boolean =>
  row.author !== null && row.author.name === filter.name && row.author.email === filter.email;

const isReleaseRow = (row: GraphRow): boolean =>
  row.refs.some((ref) => ref.kind === "tag") || /^chore\(release\)/i.test(row.summary);

const isHeadRow = (row: GraphRow, headSha: string | null): boolean =>
  (headSha !== null && row.sha === headSha) || row.refs.some((ref) => ref.is_head);

const isHighlightRow = (row: GraphRow, headSha: string | null): boolean =>
  row.kind === "changes" ||
  row.kind === "clean_changes" ||
  row.kind === "stash" ||
  row.kind === "merge" ||
  row.parents.length !== 1 ||
  row.refs.length > 0 ||
  isHeadRow(row, headSha);

const matchesMode = (row: GraphRow, mode: HistoryFilterMode, headSha: string | null): boolean => {
  if (mode === "all") return true;
  if (mode === "highlights") return isHighlightRow(row, headSha);
  if (mode === "merges") return row.kind === "merge" || row.parents.length > 1;
  return isReleaseRow(row);
};

export function collectAuthorSignatures(rows: ReadonlyMap<number, GraphRow>): AuthorSignatureOption[] {
  const counts = new Map<string, AuthorSignatureOption>();
  const ordered = [...rows.entries()].sort((left, right) => left[0] - right[0]);
  for (const [, row] of ordered) {
    if (row.author === null) continue;
    const key = authorSignatureKey(row.author);
    const existing = counts.get(key);
    if (existing === undefined) {
      counts.set(key, { name: row.author.name, email: row.author.email, count: 1 });
    } else {
      existing.count += 1;
    }
  }
  return [...counts.values()];
}

export function buildFilteredGraph(rows: ReadonlyMap<number, GraphRow>, options: HistoryFilterOptions): FilteredGraph {
  let maxKey = -1;
  for (const key of rows.keys()) {
    if (key > maxKey) maxKey = key;
  }
  const upperBound = options.scopeEnd !== undefined ? Math.max(options.scopeEnd, 0) : maxKey + 1;
  const contiguous: Array<[number, GraphRow]> = [];
  let firstGap: number | undefined;
  for (let origIndex = 0; origIndex < upperBound; origIndex++) {
    const row = rows.get(origIndex);
    if (row === undefined) {
      firstGap = origIndex;
      break;
    }
    contiguous.push([origIndex, row]);
  }
  const hasGap = firstGap !== undefined;
  const hasMore = options.total !== undefined ? contiguous.length < options.total : hasGap;

  const shaToOrig = new Map<string, number>();
  for (const [origIndex, row] of contiguous) {
    if (row.sha !== null) shaToOrig.set(row.sha, origIndex);
  }

  const indices: number[] = [];
  for (const [origIndex, row] of contiguous) {
    if (!matchesMode(row, options.mode, options.headSha)) continue;
    if (options.author !== null && !matchesAuthorSignature(row, options.author)) continue;
    indices.push(origIndex);
  }

  const origToDisplay = new Map<number, number>();
  const displayRows = new Map<number, GraphRow>();
  indices.forEach((origIndex, displayIndex) => {
    origToDisplay.set(origIndex, displayIndex);
    displayRows.set(displayIndex, rows.get(origIndex)!);
  });

  const findVisibleAncestor = (startSha: string): { origIndex: number; folded: boolean } | undefined => {
    const direct = shaToOrig.get(startSha);
    if (direct === undefined) return undefined;
    if (origToDisplay.has(direct)) return { origIndex: direct, folded: false };

    const visited = new Set<number>([direct]);
    const queue: number[] = [direct];
    while (queue.length > 0) {
      const currentOrig = queue.shift()!;
      const current = rows.get(currentOrig);
      if (current === undefined) continue;
      for (const nextSha of current.parents) {
        const nextOrig = shaToOrig.get(nextSha);
        if (nextOrig === undefined || visited.has(nextOrig)) continue;
        if (origToDisplay.has(nextOrig)) return { origIndex: nextOrig, folded: true };
        visited.add(nextOrig);
        queue.push(nextOrig);
      }
    }
    return undefined;
  };

  const edges: PlacedEdge[] = [];
  const emitted = new Set<string>();
  indices.forEach((origIndex, displayIndex) => {
    const row = rows.get(origIndex)!;
    row.parents.forEach((parentSha, parentPos) => {
      const target = findVisibleAncestor(parentSha);
      if (target === undefined) return;
      const parentDisplay = origToDisplay.get(target.origIndex)!;
      const parentRow = rows.get(target.origIndex)!;
      const originalEdge = row.edges[parentPos];
      const lane = originalEdge?.lane ?? Math.max(row.column, parentRow.column);
      const dedupeKey = `${displayIndex}:${parentDisplay}:${lane}`;
      if (emitted.has(dedupeKey)) return;
      emitted.add(dedupeKey);
      edges.push({
        row: displayIndex,
        column: row.column,
        kind: row.kind,
        folded: target.folded,
        edge: {
          lane,
          parent_row: parentDisplay,
          parent_column: parentRow.column,
        },
      });
    });
  });

  return {
    indices,
    rows: displayRows,
    edges,
    foldedCount: Math.max(contiguous.length - indices.length, 0),
    scannedCount: contiguous.length,
    hasMore,
    hasGap,
  };
}
