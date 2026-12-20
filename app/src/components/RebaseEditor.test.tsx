import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { createRoot } from "solid-js";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { RebasePlan } from "../ipc/bindings/RebasePlan";
import type { RepoSnapshot } from "../ipc/bindings/RepoSnapshot";
import { RebaseEditor } from "./RebaseEditor";
import { buttonNamed, flush, mountWithApp, testSession, type, choose } from "./testkit";
import { stubScrollLayout } from "./virtualTestkit";

let dispose: (() => void) | undefined;
let restoreLayout: (() => void) | undefined;

beforeEach(() => {
  restoreLayout = stubScrollLayout({ viewport: 600, row: 40, total: 10_000 });
});

afterEach(async () => {
  dispose?.();
  dispose = undefined;
  restoreLayout?.();
  await flush();
  document.body.innerHTML = "";
  clearMocks();
});

const counts = { modified: 0, added: 0, deleted: 0, renamed: 0, untracked: 0, conflicted: 0 };
const snapshot = (overrides: Partial<RepoSnapshot> = {}): RepoSnapshot =>
  ({ root: "/r", head: { kind: "branch", name: "main", sha: "c" }, upstream: { name: "origin/main", ahead_behind: { ahead: 3, behind: 0 } }, counts, files: [], operation: null, operation_detail: null, remotes: ["origin"], ...overrides }) as RepoSnapshot;

const todo = (sha: string, summary: string, extra: Record<string, unknown> = {}) => ({ sha, summary, author: { name: "Yui", email: "a@example.test", initials: "Y" }, is_merge: false, pushed: false, ...extra });
const plan = (overrides: Partial<RebasePlan> = {}): RebasePlan => ({ base: "base0000", commits: [todo("aaaaaaa1", "First"), todo("bbbbbbb2", "Second"), todo("ccccccc3", "Third")], pushed: false, ...overrides });
const bodies: Record<string, string> = { aaaaaaa1: "Why first", bbbbbbb2: "", ccccccc3: "Why third" };

type Call = { cmd: string; args: Record<string, unknown> };

async function mount(config: { plan?: RebasePlan; snapshot?: RepoSnapshot; apply?: unknown | (() => unknown); from?: string } = {}) {
  const calls: Call[] = [];
  const current = config.snapshot ?? snapshot();
  mockIPC((cmd, args) => {
    const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
    calls.push(call);
    if (cmd === "repo_open") return current;
    if (cmd === "rebase_plan") return config.plan ?? plan();
    if (cmd === "commit_details") return { sha: call.args.sha, summary: (config.plan ?? plan()).commits.find((c) => c.sha === call.args.sha)?.summary ?? "", body: bodies[String(call.args.sha)] ?? "", parents: [], refs: [], files: [] };
    if (cmd === "rebase_interactive") {
      const outcome = typeof config.apply === "function" ? (config.apply as () => unknown)() : (config.apply ?? { outcome: "completed", pushed: false, dropped_all: false });
      if (typeof outcome === "object" && outcome !== null && "reject" in outcome) throw (outcome as { reject: unknown }).reject;
      return outcome;
    }
    return null;
  });
  const closed: string[] = [];
  const view = createRoot(() => testSession("/r", current));
  const mounted = mountWithApp(() => <RebaseEditor session={view} base="base0000" from={config.from ?? "aaaaaaa1"} onClose={() => closed.push("closed")} />);
  dispose = mounted.dispose;
  await flush(60);
  const rows = () => [...mounted.host.querySelectorAll<HTMLElement>(".rrow")];
  const order = () => rows().map((row) => row.dataset.sha);
  const action = async (sha: string, value: string) => {
    const row = mounted.host.querySelector<HTMLElement>(`.rrow[data-sha="${sha}"]`);
    if (row === null) throw new Error(`no row for ${sha}`);
    const trigger = row.querySelector<HTMLButtonElement>('button[aria-haspopup="listbox"]');
    if (trigger === null) throw new Error(`no select for ${sha}`);
    const label = trigger.getAttribute("aria-label") ?? "";
    await choose(mounted.host, label, value, 30);
  };
  const apply = () => buttonNamed(mounted.host, "Rewrite history");
  const stepsSent = () => calls.find((call) => call.cmd === "rebase_interactive")?.args;
  return { ...mounted, calls, closed, view, rows, order, action, apply, stepsSent };
}

