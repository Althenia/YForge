import { render } from "solid-js/web";
import { afterEach, describe, expect, it } from "vitest";
import { deleteRemoteBranchesCopy, type ConfirmCopy } from "../state/confirmCopy";
import { ConfirmDialog } from "./ConfirmDialog";

let dispose: (() => void) | undefined;

afterEach(() => {
  dispose?.();
  dispose = undefined;
  document.body.innerHTML = "";
});

const names = (count: number) => Array.from({ length: count }, (_, index) => `abc000${index} Commit ${index}`);

function mount(copy: ConfirmCopy, onConfirm: (option: boolean) => void = () => undefined) {
  const host = document.createElement("div");
  document.body.append(host);
  dispose = render(() => <ConfirmDialog copy={copy} onConfirm={onConfirm} onCancel={() => undefined} />, host);
  return host;
}

const base: ConfirmCopy = { title: "Rebase?", consequences: [], names: [], confirmLabel: "Rebase" };

describe("ConfirmDialog name list", () => {
  it("counts the names it does not show from the names it was given", () => {
    const host = mount({ ...base, names: names(20) });

    expect(host.querySelectorAll(".dialog-names li.ref")).toHaveLength(8);
    expect(host.querySelector(".dialog-names li:not(.ref)")?.textContent).toBe("and 12 more");
  });

  it("counts the names it does not show from the true total when the list is only a preview", () => {
    const host = mount({ ...base, names: names(20), total: 5000 });

    expect(host.querySelector(".dialog-names li:not(.ref)")?.textContent).toBe("and 4,992 more");
  });

  it("keeps every target in a large remote deletion visible or reachable by keyboard", () => {
    const refs = Array.from({ length: 12 }, (_, index) => `origin/branch-${index}`);
    const host = mount(deleteRemoteBranchesCopy(refs));
    const list = host.querySelector<HTMLUListElement>(".dialog-names");
    expect([...host.querySelectorAll(".dialog-names li")].map((entry) => entry.textContent)).toEqual(refs);
    document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true }));
    expect(document.activeElement).toBe(list);
  });

  it("applies the true total to the second list too", () => {
    const host = mount({ ...base, names: ["x"], also: { heading: "Left without a name", names: names(20), total: 1500 } });

    expect(host.querySelector(".dialog-names li:not(.ref)")?.textContent).toBe("and 1,492 more");
  });
});

describe("ConfirmDialog option", () => {
  const option = { label: "Also delete tag v1 from origin", checked: true, detail: { on: "origin loses v1.", off: "origin keeps v1." } };
  const checkbox = (host: HTMLElement) => host.querySelector<HTMLInputElement>(".dialog input[type=checkbox]");
  const confirmButton = (host: HTMLElement) => host.querySelector<HTMLButtonElement>(".foot .btn:last-child");

  it("shows no checkbox when the copy has no option", () => {
    expect(checkbox(mount(base))).toBeNull();
  });

  it("starts as the copy says, names the consequence of the current state, and hands the choice to the confirmation", () => {
    const chosen: boolean[] = [];
    const host = mount({ ...base, option }, (value) => chosen.push(value));

    expect(checkbox(host)?.checked).toBe(true);
    expect(host.querySelector("label.check")?.textContent).toContain("Also delete tag v1 from origin");
    expect(host.querySelector(".dialog-option-detail")?.textContent).toBe("origin loses v1.");

    checkbox(host)?.click();
    expect(host.querySelector(".dialog-option-detail")?.textContent).toBe("origin keeps v1.");
    confirmButton(host)?.click();
    expect(chosen).toEqual([false]);
  });

  it("shows the reason instead of the consequence and confirms false when the option is unavailable", () => {
    const chosen: boolean[] = [];
    const host = mount({ ...base, option: { ...option, checked: false, disabledReason: "This repository has no origin remote" } }, (value) => chosen.push(value));

    expect(checkbox(host)?.disabled).toBe(true);
    expect(checkbox(host)?.checked).toBe(false);
    expect(host.querySelector(".dialog-option-detail")?.textContent).toBe("This repository has no origin remote");
    confirmButton(host)?.click();
    expect(chosen).toEqual([false]);
  });
});
