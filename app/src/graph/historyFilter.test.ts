import { describe, expect, it } from "vitest";
import type { GraphRow } from "../ipc/bindings/GraphRow";
import {
  authorSignatureKey,
  buildFilteredGraph,
  collectAuthorSignatures,
  matchesAuthorSignature,
  type AuthorSignatureFilter,
} from "./historyFilter";

const makeRow = (index: number, overrides: Partial<GraphRow> = {}): GraphRow => ({
  sha: `sha${index}`,
  parents: [`sha${index + 1}`],
  summary: `commit ${index}`,
  body: "",
  author: { name: "Yui", email: "yui@example.test", initials: "Y" },
  time: 1_700_000_000 - index * 60,
  refs: [],
  kind: "commit",
  column: 0,
  edges: [{ lane: 0, parent_row: index + 1, parent_column: 0 }],
  ...overrides,
});

const mapOf = (rows: GraphRow[]): Map<number, GraphRow> => new Map(rows.map((row, index) => [index, row]));

describe("historyFilter", () => {
  it("preserves HEAD and folds intermediate linear commits in Highlights with dashed folded ancestry edges", () => {
    const rows = mapOf([
      makeRow(0, { refs: [{ name: "main", kind: "local_branch", is_head: true }] }),
      makeRow(1, { summary: "plain step 1" }),
      makeRow(2, { summary: "plain step 2" }),
      makeRow(3, { summary: "merge feat", kind: "merge", parents: ["sha4", "sha5"] }),
      makeRow(4, { summary: "root commit", parents: [], edges: [] }),
    ]);

    const result = buildFilteredGraph(rows, { mode: "highlights", headSha: "sha0", author: null });

    expect(result.indices).toEqual([0, 3, 4]);
    expect([...result.rows.values()].map((row) => row.sha)).toEqual(["sha0", "sha3", "sha4"]);
    expect(result.foldedCount).toBe(2);

    const edgeFromHead = result.edges.find((edge) => edge.row === 0 && edge.edge.parent_row === 1);
    expect(edgeFromHead).toBeDefined();
    expect(edgeFromHead?.folded).toBe(true);

    const directEdge = result.edges.find((edge) => edge.row === 1 && edge.edge.parent_row === 2);
    expect(directEdge).toBeDefined();
    expect(directEdge?.folded).toBe(false);
  });

  it("preserves detached HEAD in Highlights even without any refs", () => {
    const rows = mapOf([
      makeRow(0, { summary: "detached head commit", refs: [] }),
      makeRow(1, { summary: "intermediate commit" }),
      makeRow(2, { summary: "tagged base", refs: [{ name: "v1.0.0", kind: "tag", is_head: false }], parents: [], edges: [] }),
    ]);

    const result = buildFilteredGraph(rows, { mode: "highlights", headSha: "sha0", author: null });

    expect(result.indices).toEqual([0, 2]);
    expect(result.edges).toHaveLength(1);
    expect(result.edges[0]?.folded).toBe(true);
    expect(result.edges[0]?.row).toBe(0);
    expect(result.edges[0]?.edge.parent_row).toBe(1);
  });

  it("preserves working tree changes row in Highlights and connects it to visible HEAD", () => {
    const rows = mapOf([
      makeRow(0, { sha: null, kind: "changes", parents: ["sha1"], summary: "Changes", author: null, time: null }),
      makeRow(1, { refs: [{ name: "main", kind: "local_branch", is_head: true }], parents: ["sha2"] }),
      makeRow(2, { parents: ["sha3"] }),
      makeRow(3, { parents: [], edges: [] }),
    ]);

    const result = buildFilteredGraph(rows, { mode: "highlights", headSha: "sha1", author: null });

    expect(result.indices).toEqual([0, 1, 3]);
    expect(result.edges.find((edge) => edge.row === 0)?.edge.parent_row).toBe(1);
    expect(result.edges.find((edge) => edge.row === 1)?.folded).toBe(true);
  });

  it("filters merges and releases modes accurately", () => {
    const rows = mapOf([
      makeRow(0, { summary: "chore(release): 1.2.0", refs: [{ name: "v1.2.0", kind: "tag", is_head: false }] }),
      makeRow(1, { summary: "merge pr #42", kind: "merge", parents: ["sha2", "sha3"] }),
      makeRow(2, { summary: "normal commit", parents: [], edges: [] }),
    ]);

    const merges = buildFilteredGraph(rows, { mode: "merges", headSha: "sha0", author: null });
    expect(merges.indices).toEqual([1]);

    const releases = buildFilteredGraph(rows, { mode: "releases", headSha: "sha0", author: null });
    expect(releases.indices).toEqual([0]);
  });

  it("filters strictly by exact Git author name and email signature without collapsing similar names", () => {
    const rows = mapOf([
      makeRow(0, { author: { name: "Ada Lovelace", email: "ada@work.test", initials: "AL" } }),
      makeRow(1, { author: { name: "Ada Lovelace", email: "ada@personal.test", initials: "AL" } }),
      makeRow(2, { author: { name: "Ada L.", email: "ada@work.test", initials: "AL" } }),
      makeRow(3, { author: { name: "Ada Lovelace", email: "ada@work.test", initials: "AL" }, parents: [], edges: [] }),
    ]);

    const filter: AuthorSignatureFilter = { name: "Ada Lovelace", email: "ada@work.test" };
    expect(matchesAuthorSignature(rows.get(0)!, filter)).toBe(true);
    expect(matchesAuthorSignature(rows.get(1)!, filter)).toBe(false);
    expect(matchesAuthorSignature(rows.get(2)!, filter)).toBe(false);

    const filtered = buildFilteredGraph(rows, { mode: "all", headSha: "sha0", author: filter });
    expect(filtered.indices).toEqual([0, 3]);
    expect(filtered.edges.find((edge) => edge.row === 0 && edge.edge.parent_row === 1)?.folded).toBe(true);

    const signatures = collectAuthorSignatures(rows);
    expect(signatures.map((item) => [authorSignatureKey(item), item.count])).toEqual([
      ["Ada Lovelace <ada@work.test>", 2],
      ["Ada Lovelace <ada@personal.test>", 1],
      ["Ada L. <ada@work.test>", 1],
    ]);
  });

  it("respects explicit bounded scope and never bridges or implies direct parents across noncontiguous gaps", () => {
    const gapped = new Map<number, GraphRow>([
      [0, makeRow(0, { refs: [{ name: "main", kind: "local_branch", is_head: true }] })],
      [1, makeRow(1, { summary: "loaded before gap", parents: ["sha2"] })],
      [5, makeRow(5, { summary: "loaded after gap", refs: [{ name: "v1.0.0", kind: "tag", is_head: false }], parents: [], edges: [] })],
    ]);

    const result = buildFilteredGraph(gapped, { mode: "highlights", headSha: "sha0", author: null, scopeEnd: 6, total: 10 });
    expect(result.indices).toEqual([0]);
    expect(result.scannedCount).toBe(2);
    expect(result.hasGap).toBe(true);
    expect(result.hasMore).toBe(true);
    expect(result.edges).toEqual([]);

    const bounded = mapOf([
      makeRow(0, { refs: [{ name: "main", kind: "local_branch", is_head: true }] }),
      makeRow(1, { summary: "step 1" }),
      makeRow(2, { summary: "step 2", refs: [{ name: "v1.0.0", kind: "tag", is_head: false }] }),
    ]);
    const scoped = buildFilteredGraph(bounded, { mode: "highlights", headSha: "sha0", author: null, scopeEnd: 2, total: 500 });
    expect(scoped.indices).toEqual([0]);
    expect(scoped.scannedCount).toBe(2);
    expect(scoped.hasGap).toBe(false);
    expect(scoped.hasMore).toBe(true);
  });
});