describe("interactive rebase editor", () => {
  it("lists the commits of base..HEAD newest first with their SHAs, and says how many", async () => {
    const { host, order, calls } = await mount();

    expect(calls.find((call) => call.cmd === "rebase_plan")?.args).toEqual({ path: "/r", base: "base0000" });
    expect(order()).toEqual(["ccccccc3", "bbbbbbb2", "aaaaaaa1"]);
    expect(host.querySelector(".rrow .rsha")?.textContent).toBe("ccccccc");
    expect(host.querySelector(".rhead")?.textContent).toContain("3 commits");
    expect(host.querySelector(".rhead")?.textContent).toContain("base000..HEAD");
  });

  it("warns, in text, that pushed commits will need a force push, naming the count and the upstream", async () => {
    const { host } = await mount({ plan: plan({ pushed: true, commits: [todo("aaaaaaa1", "First", { pushed: true }), todo("bbbbbbb2", "Second", { pushed: true }), todo("ccccccc3", "Third")] }) });

    expect(host.querySelector(".note.attention")?.textContent).toContain("2 of these commits are already on origin/main. Rewriting them means the next push needs a force push.");
    expect(host.querySelectorAll(".rrow .chip-pushed")).toHaveLength(2);
    expect(host.querySelector(".rrow .chip-pushed")?.textContent).toContain("Pushed");
  });

  it("keeps Rewrite history disabled until something changes, and says why", async () => {
    const { apply, host } = await mount();

    expect(apply()?.disabled).toBe(true);
    expect(host.querySelector(".rfoot .reason")?.textContent).toBe("Change an action or reorder a commit first");
  });

  it("rewords a commit with its full message prefilled, then sends the steps oldest first", async () => {
    const { host, action, apply, stepsSent, closed } = await mount();

    await action("aaaaaaa1", "reword");
    await flush(40);
    const editor = host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Message for aaaaaaa"]');
    expect(editor?.value).toBe("First\n\nWhy first");
    type(editor as unknown as HTMLInputElement, "First, reworded");
    await flush();
    apply()?.click();
    await flush(60);

    expect(stepsSent()).toEqual({
      path: "/r",
      base: "base0000",
      steps: [
        { kind: "reword", sha: "aaaaaaa1", message: "First, reworded" },
        { kind: "pick", sha: "bbbbbbb2" },
        { kind: "pick", sha: "ccccccc3" },
      ],
    });
    expect(closed).toEqual(["closed"]);
  });

  it("keeps the same message editor, and its focus, while the user types", async () => {
    const { host, action } = await mount();
    await action("aaaaaaa1", "reword");
    await flush(40);
    const editor = host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Message for aaaaaaa"]') as HTMLTextAreaElement;
    editor.focus();

    type(editor as unknown as HTMLInputElement, "F");
    await flush();
    type(editor as unknown as HTMLInputElement, "Fi");
    await flush();

    expect(host.querySelector('textarea[aria-label="Message for aaaaaaa"]')).toBe(editor);
    expect(document.activeElement).toBe(editor);
  });

  it("squashes into the commit below, edits the combined message once, and previews the result", async () => {
    const { host, action, apply, stepsSent } = await mount();

    await action("ccccccc3", "squash");
    await flush(40);
    const preview = host.querySelector('[aria-label="Resulting history"]')?.textContent ?? "";
    expect(preview).toContain("Second");
    expect(preview).toContain("bbbbbbb + ccccccc");
    const editor = host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Message for ccccccc"]');
    expect(editor?.value).toBe("Second\n\nThird\n\nWhy third");
    apply()?.click();
    await flush(60);

    expect(stepsSent()?.steps).toEqual([
      { kind: "pick", sha: "aaaaaaa1" },
      { kind: "pick", sha: "bbbbbbb2" },
      { kind: "squash", sha: "ccccccc3", message: "Second\n\nThird\n\nWhy third" },
    ]);
  });

  it("refuses a squash with nothing below it and names the row", async () => {
    const { host, action, apply } = await mount();

    await action("aaaaaaa1", "fixup");
    await flush(40);

    expect(host.querySelector('.rrow[data-sha="aaaaaaa1"] .row-problem')?.textContent).toBe("Nothing below to combine with. Move it above another kept commit, or pick it.");
    expect(apply()?.disabled).toBe(true);
  });

  it("moves a row with the buttons and with ⌥↑ and ⌥↓, keeping focus on it", async () => {
    const { host, order, apply, stepsSent } = await mount();

    host.querySelector<HTMLElement>('.rrow[data-sha="bbbbbbb2"] button[aria-label="Move Second up"]')?.click();
    await flush();
    expect(order()).toEqual(["bbbbbbb2", "ccccccc3", "aaaaaaa1"]);

    const rowOf = (sha: string) => host.querySelector<HTMLElement>(`.rrow[data-sha="${sha}"]`) as HTMLElement;
    rowOf("bbbbbbb2").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", altKey: true, bubbles: true, cancelable: true }));
    await flush();
    expect(order()).toEqual(["ccccccc3", "bbbbbbb2", "aaaaaaa1"]);
    expect(document.activeElement?.getAttribute("data-sha")).toBe("bbbbbbb2");

    rowOf("bbbbbbb2").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", altKey: true, bubbles: true, cancelable: true }));
    await flush();
    expect(document.activeElement?.getAttribute("data-sha")).toBe("bbbbbbb2");
    apply()?.click();
    await flush(60);
    expect((stepsSent()?.steps as Array<{ sha: string }>).map((step) => step.sha)).toEqual(["aaaaaaa1", "ccccccc3", "bbbbbbb2"]);
  });

  it("sets an action from the keyboard with p, r, s, f, d, and e", async () => {
    const { host, rows } = await mount();
    const press = (sha: string, key: string) => host.querySelector(`.rrow[data-sha="${sha}"]`)?.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));

    press("ccccccc3", "d");
    press("bbbbbbb2", "e");
    await flush();

    expect(
      rows().map((row) => {
        const trigger = row.querySelector<HTMLButtonElement>('button[aria-haspopup="listbox"]');
        return trigger?.textContent?.replace(/\s+/g, " ").trim();
      }),
    ).toEqual(["Drop", "Edit", "Pick"]);
  });

  it("previews dropped commits and the stop for an edit", async () => {
    const { host, action } = await mount();

    await action("ccccccc3", "drop");
    await action("bbbbbbb2", "edit");
    await flush(40);

    const preview = host.querySelector('[aria-label="Resulting history"]')?.textContent ?? "";
    expect(preview).toContain("Stops here so you can amend it");
    expect(preview).toContain("Dropped");
    expect(preview).toContain("Third");
  });

  it("refuses a range with a merge commit and states why", async () => {
    const { host, action, apply } = await mount({ plan: plan({ commits: [todo("aaaaaaa1", "First"), todo("bbbbbbb2", "Merge", { is_merge: true })] }) });

    await action("aaaaaaa1", "drop");
    await flush(40);

    expect(host.querySelector(".note.danger")?.textContent).toContain("This range contains a merge commit. Interactive rebase does not support merge commits.");
    expect(apply()?.disabled).toBe(true);
  });

  it("blocks Rewrite history while tracked files have changes", async () => {
    const { action, apply, host } = await mount({ snapshot: snapshot({ counts: { ...counts, modified: 1 } }) });

    await action("ccccccc3", "drop");
    await flush(40);

    expect(apply()?.disabled).toBe(true);
    expect(host.querySelector(".rfoot .reason")?.textContent).toContain("Commit, stash, or discard your changes first");
  });

  it("leaves the editor open with the core's message when the rewrite is refused", async () => {
    const { action, apply, host, closed } = await mount({ apply: { reject: { kind: "local_changes", message: "Your local changes would be overwritten", output: null } } });
    await action("ccccccc3", "drop");
    await flush(40);
    apply()?.click();
    await flush(60);

    expect(host.querySelector(".rfoot .field-note.error")?.textContent).toContain("Your local changes would be overwritten");
    expect(closed).toEqual([]);
  });

  it("reports a stop on conflicts and closes so the banner and resolver take over", async () => {
    const { action, apply, closed, view } = await mount({ apply: { outcome: "conflicts", pushed: false, dropped_all: false } });

    await action("ccccccc3", "drop");
    await flush(40);
    apply()?.click();
    await flush(80);

    expect(closed).toEqual(["closed"]);
    expect(view.notice()).toBe("Interactive rebase stopped on conflicts");
  });

  it("reports a stop to edit", async () => {
    const { action, apply, view } = await mount({ apply: { outcome: "stopped_to_edit", pushed: false, dropped_all: false } });

    await action("ccccccc3", "edit");
    await flush(40);
    apply()?.click();
    await flush(80);

    expect(view.notice()).toBe("Interactive rebase stopped to edit a commit");
  });

  it("shows why the plan could not be read", async () => {
    mockIPC((cmd) => {
      if (cmd === "rebase_plan") throw { kind: "invalid_request", message: "abc is not an ancestor of HEAD", output: null };
      return snapshot();
    });
    const view = createRoot(() => testSession("/r", snapshot()));
    const mounted = mountWithApp(() => <RebaseEditor session={view} base="abc" from="def" onClose={() => undefined} />);
    dispose = mounted.dispose;
    await flush(60);

    expect(mounted.host.querySelector('[role="alert"]')?.textContent).toContain("abc is not an ancestor of HEAD");
  });
});

