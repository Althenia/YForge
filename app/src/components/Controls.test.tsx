import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createSignal, onMount, Show, type JSX } from "solid-js";
import { render } from "solid-js/web";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ActionMenu } from "./ActionMenu";
import { DialogFrame } from "./DialogFrame";
import { Popover } from "./Popover";
import { ToolButton } from "./ToolButton";
import { tip, TooltipHost } from "./Tooltip";
import { flush } from "./testkit";

let dispose: (() => void) | undefined;

afterEach(() => {
  vi.useRealTimers();
  dispose?.();
  dispose = undefined;
  document.body.innerHTML = "";
});

function mount(view: () => JSX.Element) {
  const host = document.createElement("div");
  document.body.append(host);
  dispose = render(view, host);
  return host;
}

describe("DialogFrame", () => {
  it("renders a labelled modal dialog with a sticky header close control and suppresses native context menus", () => {
    const escaped: number[] = [];
    const host = mount(() => (
      <DialogFrame title="Create branch" onEscape={() => escaped.push(1)}>
        <p class="field-note">Body copy</p>
        <div class="foot">
          <button type="button" class="btn">
            Cancel
          </button>
        </div>
      </DialogFrame>
    ));

    const dialog = host.querySelector<HTMLElement>('[role="dialog"]');
    const heading = host.querySelector<HTMLElement>(".dialog-head h3");
    const close = host.querySelector<HTMLButtonElement>(".dialog-head .dialog-close");

    expect(dialog?.getAttribute("aria-modal")).toBe("true");
    expect(dialog?.getAttribute("aria-labelledby")).toBe(heading?.id);
    expect(heading?.textContent).toBe("Create branch");
    expect(close?.getAttribute("aria-label")).toBe("Close");
    expect(close?.getAttribute("data-tip")).toBe("Close");
    expect(close?.getAttribute("data-shortcut")).toBe("Esc");

    const ctx = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
    dialog?.dispatchEvent(ctx);
    expect(ctx.defaultPrevented).toBe(true);

    close?.click();
    expect(escaped).toEqual([1]);
  });

  it("focuses a safe non-danger control on mount when no child takes focus, and restores opener focus on close", () => {
    const opener = document.createElement("button");
    opener.textContent = "Open";
    document.body.append(opener);
    opener.focus();

    const [open, setOpen] = createSignal(true);
    const host = mount(() => (
      <Show when={open()}>
        <DialogFrame title="Delete branch" onEscape={() => setOpen(false)}>
          <div class="foot">
            <button type="button" class="btn danger">
              Delete
            </button>
            <button type="button" class="btn">
              Cancel
            </button>
          </div>
        </DialogFrame>
      </Show>
    ));

    const cancel = [...host.querySelectorAll<HTMLButtonElement>(".foot button")].find((b) => b.textContent === "Cancel");
    expect(document.activeElement).toBe(cancel);

    host.querySelector<HTMLElement>('[role="dialog"]')?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(open()).toBe(false);
    expect(document.activeElement).toBe(opener);
  });

  it("preserves explicit child focus set in child onMount", () => {
    function ChildForm() {
      let input: HTMLInputElement | undefined;
      onMount(() => input?.focus());
      return <input ref={input} aria-label="Branch name" />;
    }

    const host = mount(() => (
      <DialogFrame title="New branch" onEscape={() => undefined}>
        <ChildForm />
      </DialogFrame>
    ));

    expect(document.activeElement).toBe(host.querySelector('input[aria-label="Branch name"]'));
  });
});

describe("ActionMenu", () => {
  it("supports arrow wrap, Home, End, Escape focus restoration, Tab close, and blocks native contextmenu", async () => {
    const ran: string[] = [];
    const [open, setOpen] = createSignal(false);
    const host = mount(() => (
      <ActionMenu
        label="Branch actions"
        open={open()}
        onOpenChange={setOpen}
        items={[
          { label: "Fetch", icon: "fetch", onSelect: () => ran.push("fetch") },
          { label: "Push", icon: "push", onSelect: () => ran.push("push") },
          { label: "Delete", icon: "trash", danger: true, onSelect: () => ran.push("delete") },
        ]}
      />
    ));

    const trigger = host.querySelector<HTMLButtonElement>('button[aria-haspopup="menu"]');
    trigger?.click();
    await flush();

    const menu = host.querySelector<HTMLElement>('[role="menu"]');
    const items = [...host.querySelectorAll<HTMLElement>('[role="menuitem"]')];
    expect(items).toHaveLength(3);
    expect(items[2]?.classList.contains("danger")).toBe(true);
    expect(document.activeElement).toBe(items[0]);

    const ctx = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
    menu?.dispatchEvent(ctx);
    expect(ctx.defaultPrevented).toBe(true);

    menu?.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true }));
    expect(document.activeElement).toBe(items[2]);

    menu?.dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true }));
    expect(document.activeElement).toBe(items[0]);

    menu?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }));
    expect(document.activeElement).toBe(items[2]);

    menu?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(open()).toBe(false);
    expect(document.activeElement).toBe(trigger);

    trigger?.click();
    await flush();
    host.querySelectorAll<HTMLElement>('[role="menuitem"]')[1]?.click();
    expect(ran).toEqual(["push"]);
    expect(open()).toBe(false);
  });
});

