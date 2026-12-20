import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { render } from "solid-js/web";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { ConflictFile } from "../ipc/bindings/ConflictFile";
import type { RepoSnapshot } from "../ipc/bindings/RepoSnapshot";
import { QueryClientProvider } from "@tanstack/solid-query";
import { createRoot, createSignal, type Accessor } from "solid-js";
import { createQueryClient } from "../state/queryClient";
import { createRepoActions } from "../state/repoActions";
import { createRepoSession } from "../state/repoSession";
import { ConflictResolver } from "./ConflictResolver";
import { aiFeatureList, buttonNamed, type } from "./testkit";
import { stubScrollLayout } from "./virtualTestkit";

let dispose: (() => void) | undefined;
const opened: string[] = [];
const openedDiffs: { source: string; area?: string; file: string }[] = [];
const backs: string[] = [];
let toolsStatus: unknown = { editor: "Visual Studio Code", diff: "FileMerge", merge: "FileMerge" };

let restoreLayout: (() => void) | undefined;

beforeEach(() => {
  restoreLayout = stubScrollLayout({ viewport: 600, row: 20, total: 50 });
  openedDiffs.length = 0;
  backs.length = 0;
  toolsStatus = { editor: "Visual Studio Code", diff: "FileMerge", merge: "FileMerge" };
});

afterEach(() => {
  dispose?.();
  dispose = undefined;
  restoreLayout?.();
  document.body.innerHTML = "";
  clearMocks();
});

const counts = { modified: 0, added: 0, deleted: 0, renamed: 0, untracked: 0, conflicted: 1 };

const snapshot = (overrides: Partial<RepoSnapshot> = {}): RepoSnapshot =>
  ({
    root: "/r",
    head: { kind: "branch", name: "main", sha: "a" },
    counts,
    files: [{ path: "README.md", original_path: null, area: "conflicted", status: "conflicted" }],
    operation: "merge",
    operation_detail: { current: "main", incoming: "origin/main", message: "", step: null, resolved: [] },
    remotes: [],
    stashes: [],
    ...overrides,
  }) as RepoSnapshot;

const twoRegions: ConflictFile = {
  file: "README.md",
  eol: "\n",
  final_newline: true,
  binary: false,
  sides: { base: true, current: true, incoming: true },
  segments: [
    { kind: "text", lines: ["# sample"] },
    { kind: "conflict", current: ["npm start"], incoming: ["node app.js"], base: null },
    { kind: "text", lines: ["## License"] },
    { kind: "conflict", current: ["MIT"], incoming: ["Apache"], base: ["GPL"] },
  ],
};

const marked = [
  "# sample",
  "<<<<<<< main",
  "npm start",
  "=======",
  "node app.js",
  ">>>>>>> origin/main",
  "## License",
  "<<<<<<< main",
  "MIT",
  "=======",
  "Apache",
  ">>>>>>> origin/main",
].join("\n");

async function mountResolver(
  conflict: ConflictFile | ((file: string) => unknown),
  initial: RepoSnapshot = snapshot(),
  proposal: () => unknown = () => ({ regions: [] }),
  features = aiFeatureList(),
  file: Accessor<string> = () => "README.md",
) {
  const calls: { cmd: string; args: Record<string, unknown> }[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "ai_feature_config_list") return features;
    if (cmd === "external_tools_status") return toolsStatus;
    calls.push({ cmd, args: (args ?? {}) as Record<string, unknown> });
    if (cmd === "conflict_file") return typeof conflict === "function" ? conflict((args as { file: string }).file) : conflict;
    if (cmd === "ai_propose_conflict") return proposal();
    if (cmd === "repo_open") return initial;
    if (cmd === "operation_continue") return "completed";
    return null;
  });
  const queryClient = createQueryClient();
  const { session, actions } = createRoot(() => {
    const repo = createRepoSession("/r", initial, queryClient);
    return {
      session: repo,
      actions: createRepoActions(repo, {
        selectedSha: () => undefined,
        onSelectionGone: () => undefined,
        pullMode: () => "fast_forward_or_merge",
        offline: () => false,
        inspectStash: () => undefined,
        undoEntry: () => undefined,
      }),
    };
  });
  const host = document.createElement("div");
  document.body.append(host);
  dispose = render(
    () => (
      <QueryClientProvider client={queryClient}>
        <ConflictResolver session={session} actions={actions} file={file()} onClose={() => backs.push("close")} onOpenDiff={(target) => openedDiffs.push(target)} onOpenAiSettings={() => opened.push("ai")} />
      </QueryClientProvider>
    ),
    host,
  );
  await new Promise((resolve) => setTimeout(resolve, 20));
  const panel = () => host.querySelector<HTMLElement>('[aria-label="Conflict resolver"]');
  const press = (key: string, init: KeyboardEventInit = {}) => panel()?.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init }));
  const pane = (name: "Yours" | "Theirs") => host.querySelector<HTMLElement>(`section[aria-label="${name}"]`);
  const box = (name: "Yours" | "Theirs", conflict: number) => pane(name)?.querySelector<HTMLElement>(`[role="checkbox"][data-region="${conflict}"]`);
  const selectAll = (name: "Yours" | "Theirs") => pane(name)?.querySelector<HTMLElement>(".mt-all");
  const output = () => host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Output"]');
  const markButton = () => [...host.querySelectorAll("button")].find((button) => button.textContent?.startsWith("Mark resolved"));
  const tick = () => new Promise((resolve) => setTimeout(resolve, 20));
  return { calls, host, press, pane, box, selectAll, output, markButton, panel, session, actions, tick, openedDiffs, backs };
}

