import { render } from "solid-js/web";
import { afterEach, describe, expect, it } from "vitest";
import type { FileStatus } from "../ipc/bindings/FileStatus";
import { FileRow } from "./FileRow";

let dispose: (() => void) | undefined;
afterEach(() => { dispose?.(); document.body.innerHTML = ""; });

describe("file status icons", () => {
  it.each([
    ["modified", "Modified", "edit"], ["added", "Added", "plus"], ["deleted", "Deleted", "minus"],
    ["renamed", "Renamed", "renamed"], ["copied", "Copied", "copy"], ["type_changed", "Type changed", "type_changed"],
    ["untracked", "Untracked", "untracked"], ["conflicted", "Conflicted", "warning"],
  ])("names %s and renders its icon without a status letter", (status, word, icon) => {
    const host = document.createElement("ul");
    document.body.append(host);
    dispose = render(() => <FileRow rowId="file" path="file.ts" originalPath={null} status={status as FileStatus} selected={false} tabStop onFocusRow={() => undefined} virtual={{ index: 0, measure: () => undefined, style: {} }} />, host);
    const badge = host.querySelector(".badge");
    expect(badge?.getAttribute("aria-label")).toBe(word);
    expect(badge?.getAttribute("data-tip")).toBe(word);
    expect(badge?.querySelector("svg")?.getAttribute("data-icon")).toBe(icon);
    expect(badge?.textContent).toBe("");
    expect(host.querySelector("li")?.getAttribute("aria-label")).toBe(`${word} file.ts`);
  });
});

describe("per-file staged-line meter (S50)", () => {
  it("renders an accessible meter with ratio and text when real counts are provided", () => {
    const host = document.createElement("ul");
    document.body.append(host);
    dispose = render(
      () => (
        <FileRow
          rowId="unstaged:app.css"
          path="app.css"
          originalPath={null}
          status="modified"
          selected={false}
          partial
          meter={{ staged: 3, total: 12 }}
          tabStop
          onFocusRow={() => undefined}
          virtual={{ index: 0, measure: () => undefined, style: {} }}
        />
      ),
      host,
    );
    const meter = host.querySelector('[role="meter"]');
    expect(meter).not.toBeNull();
    expect(meter?.getAttribute("aria-valuemin")).toBe("0");
    expect(meter?.getAttribute("aria-valuemax")).toBe("12");
    expect(meter?.getAttribute("aria-valuenow")).toBe("3");
    expect(meter?.getAttribute("aria-label")).toBe("3 of 12 lines staged");
    expect(meter?.getAttribute("data-tip")).toBe("3 of 12 lines staged");
    expect(meter?.querySelector(".line-meter-text")?.textContent).toBe("3/12");
    expect(meter?.querySelector<HTMLElement>(".line-meter-fill")?.style.transform).toBe("scaleX(0.25)");
    expect(host.querySelector("li")?.getAttribute("aria-label")).toBe("Modified app.css, partially staged, 3 of 12 lines staged");
  });

  it("omits the meter when counts are unavailable or total is zero", () => {
    const host = document.createElement("ul");
    document.body.append(host);
    dispose = render(
      () => (
        <>
          <FileRow rowId="a" path="a.ts" originalPath={null} status="modified" selected={false} tabStop onFocusRow={() => undefined} virtual={{ index: 0, measure: () => undefined, style: {} }} />
          <FileRow rowId="b" path="b.png" originalPath={null} status="modified" selected={false} meter={{ staged: 0, total: 0 }} tabStop={false} onFocusRow={() => undefined} virtual={{ index: 1, measure: () => undefined, style: {} }} />
        </>
      ),
      host,
    );
    expect(host.querySelectorAll('[role="meter"]')).toHaveLength(0);
  });
});