describe("Popover", () => {
  it("focuses a safe non-danger control when no input exists, blocks native contextmenu, and restores opener focus", () => {
    const opener = document.createElement("button");
    opener.textContent = "Trigger";
    document.body.append(opener);
    opener.focus();

    const [open, setOpen] = createSignal(true);
    const host = mount(() => (
      <Show when={open()}>
        <Popover anchor={{ left: 20, top: 30 }} label="Quick actions" onClose={() => setOpen(false)}>
          <button type="button" class="btn danger">
            Discard
          </button>
          <button type="button" class="btn">
            Keep
          </button>
        </Popover>
      </Show>
    ));

    const pop = host.querySelector<HTMLElement>(".popover");
    const keep = [...host.querySelectorAll<HTMLButtonElement>(".popover button")].find((b) => b.textContent === "Keep");
    expect(document.activeElement).toBe(keep);

    const ctx = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
    pop?.dispatchEvent(ctx);
    expect(ctx.defaultPrevented).toBe(true);

    pop?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(open()).toBe(false);
    expect(document.activeElement).toBe(opener);
  });
});

describe("ToolButton and TooltipHost", () => {
  it("blocks clicks when disabled with a reason and surfaces action + reason via tip", () => {
    const ran: number[] = [];
    const host = mount(() => (
      <>
        <ToolButton action="Stage file" icon="plus" reason={undefined} onRun={() => ran.push(1)} />
        <ToolButton action="Open in editor" icon="edit" reason="No editor configured" row onRun={() => ran.push(2)} />
      </>
    ));

    const [enabled, disabled] = [...host.querySelectorAll<HTMLButtonElement>("button.icon-btn.dense")];
    expect(enabled?.getAttribute("tabindex")).toBeNull();
    expect(disabled?.getAttribute("tabindex")).toBe("-1");
    expect(disabled?.getAttribute("aria-disabled")).toBe("true");
    expect(disabled?.getAttribute("data-tip")).toBe("Open in editor. No editor configured");

    enabled?.click();
    disabled?.click();
    expect(ran).toEqual([1]);
  });

  it("does not render an empty tooltip when data-tip is blank, and shows/hides on keyboard focus and Escape", async () => {
    const host = mount(() => (
      <>
        <button type="button" data-tip="">
          Blank
        </button>
        <button type="button" {...tip("Refresh", "⌘R")}>
          Refresh
        </button>
        <TooltipHost />
      </>
    ));

    const [blank, refresh] = [...host.querySelectorAll<HTMLButtonElement>("button")];
    blank?.focus();
    await flush();
    expect(host.querySelector('[role="tooltip"]')).toBeNull();

    refresh?.focus();
    await flush();
    expect(host.querySelector('[role="tooltip"]')?.textContent).toBe("Refresh⌘R");

    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await flush();
    expect(host.querySelector('[role="tooltip"]')).toBeNull();
  });
});

describe("controls.css v4 visual, focus, and reduced-motion contract", () => {
  const css = readFileSync(resolve(__dirname, "../styles/controls.css"), "utf8");

  it("restores S6 focus rings on menu items and select options and adds S6 selection-edge bar", () => {
    expect(css).toContain(".select-option:focus-visible");
    expect(css).toContain(".menu .item:focus-visible");
    expect(css).toMatch(/\.select-option:focus-visible\s*\{[^}]*outline:\s*var\(--controls-focus-ring\)\s+solid\s+var\(--colors-focus\)/);
    expect(css).toMatch(/\.select-option\[aria-selected="true"\]\s*\{[^}]*var\(--colors-selection-edge\)/);
    expect(css).not.toMatch(/\.select-option:focus-visible\s*\{[^}]*outline:\s*0/);
  });

  it("covers disabled states for buttons, icon buttons, menus, and selects", () => {
    expect(css).toContain('.icon-btn[aria-disabled="true"]');
    expect(css).toContain('.menu .item[aria-disabled="true"]');
    expect(css).toContain('.select-option[aria-disabled="true"]');
    expect(css).toContain(".select-trigger:disabled");
  });

  it("respects prefers-reduced-motion across overlays and shared controls without touching shell layout or tokens", () => {
    expect(css).toContain("@media (prefers-reduced-motion: reduce)");
    const reduced = css.slice(css.indexOf("@media (prefers-reduced-motion: reduce)"));
    expect(reduced).toContain(".dialog");
    expect(reduced).toContain(".menu");
    expect(reduced).toContain(".popover");
    expect(reduced).toContain(".tooltip");
    expect(reduced).toContain(".select-list");
    expect(reduced).toContain("animation: none");
    expect(reduced).toContain("transition: none");

    expect(css).not.toMatch(/(^|\n)\s*(:root|body|\.app|\.workspace|\.sidebar|\.toolbar)\s*\{/);
  });
});