describe("conflict resolver", () => {
  it("shows Yours and Theirs side by side, each titled by branch and role", async () => {
    const { host } = await mountResolver(twoRegions);

    const titles = [...host.querySelectorAll(".mt-sides .mt-title")].map((title) => title.textContent);
    expect(titles).toEqual(["Yours · main · your branch", "Theirs · origin/main · incoming"]);
    expect(host.querySelector(".rhead")?.textContent).toContain("README.md");
    expect(host.querySelector(".rhead")?.textContent).toContain("Merging origin/main into main");
  });

  it("names a rebase's panes by the rebase target and the replayed commit", async () => {
    const rebasing = snapshot({ operation: "rebase", operation_detail: { current: "main", incoming: "feature/greeting", message: "", step: { current: 1, total: 2 }, resolved: [] } });
    const { host } = await mountResolver(twoRegions, rebasing);

    const titles = [...host.querySelectorAll(".mt-sides .mt-title")].map((title) => title.textContent);
    expect(titles).toEqual(["Yours · main · rebase target", "Theirs · feature/greeting · your commit being replayed"]);
  });

  it("gives every conflict a checkbox in each pane and each pane header a Select all, the position, and named conflict controls", async () => {
    const { pane, selectAll } = await mountResolver(twoRegions);

    for (const name of ["Yours", "Theirs"] as const) {
      const boxes = [...(pane(name)?.querySelectorAll('.mt-code .mt-check[role="checkbox"]') ?? [])];
      expect(boxes.map((box) => box.getAttribute("aria-checked"))).toEqual(["false", "false"]);
      const lineBoxes = [...(pane(name)?.querySelectorAll('.mt-code button.mt-number') ?? [])];
      expect(lineBoxes.map((box) => box.textContent?.trim())).toEqual(["2", "4"]);
      expect(lineBoxes.map((box) => box.getAttribute("aria-pressed"))).toEqual(["false", "false"]);
      expect(selectAll(name)?.getAttribute("role")).toBe("checkbox");
      expect(selectAll(name)?.getAttribute("aria-checked")).toBe("false");
      expect(selectAll(name)?.textContent?.trim()).toBe("Select all");
      expect(pane(name)?.querySelector(".mt-pos")?.textContent).toBe("Conflict 1 of 2");
      const nav = [...(pane(name)?.querySelectorAll<HTMLButtonElement>(".mt-nav button") ?? [])];
      expect(nav.map((button) => [button.getAttribute("aria-label"), button.dataset.shortcut, button.textContent?.trim()])).toEqual([
        ["Previous conflict", "P", ""],
        ["Next conflict", "N", ""],
      ]);
    }
    expect(pane("Yours")?.querySelector(".mt-code")?.textContent).toContain("npm start");
    expect(pane("Theirs")?.querySelector(".mt-code")?.textContent).toContain("node app.js");
  });

  it("keeps resolver glyphs at the owned sixteen-pixel size across picks and base disclosure", async () => {
    const { host, selectAll, press, tick } = await mountResolver(twoRegions);
    const glyphSizes = () => new Set([...host.querySelectorAll("svg")].map((glyph) => `${glyph.getAttribute("width")}×${glyph.getAttribute("height")}`));

    expect(glyphSizes()).toEqual(new Set(["16×16"]));
    selectAll("Yours")?.click();
    press("n");
    await tick();
    buttonNamed(host, "Show base of conflict 2")?.click();

    expect(host.querySelector(".cbase pre")?.textContent).toBe("GPL");
    expect(glyphSizes()).toEqual(new Set(["16×16"]));
  });

  it("starts with an Output holding the file with Git's markers, numbered lines, and a disabled Mark resolved that says why", async () => {
    const { output, host, markButton } = await mountResolver(twoRegions);

    expect(output()?.value).toBe(marked);
    expect(output()?.closest(".input.area")).not.toBeNull();
    expect([...host.querySelectorAll(".out-line > :first-child")].map((line) => line.textContent)).toEqual(Array.from({ length: 12 }, (_, index) => String(index + 1)));
    expect(markButton()?.disabled).toBe(true);
    expect(host.querySelector(".rfoot .reason")?.textContent).toBe("6 conflict markers left: pick a side or remove the <<<<<<< ======= >>>>>>> markers");
  });

  it("builds the Output from the checkboxes, both sides meaning yours then theirs", async () => {
    const { box, output, selectAll, tick } = await mountResolver(twoRegions);

    box("Yours", 0)?.click();
    await tick();
    expect(box("Yours", 0)?.getAttribute("aria-checked")).toBe("true");
    expect(selectAll("Yours")?.getAttribute("aria-checked")).toBe("mixed");
    expect(output()?.value.split("\n").slice(0, 3)).toEqual(["# sample", "npm start", "## License"]);

    box("Theirs", 0)?.click();
    await tick();
    expect(output()?.value.split("\n").slice(0, 4)).toEqual(["# sample", "npm start", "node app.js", "## License"]);
  });

  it("appends per-line picks to the Output in click order and removes a line when unchecked", async () => {
    const multi: ConflictFile = {
      ...twoRegions,
      segments: [
        { kind: "text", lines: ["# sample"] },
        { kind: "conflict", current: ["a1", "a2"], incoming: ["b1", "b2"], base: null },
      ],
    };
    const { pane, output, tick } = await mountResolver(multi);
    const line = (name: "Yours" | "Theirs", index: number) => pane(name)?.querySelector<HTMLElement>(`.mt-hunk [data-line="${index}"]`);
    const regionBox = (name: "Yours" | "Theirs") => pane(name)?.querySelector<HTMLElement>('.mt-hunk .mt-check[role="checkbox"]');

    line("Theirs", 1)?.click();
    await tick();
    line("Yours", 0)?.click();
    await tick();
    line("Theirs", 0)?.click();
    await tick();

    expect(output()?.value).toBe("# sample\nb2\na1\nb1");
    expect(regionBox("Theirs")?.getAttribute("aria-checked")).toBe("true");
    expect(regionBox("Yours")?.getAttribute("aria-checked")).toBe("mixed");

    line("Theirs", 1)?.click();
    await tick();
    expect(output()?.value).toBe("# sample\na1\nb1");
    expect(regionBox("Theirs")?.getAttribute("aria-checked")).toBe("mixed");

    regionBox("Theirs")?.click();
    await tick();
    expect(output()?.value).toBe("# sample\na1\nb1\nb2");
  });

  it("lets an empty side be chosen so a deletion can be resolved", async () => {
    const deleted: ConflictFile = {
      ...twoRegions,
      segments: [{ kind: "conflict", current: [], incoming: ["kept"], base: null }],
    };
    const { pane, output, markButton, tick } = await mountResolver(deleted);
    const empty = pane("Yours")?.querySelector<HTMLElement>(".mt-hunk .mt-empty");

    expect(empty?.getAttribute("aria-pressed")).toBe("false");
    empty?.click();
    await tick();

    expect(empty?.getAttribute("aria-pressed")).toBe("true");
    expect(output()?.value).toBe("");
    expect(markButton()?.disabled).toBe(false);
  });

  it("shows the conflicted-file position and moves to the next conflicted file", async () => {
    const both = snapshot({
      files: [
        { path: "README.md", original_path: null, area: "conflicted", status: "conflicted" },
        { path: "NOTES.md", original_path: null, area: "conflicted", status: "conflicted" },
      ],
      counts: { ...counts, conflicted: 2 },
    });
    const { host, openedDiffs, tick } = await mountResolver(twoRegions, both);

    expect(host.querySelector(".rhead")?.textContent).toContain("1 of 2 files");
    const next = [...host.querySelectorAll<HTMLButtonElement>(".rhead button")].find((button) => button.getAttribute("aria-label") === "Next conflicted file");
    next?.click();
    await tick();

    expect(openedDiffs).toEqual([{ source: "working", area: "conflicted", file: "NOTES.md" }]);
  });

  it("advances to the next conflicted file after Mark resolved succeeds", async () => {
    const both = snapshot({
      files: [
        { path: "README.md", original_path: null, area: "conflicted", status: "conflicted" },
        { path: "NOTES.md", original_path: null, area: "conflicted", status: "conflicted" },
      ],
      counts: { ...counts, conflicted: 2 },
    });
    const { box, markButton, openedDiffs, calls, tick } = await mountResolver(twoRegions, both);

    box("Yours", 0)?.click();
    box("Yours", 1)?.click();
    await tick();
    markButton()?.click();
    await tick();
    await tick();

    expect(calls.some((call) => call.cmd === "conflict_resolve")).toBe(true);
    expect(openedDiffs).toEqual([{ source: "working", area: "conflicted", file: "NOTES.md" }]);
  });

  it("shows a settled resolved state above the operation bar when no file follows", async () => {
    const { box, markButton, host, tick } = await mountResolver(twoRegions);

    box("Yours", 0)?.click();
    box("Yours", 1)?.click();
    await tick();
    markButton()?.click();
    await tick();
    await tick();

    expect(host.textContent).toContain("All conflicts resolved");
    expect(host.querySelector('.rpanel section[aria-label="Finish the merge"]')).not.toBeNull();
  });

  it("selects a whole side with its tri-state Select all and clears it again", async () => {
    const { selectAll, output, markButton, tick } = await mountResolver(twoRegions);

    selectAll("Theirs")?.click();
    await tick();
    expect(selectAll("Theirs")?.getAttribute("aria-checked")).toBe("true");
    expect(selectAll("Yours")?.getAttribute("aria-checked")).toBe("false");
    expect(output()?.value).toBe("# sample\nnode app.js\n## License\nApache");
    expect(markButton()?.disabled).toBe(false);

    selectAll("Theirs")?.click();
    await tick();
    expect(output()?.value).toBe(marked);
  });

  it("ignores delayed follower scrolls even when the target clamps, then accepts input from that pane", async () => {
    const { pane, host, output, tick } = await mountResolver(twoRegions);
    const yours = pane("Yours")!.querySelector<HTMLElement>(".mt-code")!;
    const theirs = pane("Theirs")!.querySelector<HTMLElement>(".mt-code")!;
    const result = output()!;
    const offsets = (nodes: HTMLCollection, tops: number[]) => {
      [...nodes].forEach((node, i) => Object.defineProperty(node, "offsetTop", { value: tops[i] }));
    };
    offsets(yours.children, [0, 20, 120, 140]);
    offsets(theirs.children, [0, 20, 320, 340]);
    offsets(host.querySelector(".out-ln")!.children, Array.from({ length: 12 }, (_, i) => 20 * i));
    Object.defineProperty(theirs, "scrollHeight", { value: theirs.clientHeight + 140 });

    yours.scrollTop = 70;
    await tick();
    expect([yours.scrollTop, theirs.scrollTop, result.scrollTop]).toEqual([70, 140, 70]);
    theirs.scrollTop = 95;
    await tick();
    expect([yours.scrollTop, theirs.scrollTop, result.scrollTop]).toEqual([45, 95, 45]);
    result.scrollTop = 60;
    await tick();
    expect([yours.scrollTop, theirs.scrollTop, result.scrollTop]).toEqual([60, 140, 60]);
  });

  it("moves both panes and the Output to the next conflict with N and keeps focus on the resolver", async () => {
    const { press, pane, output, host, panel, tick } = await mountResolver(twoRegions);

    press("n");
    await tick();

    for (const name of ["Yours", "Theirs"] as const) {
      expect(pane(name)?.querySelector(".mt-pos")?.textContent).toBe("Conflict 2 of 2");
      expect(pane(name)?.querySelector(".mt-hunk.is-cur")?.getAttribute("data-region")).toBe("1");
    }
    expect(output()?.scrollTop).toBe(0);
    expect(host.querySelector<HTMLElement>(".out-ln")?.scrollTop).toBe(0);
    expect(document.activeElement).toBe(panel());

    [...(pane("Theirs")?.querySelectorAll<HTMLButtonElement>(".mt-nav button") ?? [])][0]?.click();
    await tick();
    expect(pane("Yours")?.querySelector(".mt-pos")?.textContent).toBe("Conflict 1 of 2");
    expect(output()?.scrollTop).toBe(0);
  });

  it("chooses with 1, 2, and 3, navigates with N and P, and saves the Output with the command key", async () => {
    const { press, output, calls, tick } = await mountResolver(twoRegions);

    press("2");
    press("n");
    press("3");
    await tick();
    expect(output()?.value).toBe("# sample\nnode app.js\n## License\nMIT\nApache");
    press("p");
    press("1");
    press("s", { metaKey: true });
    await tick();

    expect(calls.find((call) => call.cmd === "conflict_resolve")?.args).toEqual({ path: "/r", file: "README.md", content: "# sample\nnpm start\n## License\nMIT\nApache\n" });
  });

  it("does not save while markers remain", async () => {
    const { press, calls, tick } = await mountResolver(twoRegions);

    press("1");
    press("s", { metaKey: true });
    await tick();

    expect(calls.some((call) => call.cmd === "conflict_resolve")).toBe(false);
  });

  it("blocks Mark resolved when indented conflict markers remain", async () => {
    const { output, markButton, calls, tick } = await mountResolver(twoRegions);

    type(output(), "  <<<<<<< main\n  npm start\n  =======\n  node app.js\n  >>>>>>> origin/main");
    await tick();
    expect(markButton()?.disabled).toBe(true);
    markButton()?.click();
    await tick();

    expect(calls.some((call) => call.cmd === "conflict_resolve")).toBe(false);
  });

  it("saves exactly the hand-edited Output, in the file's line endings, once no markers remain", async () => {
    const crlf: ConflictFile = { ...twoRegions, eol: "\r\n" };
    const { output, markButton, host, calls, tick } = await mountResolver(crlf);

    type(output(), "# sample\nby hand\n## License\nMIT");
    await tick();
    expect(markButton()?.disabled).toBe(false);
    expect(host.querySelector(".rfoot .reason")).toBeNull();
    markButton()?.click();
    await tick();

    expect(calls.find((call) => call.cmd === "conflict_resolve")?.args).toEqual({ path: "/r", file: "README.md", content: "# sample\r\nby hand\r\n## License\r\nMIT\r\n" });
  });

  it("keeps hand edits and choices when the file is read again with the same content, and reloads when the content changed", async () => {
    let served: ConflictFile = twoRegions;
    const { host, output, box, tick, session } = await mountResolver(() => structuredClone(served));
    const refetch = async () => {
      await session.queryClient.invalidateQueries({ queryKey: ["conflict", "/r", "README.md"] });
      await tick();
    };

    box("Yours", 0)?.click();
    await tick();
    type(output(), "kept by hand");
    await tick();
    await refetch();

    expect(output()?.value).toBe("kept by hand");
    expect(box("Yours", 0)?.getAttribute("aria-checked")).toBe("true");

    served = { ...twoRegions, segments: [{ kind: "text", lines: ["# changed"] }, { kind: "conflict", current: ["a"], incoming: ["b"], base: null }] };
    await refetch();

    expect(output()?.value).toBe(["# changed", "<<<<<<< main", "a", "=======", "b", ">>>>>>> origin/main"].join("\n"));
    expect(host.querySelector(".mt-out .note")?.textContent).toContain("changed on disk");
    buttonNamed(host, "Restore my text")?.click();
    await tick();
    expect(output()?.value).toBe("kept by hand");
  });

  it("rebuilds the Output from the choices when a side is picked after a hand edit, and offers Undo in place", async () => {
    const { output, box, host, tick } = await mountResolver(twoRegions);

    type(output(), "my own text");
    await tick();
    box("Yours", 1)?.click();
    await tick();

    expect(output()?.value.split("\n").slice(-2)).toEqual(["## License", "MIT"]);
    expect(output()?.value).toContain("<<<<<<< main");
    const undo = host.querySelector(".mt-out .note")?.querySelector("button");
    expect(host.querySelector(".mt-out .note")?.textContent).toContain("Rebuilt the Output from your choices");
    expect(undo?.textContent?.trim()).toBe("Undo");
    undo?.click();
    await tick();

    expect(output()?.value).toBe("my own text");
    expect(box("Yours", 1)?.getAttribute("aria-checked")).toBe("false");
    expect(host.querySelector(".mt-out .note")).toBeNull();
  });

  it("recovers manual output after consecutive side changes without leaving stale selections", async () => {
    const { output, box, host, tick } = await mountResolver(twoRegions);
    type(output(), "handwritten result");
    await tick();
    box("Yours", 0)?.click();
    await tick();
    box("Theirs", 1)?.click();
    await tick();
    buttonNamed(host, "Undo")?.click();
    await tick();
    expect(output()?.value).toBe("handwritten result");
    expect(box("Yours", 0)?.getAttribute("aria-checked")).toBe("false");
    expect(box("Theirs", 1)?.getAttribute("aria-checked")).toBe("false");
  });

  it("rebuilds without offering Undo when the Output was never edited by hand", async () => {
    const { box, host, tick } = await mountResolver(twoRegions);

    box("Yours", 0)?.click();
    await tick();

    expect(host.querySelector(".mt-out .note")).toBeNull();
  });

  it("ignores the choice keys while typing in the Output", async () => {
    const { output, box } = await mountResolver(twoRegions);

    output()?.dispatchEvent(new KeyboardEvent("keydown", { key: "1", bubbles: true }));

    expect(box("Yours", 0)?.getAttribute("aria-checked")).toBe("false");
    expect(output()?.value).toBe(marked);
  });

  it("shows the base of the current conflict when it has one", async () => {
    const { press, host, tick } = await mountResolver(twoRegions);

    expect(host.querySelector(".cbase")).toBeNull();
    expect(host.querySelector("details")).toBeNull();
    press("n");
    await tick();

    const toggle = host.querySelector<HTMLButtonElement>(".cbase-toggle");
    expect(toggle?.textContent).toContain("Show base of conflict 2");
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");
    expect(host.querySelector(".cbase pre")).toBeNull();
    toggle?.click();
    await tick();
    expect(toggle?.getAttribute("aria-expanded")).toBe("true");
    expect(host.querySelector(".cbase pre")?.textContent).toBe("GPL");
  });

  it("offers a whole-file choice for a binary conflict and resolves it through the core", async () => {
    const binary: ConflictFile = { ...twoRegions, binary: true, segments: [] };
    const { host, calls, tick } = await mountResolver(binary);

    expect(host.querySelector(".note")?.textContent).toMatch(/binary file/);
    buttonNamed(host, "Use incoming version")?.click();
    await tick();

    expect(calls.find((call) => call.cmd === "conflict_take_side")?.args).toEqual({ path: "/r", file: "README.md", side: "incoming" });
  });

  it("offers to accept the deletion when one side deleted the file", async () => {
    const deleted: ConflictFile = { ...twoRegions, segments: [{ kind: "text", lines: ["kept"] }], sides: { base: true, current: true, incoming: false } };
    const { host } = await mountResolver(deleted);

    const labels = [...host.querySelectorAll(".actions button")].map((button) => button.textContent);
    expect(labels).toEqual(["Use current version", "Accept incoming deletion"]);
    expect(host.querySelector(".note")?.textContent).toMatch(/origin\/main deleted this file/);
  });

  it("stages a text file whose markers are already gone through Mark resolved", async () => {
    const clean: ConflictFile = { ...twoRegions, segments: [{ kind: "text", lines: ["done"] }] };
    const { calls, markButton, tick } = await mountResolver(clean);

    expect(markButton()?.disabled).toBe(false);
    markButton()?.click();
    await tick();

    expect(calls.find((call) => call.cmd === "mark_resolved")?.args).toEqual({ path: "/r", files: ["README.md"] });
  });

  it("resets the file through the core and reloads the conflicts", async () => {
    const { host, calls, press, output, tick } = await mountResolver(twoRegions);

    press("1");
    buttonNamed(host, "Reset file")?.click();
    await tick();
    await tick();

    expect(calls.some((call) => call.cmd === "conflict_reset")).toBe(true);
    expect(calls.filter((call) => call.cmd === "conflict_file")).toHaveLength(2);
    expect(output()?.value).toBe(marked);
  });

  it("keeps Reset file in the footer's leading group, before the reason text", async () => {
    const { host } = await mountResolver(twoRegions);

    const footer = [...(host.querySelector(".rfoot")?.children ?? [])].map((child) => child.textContent?.replace(/\s+/g, " ").trim());

    expect(footer.slice(0, 3)).toEqual(["Mark resolved ⌘S", "Reset file", "6 conflict markers left: pick a side or remove the <<<<<<< ======= >>>>>>> markers"]);
    expect(host.querySelector(".rfoot .spacer")).toBeNull();
  });

  describe("merge bar", () => {
    const bar = (host: HTMLElement) => host.querySelector<HTMLElement>('.rpanel section[aria-label="Finish the merge"]');

    it("states the files resolved and keeps Commit merge disabled with its reason while a file has conflicts", async () => {
      const { host } = await mountResolver(twoRegions);

      expect(bar(host)?.textContent).toContain("0 of 1 files resolved");
      const commit = bar(host) === null ? undefined : buttonNamed(bar(host)!, "Commit merge");
      expect(commit?.disabled).toBe(true);
      expect(bar(host)?.querySelector(".reason")?.textContent).toBe("Resolve 1 file first");
      expect(buttonNamed(bar(host)!, "Abort merge")?.disabled).toBe(false);
    });

    it("commits the merge through the operation's continue once every file is resolved", async () => {
      const done = snapshot({ files: [], counts: { ...counts, conflicted: 0 }, operation_detail: { current: "main", incoming: "origin/main", message: "", step: null, resolved: ["README.md", "src/app.js"] } });
      const { host, calls, tick } = await mountResolver(twoRegions, done);

      expect(bar(host)?.textContent).toContain("2 of 2 files resolved");
      const commit = buttonNamed(bar(host)!, "Commit merge");
      expect(commit?.disabled).toBe(false);
      commit?.click();
      await tick();

      expect(calls.find((call) => call.cmd === "operation_continue")?.args).toEqual({ path: "/r", message: null });
    });

    it("aborts the merge through the operation's confirmed abort", async () => {
      const { host, actions, calls, tick } = await mountResolver(twoRegions);

      buttonNamed(bar(host)!, "Abort merge")?.click();
      expect(actions.dialog()?.copy.confirmLabel).toBe("Abort merge");
      expect(calls.some((call) => call.cmd === "operation_abort")).toBe(false);
      await actions.dialog()?.run(false);
      await tick();

      expect(calls.find((call) => call.cmd === "operation_abort")?.args).toEqual({ path: "/r" });
    });

    it("shows the rebase bar with step progress and Continue, Skip, and Abort", async () => {
      const rebasing = snapshot({ operation: "rebase", operation_detail: { current: "main", incoming: "feature/greeting", message: "", step: { current: 1, total: 2 }, resolved: [] } });
      const { host } = await mountResolver(twoRegions, rebasing);

      expect(bar(host)).toBeNull();
      const rebaseBar = host.querySelector<HTMLElement>('.rpanel section[aria-label="Finish the rebase"]');
      expect(rebaseBar?.textContent).toContain("step 1 of 2");
      expect(buttonNamed(rebaseBar!, "Continue")).not.toBeUndefined();
      expect(buttonNamed(rebaseBar!, "Skip")).not.toBeUndefined();
      expect(buttonNamed(rebaseBar!, "Abort rebase")).not.toBeUndefined();
    });

    it("shows Continue, Skip, and Abort for a cherry-pick", async () => {
      const picking = snapshot({ operation: "cherry_pick", operation_detail: { current: "main", incoming: "abc1234", message: "", step: null, resolved: [] } });
      const { host } = await mountResolver(twoRegions, picking);

      const pickBar = host.querySelector<HTMLElement>('.rpanel section[aria-label="Finish the cherry-pick"]');
      expect(buttonNamed(pickBar!, "Continue")).not.toBeUndefined();
      expect(buttonNamed(pickBar!, "Skip")).not.toBeUndefined();
      expect(buttonNamed(pickBar!, "Abort cherry-pick")).not.toBeUndefined();
    });
  });

  describe("AI proposals", () => {
    const proposals = { regions: [{ index: 0, text: "npm start\nnode app.js --verbose", rationale: "Keep both run modes." }, { index: 1, text: "Apache-2.0", rationale: "Newer license wins." }] };
    const proposeButton = (host: HTMLElement) => [...host.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.getAttribute("aria-label") === "Propose a resolution for every conflict in this file");

    it("offers Propose as an icon-only wand button whose tooltip and name say what it does", async () => {
      const { host } = await mountResolver(twoRegions, snapshot(), () => proposals);
      const button = proposeButton(host);
      expect(button?.textContent?.trim()).toBe("");
      expect(button?.dataset.tip).toBe("Propose a resolution for every conflict in this file");
      expect(button?.querySelector('svg[data-icon="wand"]')?.getAttribute("width")).toBe("16");
      expect(button?.querySelector('svg[data-icon="wand"]')?.getAttribute("height")).toBe("16");
    });

    it("fills the Output with the proposal, shows each rationale, and changes nothing in Git", async () => {
      const { host, calls, output, tick } = await mountResolver(twoRegions, snapshot(), () => proposals);

      proposeButton(host)?.click();
      await tick();
      await tick();

      expect(calls.find((call) => call.cmd === "ai_propose_conflict")?.args).toMatchObject({ path: "/r", file: "README.md" });
      expect(output()?.value).toBe("# sample\nnpm start\nnode app.js --verbose\n## License\nApache-2.0");
      const note = host.querySelector(".mt-out .note");
      expect(note?.textContent).toContain("Conflict 1: Keep both run modes.");
      expect(note?.textContent).toContain("Conflict 2: Newer license wins.");
      expect(calls.some((call) => call.cmd === "conflict_resolve" || call.cmd === "mark_resolved")).toBe(false);
    });

    it("restores the replaced Output with Restore my text", async () => {
      const { host, output, tick } = await mountResolver(twoRegions, snapshot(), () => proposals);
      type(output(), "mine");
      await tick();

      proposeButton(host)?.click();
      await tick();
      await tick();
      buttonNamed(host, "Restore my text")?.click();
      await tick();

      expect(output()?.value).toBe("mine");
      expect(buttonNamed(host, "Restore my text")).toBeUndefined();
    });

    it("saves an accepted proposal in the file's line endings", async () => {
      const crlf: ConflictFile = { ...twoRegions, eol: "\r\n" };
      const { host, calls, tick, markButton } = await mountResolver(crlf, snapshot(), () => proposals);
      proposeButton(host)?.click();
      await tick();
      await tick();

      markButton()?.click();
      await tick();

      expect(calls.find((call) => call.cmd === "conflict_resolve")?.args).toEqual({ path: "/r", file: "README.md", content: "# sample\r\nnpm start\r\nnode app.js --verbose\r\n## License\r\nApache-2.0\r\n" });
    });

    it("hides Propose resolution while the feature is off or its provider is not ready", async () => {
      const { host, tick } = await mountResolver(twoRegions, snapshot(), () => ({ regions: [] }), aiFeatureList(["generate_commit", "recompose"]));
      await tick();

      expect(proposeButton(host)).toBeUndefined();
    });

    it("explains a missing provider and opens the AI settings", async () => {
      opened.length = 0;
      const { host, output, tick } = await mountResolver(twoRegions, snapshot(), () => Promise.reject({ kind: "ai_not_configured", message: "Propose conflict resolution is turned off in Settings → AI" }));

      proposeButton(host)?.click();
      await tick();
      await tick();

      expect(host.querySelector(".note.danger")?.textContent).toContain("Propose conflict resolution is turned off in Settings → AI. Nothing was changed.");
      expect(output()?.value).toBe(marked);
      buttonNamed(host, "Open AI settings")?.click();
      expect(opened).toEqual(["ai"]);
    });
  });

  describe("moving to another conflicted file", () => {
    const notes: ConflictFile = { ...twoRegions, file: "NOTES.md", segments: [{ kind: "conflict", current: ["ours"], incoming: ["theirs"], base: null }] };
    const notesMarked = ["<<<<<<< main", "ours", "=======", "theirs", ">>>>>>> origin/main"].join("\n");
    const later = <T,>() => {
      let settle: (value: T) => void = () => undefined;
      const promise = new Promise<T>((done) => (settle = done));
      return { promise, settle: (value: T) => settle(value) };
    };

    it("never saves the previous file's Output into the next file while the next file loads", async () => {
      const [file, setFile] = createSignal("README.md");
      const pending = later<ConflictFile>();
      const { press, output, markButton, calls, tick } = await mountResolver((name) => (name === "README.md" ? twoRegions : pending.promise), snapshot(), undefined, undefined, file);

      setFile("NOTES.md");
      await tick();
      press("1");
      press("n");
      press("1");
      await tick();
      press("s", { metaKey: true });
      markButton()?.click();
      await tick();
      expect(calls.some((call) => call.cmd === "conflict_resolve")).toBe(false);
      expect(markButton()?.disabled).toBe(true);

      pending.settle(notes);
      await tick();
      expect(output()?.value).toBe(notesMarked);
    });

    it("drops and cancels a proposal for the previous file", async () => {
      const [file, setFile] = createSignal("README.md");
      const proposal = later<unknown>();
      const proposals = { regions: [{ index: 0, text: "npm start", rationale: "Keep yours." }] };
      const { host, output, calls, tick } = await mountResolver((name) => (name === "README.md" ? twoRegions : notes), snapshot(), () => proposal.promise, undefined, file);
      [...host.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.getAttribute("aria-label") === "Propose a resolution for every conflict in this file")?.click();
      await tick();

      setFile("NOTES.md");
      await tick();
      expect(calls.some((call) => call.cmd === "operation_cancel")).toBe(true);
      proposal.settle(proposals);
      await tick();
      await tick();

      expect(output()?.value).toBe(notesMarked);
      expect(buttonNamed(host, "Restore my text")).toBeUndefined();
    });

    it("keeps manual edits and picks per file when switching between conflicted files", async () => {
      const [file, setFile] = createSignal("README.md");
      const { output, box, press, tick } = await mountResolver((name) => (name === "README.md" ? twoRegions : notes), snapshot(), undefined, undefined, file);

      press("1");
      await tick();
      type(output(), "manual readme edit");
      await tick();

      setFile("NOTES.md");
      await tick();
      await tick();
      expect(output()?.value).toBe(notesMarked);
      press("2");
      await tick();
      expect(output()?.value).toBe("theirs");
      expect(box("Theirs", 0)?.getAttribute("aria-checked")).toBe("true");

      setFile("README.md");
      await tick();
      await tick();
      expect(output()?.value).toBe("manual readme edit");
      expect(box("Yours", 0)?.getAttribute("aria-checked")).toBe("true");

      setFile("NOTES.md");
      await tick();
      await tick();
      expect(output()?.value).toBe("theirs");
      expect(box("Theirs", 0)?.getAttribute("aria-checked")).toBe("true");
    });

    it("keeps Restore my text available when switching away after a disk change", async () => {
      const [file, setFile] = createSignal("README.md");
      let readme: ConflictFile = twoRegions;
      const { host, output, tick, session } = await mountResolver((name) => (name === "README.md" ? structuredClone(readme) : notes), snapshot(), undefined, undefined, file);

      type(output(), "saved manual text");
      await tick();

      readme = { ...twoRegions, segments: [{ kind: "text", lines: ["# changed v2"] }, { kind: "conflict", current: ["a"], incoming: ["b"], base: null }] };
      await session.queryClient.invalidateQueries({ queryKey: ["conflict", "/r", "README.md"] });
      await tick();
      expect(host.querySelector(".mt-out .note")?.textContent).toContain("changed on disk");

      readme = { ...twoRegions, segments: [{ kind: "text", lines: ["# changed v3"] }, { kind: "conflict", current: ["c"], incoming: ["d"], base: null }] };
      await session.queryClient.invalidateQueries({ queryKey: ["conflict", "/r", "README.md"] });
      await tick();

      setFile("NOTES.md");
      await tick();
      await tick();
      expect(buttonNamed(host, "Restore my text")).toBeUndefined();

      setFile("README.md");
      await tick();
      await tick();
      expect(host.querySelector(".mt-out .note")?.textContent).toContain("changed on disk");
      buttonNamed(host, "Restore my text")?.click();
      await tick();
      expect(output()?.value).toBe("saved manual text");
    });
  });

  describe("external merge tool (S54)", () => {
    const toolButton = (host: HTMLElement) => host.querySelector<HTMLButtonElement>('button[aria-label="Open in external merge tool"]');

    it("opens the file in the merge tool, reloads the conflict when the tool exits, and never marks the file resolved", async () => {
      const { calls, host, tick } = await mountResolver(twoRegions);
      const loads = () => calls.filter((call) => call.cmd === "conflict_file").length;
      const before = loads();

      expect(toolButton(host)?.getAttribute("aria-disabled")).toBeNull();
      toolButton(host)?.click();
      await tick();
      await tick();

      expect(calls.find((call) => call.cmd === "open_in_merge_tool")?.args).toEqual({ path: "/r", file: "README.md" });
      expect(loads()).toBeGreaterThan(before);
      expect(calls.some((call) => call.cmd === "mark_resolved" || call.cmd === "conflict_resolve")).toBe(false);
    });

    it("keeps the control visible but aria-disabled with its reason when no merge tool is chosen", async () => {
      toolsStatus = { editor: "Visual Studio Code", diff: "FileMerge", merge: null };
      const { calls, host, tick } = await mountResolver(twoRegions);

      const button = toolButton(host);
      expect(button?.getAttribute("aria-disabled")).toBe("true");
      expect(button?.dataset.tip).toBe("Open in external merge tool. Choose an external merge tool in Settings → External tools");
      button?.click();
      await tick();
      expect(calls.some((call) => call.cmd === "open_in_merge_tool")).toBe(false);
    });
  });
});