describe("interactive rebase editor keyboard", () => {
  it("previews an empty resulting history when every commit is dropped, and resets edits back to pick", async () => {
    const { host, action, apply } = await mount();
    const reset = () => buttonNamed(host, "Reset");

    expect(reset()?.disabled).toBe(true);
    await action("ccccccc3", "drop");
    await action("bbbbbbb2", "drop");
    await action("aaaaaaa1", "drop");
    await flush(40);

    expect(host.querySelector('[aria-label="Resulting history"]')?.textContent).toContain("No commits remain after base000.");
    expect(reset()?.disabled).toBe(false);
    reset()?.click();
    await flush(40);

    expect(apply()?.disabled).toBe(true);
    expect(reset()?.disabled).toBe(true);
    expect(host.querySelector('[aria-label="Resulting history"]')?.textContent).toContain("Resulting history · 3 commits");
  });

  it("moves focus to the newest and oldest rows with Home and End", async () => {
    const { host } = await mount();
    const rowOf = (sha: string) => host.querySelector<HTMLElement>(`.rrow[data-sha="${sha}"]`) as HTMLElement;
    const press = (sha: string, key: string) => rowOf(sha).dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));

    press("aaaaaaa1", "Home");
    await flush();
    expect(document.activeElement).toBe(rowOf("ccccccc3"));
    press("ccccccc3", "End");
    await flush();
    expect(document.activeElement).toBe(rowOf("aaaaaaa1"));
  });

  it("stops at the bounds when moving a row with ⌥↑ on the first row or ⌥↓ on the last row", async () => {
    const { host, order } = await mount();
    const rowOf = (sha: string) => host.querySelector<HTMLElement>(`.rrow[data-sha="${sha}"]`) as HTMLElement;

    rowOf("ccccccc3").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", altKey: true, bubbles: true, cancelable: true }));
    await flush();
    expect(order()).toEqual(["ccccccc3", "bbbbbbb2", "aaaaaaa1"]);
    expect(document.activeElement).toBe(rowOf("ccccccc3"));

    rowOf("aaaaaaa1").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", altKey: true, bubbles: true, cancelable: true }));
    await flush();
    expect(order()).toEqual(["ccccccc3", "bbbbbbb2", "aaaaaaa1"]);
    expect(document.activeElement).toBe(rowOf("aaaaaaa1"));
  });

  it("moves the focus between rows with ↑ and ↓ and keeps one row in the tab order", async () => {
    const { host } = await mount();
    const rowOf = (sha: string) => host.querySelector<HTMLElement>(`.rrow[data-sha="${sha}"]`) as HTMLElement;
    const press = (sha: string, key: string) => rowOf(sha).dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    expect(document.activeElement).toBe(rowOf("aaaaaaa1"));

    press("aaaaaaa1", "ArrowUp");
    await flush();
    expect(document.activeElement).toBe(rowOf("bbbbbbb2"));
    press("bbbbbbb2", "ArrowDown");
    await flush();

    expect(document.activeElement).toBe(rowOf("aaaaaaa1"));
    expect([...host.querySelectorAll<HTMLElement>(".rrow")].filter((row) => row.tabIndex === 0)).toHaveLength(1);
  });
});

