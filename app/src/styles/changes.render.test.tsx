import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { render } from "solid-js/web";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { FileRow } from "../components/FileRow";

const changes = readFileSync(resolve(import.meta.dirname, "changes.css"), "utf8");
let stylesheet: HTMLStyleElement;
let dispose: (() => void) | undefined;

beforeAll(() => {
  stylesheet = document.createElement("style");
  stylesheet.textContent = ["tokens.css", "app.css", "changes.css"].map((name) => readFileSync(resolve(import.meta.dirname, name), "utf8")).join("\n");
  document.head.append(stylesheet);
});

afterAll(() => stylesheet.remove());

afterEach(() => {
  dispose?.();
  dispose = undefined;
  document.body.innerHTML = "";
});

const mount = (view: () => Element) => {
  const host = document.createElement("div");
  document.body.append(host);
  dispose = render(view as never, host);
  return host;
};

const hiddenByOpacity = (element: Element | null, stop: Element | null) => {
  for (let node = element; node !== null && node !== stop; node = node.parentElement) if (getComputedStyle(node).opacity === "0") return true;
  return false;
};

describe("Changes panel styles (S49, S50)", () => {
  it("uses only token colors", () => {
    expect(changes.trim()).not.toBe("");
    expect(changes.match(/#[0-9a-fA-F]{3,8}\b|\b(?:rgb|rgba|hsl|hsla|oklch|lab|lch)\(/g)).toBeNull();
  });

  it("shows the row Stage icon at rest while the other row actions wait for hover or focus", () => {
    const virtual = { index: 0, style: {}, measure: () => undefined };
    const host = mount(() => (
      <ul class="flist">
        <FileRow rowId="r" path="src/a.ts" originalPath={null} status="modified" selected={false} tabStop onFocusRow={() => undefined} virtual={virtual}>
          <span class="acts">
            <button type="button" class="icon-btn dense" aria-label="Open diff" />
          </span>
          <button type="button" class="icon-btn dense row-move" aria-label="Stage" />
        </FileRow>
      </ul>
    ) as Element);

    const row = host.querySelector("li.frow");
    expect(hiddenByOpacity(host.querySelector('[aria-label="Stage"]'), row)).toBe(false);
    expect(hiddenByOpacity(host.querySelector('[aria-label="Open diff"]'), row)).toBe(true);
  });

  it("shows the Unstaged Discard all icon in danger ink and mutes it when disabled", () => {
    const host = mount(() => (
      <div class="lhead">
        <button type="button" class="icon-btn dense danger" aria-label="Discard all"><svg /></button>
        <button type="button" class="icon-btn dense danger" aria-label="Discard all disabled" disabled><svg /></button>
        <span style={{ color: "var(--colors-danger)" }} />
        <span style={{ color: "var(--colors-text-muted)" }} />
      </div>
    ) as Element);

    const [enabled, disabled] = [...host.querySelectorAll("button")];
    const [danger, muted] = [...host.querySelectorAll("span")];
    expect(getComputedStyle(enabled as Element).color).toBe(getComputedStyle(danger as Element).color);
    expect(getComputedStyle(disabled as Element).color).toBe(getComputedStyle(muted as Element).color);
  });

  it("rotates a collapsed folder's chevron by transform", () => {
    const host = mount(() => (
      <div>
        <span class="tree-chev" />
        <span class="tree-chev closed" />
      </div>
    ) as Element);

    const [open, closed] = [...host.querySelectorAll(".tree-chev")];
    expect(getComputedStyle(closed as Element).transform).toBe("rotate(-90deg)");
    expect(getComputedStyle(open as Element).transform).not.toBe("rotate(-90deg)");
  });

  it("keeps the summary on one line", () => {
    const host = mount(() => (
      <label class="input summary-field">
        <input type="text" aria-label="Summary" />
      </label>
    ) as Element);

    const style = getComputedStyle(host.querySelector("input") as Element);
    expect(style.whiteSpace).toBe("nowrap");
    expect(style.textOverflow).toBe("ellipsis");
  });

  it("allows composer fields to shrink inside a narrow inspector while busy controls stay available", () => {
    const host = mount(() => (
      <div class="composer">
        <div class="composer-panel">
          <label class="input summary-field"><input aria-label="Summary" /><span class="field-tools"><span class="count">72</span><span class="field-busy-text">Generating…</span><button class="icon-btn" aria-label="Cancel generating" /></span></label>
          <span class="input area"><textarea aria-label="Description" /></span>
        </div>
      </div>
    ) as Element);
    expect(getComputedStyle(host.querySelector(".composer") as Element).gridTemplateColumns).toBe("minmax(0, 1fr)");
    for (const field of host.querySelectorAll(".input")) expect(getComputedStyle(field).minWidth).toBe("0px");
    expect(getComputedStyle(host.querySelector(".field-tools") as Element).flexShrink).toBe("0");
  });

  it("keeps hidden row actions out of flow at rest and returns them to flow without overlap on hover, focus, or selection", () => {
    const virtual = { index: 0, style: {}, measure: () => undefined };
    const host = mount(() => (
      <ul class="flist">
        <FileRow rowId="r" path="src/deep/path/component.tsx" originalPath={null} status="modified" selected={false} meter={{ staged: 3, total: 12 }} tabStop onFocusRow={() => undefined} virtual={virtual}>
          <span class="acts">
            <button type="button" class="icon-btn dense" aria-label="Open diff" />
          </span>
          <button type="button" class="icon-btn dense row-move" aria-label="Stage" />
        </FileRow>
      </ul>
    ) as Element);

    const row = host.querySelector("li.frow") as Element;
    const acts = host.querySelector(".acts") as Element;
    const meterText = host.querySelector(".line-meter-text") as Element;
    expect(getComputedStyle(row).overflow).toBe("hidden");
    expect(getComputedStyle(acts).position).toBe("absolute");
    expect(getComputedStyle(acts).opacity).toBe("0");
    expect(getComputedStyle(acts).pointerEvents).toBe("none");
    expect(getComputedStyle(meterText).whiteSpace).toBe("nowrap");
    expect(changes).toMatch(/\.frow:focus-within \.acts[\s\S]*?position:\s*static;/);
    expect(changes).toMatch(/\.frow:hover \.acts[\s\S]*?position:\s*static;/);
    expect(changes).toMatch(/\.frow\.sel \.acts[\s\S]*?position:\s*static;/);
  });

  it("docks a compact scrollable composer with underline tabs and wrapping chip rows for 320x600 inspectors", () => {
    const host = mount(() => (
      <aside class="panel inspector changes">
        <div class="ihead changes-head"><h2>Changes</h2></div>
        <div class="ilist" />
        <div class="composer">
          <div class="composer-tabs">
            <button type="button" class="composer-tab on">Commit</button>
            <button type="button" class="composer-tab">Stash</button>
          </div>
          <div class="composer-panel">
            <label class="input summary-field"><input aria-label="Summary" /></label>
            <span class="input area"><textarea aria-label="Description" /></span>
            <div class="composer-row"><button type="button" class="chip-toggle">Amend</button></div>
          </div>
        </div>
      </aside>
    ) as Element);

    const composer = getComputedStyle(host.querySelector(".composer") as Element);
    expect(composer.marginTop).toMatch(/^0(px)?$/);
    expect(composer.borderRadius).toMatch(/^0(px)?$/);
    expect(composer.borderTopWidth).toBe("1px");
    expect(composer.overflowY).toBe("auto");
    expect(composer.maxHeight).toBe("260px");
    expect(getComputedStyle(host.querySelector(".composer-tab.on") as Element).boxShadow).toBe("none");
    expect(getComputedStyle(host.querySelector(".composer-row") as Element).flexWrap).toBe("wrap");
    expect(getComputedStyle(host.querySelector(".composer .input.area") as Element).display).toBe("flex");
    expect(getComputedStyle(host.querySelector(".composer .input.area") as Element).minHeight).toBe("48px");
  });

  it("flattens commit inspector metadata rows without boxed shadow", () => {
    const host = mount(() => (
      <aside class="panel inspector commit-inspector">
        <div class="ilist commit-body">
          <div class="cmeta">
            <div class="mrow"><span class="k">Author</span><span class="v">Ada</span></div>
          </div>
        </div>
        <div class="activity note-line">Select a file</div>
      </aside>
    ) as Element);

    expect(getComputedStyle(host.querySelector(".cmeta") as Element).boxShadow).toBe("none");
    expect(getComputedStyle(host.querySelector(".note-line") as Element).borderTopWidth).toBe("1px");
  });
});