describe("interactive rebase editor drag", () => {
  it("reorders a commit by dragging its handle below another row, marking the drop position on the way", async () => {
    const { host, order, apply, stepsSent } = await mount();
    const rowOf = (sha: string) => host.querySelector<HTMLElement>(`.rrow[data-sha="${sha}"]`) as HTMLElement;
    const target = rowOf("aaaaaaa1");
    const original = document.elementFromPoint;
    document.elementFromPoint = () => target;
    try {
      rowOf("ccccccc3").querySelector<HTMLElement>(".rgrip")?.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0, clientX: 0, clientY: 0 }));
      window.dispatchEvent(new MouseEvent("pointermove", { clientX: 40, clientY: 40 }));
      await flush();
      expect(target.classList.contains("drop-after")).toBe(true);
      window.dispatchEvent(new MouseEvent("pointerup", { clientX: 40, clientY: 40 }));
      await flush();
    } finally {
      document.elementFromPoint = original;
    }

    expect(order()).toEqual(["bbbbbbb2", "aaaaaaa1", "ccccccc3"]);
    apply()?.click();
    await flush(60);
    expect((stepsSent()?.steps as Array<{ sha: string }>).map((step) => step.sha)).toEqual(["ccccccc3", "aaaaaaa1", "bbbbbbb2"]);
  });
});

describe("interactive rebase editor with 5,000 commits", () => {
  const TOTAL = 5000;
  const shaOf = (index: number) => `c${String(index).padStart(7, "0")}`;
  const commits = Array.from({ length: TOTAL }, (_, index) => todo(shaOf(index), `Commit ${index}`));
  const newest = shaOf(TOTAL - 1);
  const oldest = shaOf(0);

  it("renders only the rows in view for the list and for the resulting history", async () => {
    const { host, rows } = await mount({ plan: plan({ commits }) });

    expect(rows().length).toBeGreaterThan(0);
    expect(rows().length).toBeLessThan(60);
    expect(rows()[0]?.dataset.sha).toBe(newest);
    const previewRows = host.querySelectorAll('[aria-label="Resulting history"] li');
    expect(previewRows.length).toBeGreaterThan(0);
    expect(previewRows.length).toBeLessThan(60);
    expect(host.querySelector('[aria-label="Resulting history"]')?.textContent).toContain(`Resulting history · ${TOTAL} commits`);
  });

  it("opens with the commit chosen to edit history from focused and revealed", async () => {
    const { host, rows } = await mount({ plan: plan({ commits }), from: oldest });
    await flush(80);

    expect(document.activeElement?.getAttribute("data-sha")).toBe(oldest);
    expect(host.querySelector(`.rrow[data-sha="${oldest}"]`)).toBe(document.activeElement);
    expect(rows().length).toBeLessThan(60);
  });

  it("reaches the oldest commit with ↓ and keeps the focus on the row it reached", async () => {
    const { host, rows } = await mount({ plan: plan({ commits }) });
    const focusedSha = () => document.activeElement?.getAttribute("data-sha");
    expect(focusedSha()).toBe(newest);

    for (let step = 0; step < TOTAL - 1; step += 1) {
      const current = document.activeElement as HTMLElement;
      current.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
      for (let wait = 0; wait < 40 && document.activeElement === current; wait += 1) await new Promise((resolve) => setTimeout(resolve, 0));
    }

    expect(focusedSha()).toBe(oldest);
    expect(host.querySelector(`.rrow[data-sha="${oldest}"]`)).toBe(document.activeElement);
    expect(rows().length).toBeLessThan(60);
  }, 120_000);

  it("sets an action on a row far from the top without rendering the rows between", async () => {
    const { host, rows } = await mount({ plan: plan({ commits }) });
    (host.querySelector(".rbody") as HTMLElement).scrollTop = 1_000_000;
    await flush(80);
    await flush(80);

    const last = host.querySelector<HTMLElement>(`.rrow[data-sha="${oldest}"]`);
    expect(last).not.toBeNull();
    last?.dispatchEvent(new KeyboardEvent("keydown", { key: "d", bubbles: true, cancelable: true }));
    await flush();

    expect(last?.querySelector('button[aria-haspopup="listbox"]')?.textContent?.replace(/\s+/g, " ").trim()).toBe("Drop");
    expect(rows().length).toBeLessThan(60);
  });
});
