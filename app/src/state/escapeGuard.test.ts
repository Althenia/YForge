import { afterEach, describe, expect, it } from "vitest";
import { installEscapeGuard } from "./escapeGuard";

let cleanup: (() => void) | undefined;

afterEach(() => {
  cleanup?.();
  cleanup = undefined;
  document.body.innerHTML = "";
});

describe("installEscapeGuard", () => {
  it("consumes unhandled Escape on document and inner elements so native window minimize never fires", () => {
    cleanup = installEscapeGuard();
    const button = document.createElement("button");
    document.body.append(button);

    for (const target of [window, document, document.body, button]) {
      const event = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
      target.dispatchEvent(event);
      expect(event.defaultPrevented).toBe(true);
    }
  });

  it("lets inner controls, fields, dropdowns, and dialogs see defaultPrevented === false before consuming Escape", () => {
    cleanup = installEscapeGuard();
    const dialog = document.createElement("div");
    const input = document.createElement("input");
    dialog.append(input);
    document.body.append(dialog);

    const seen: boolean[] = [];
    dialog.addEventListener("keydown", (event) => {
      if (event.key === "Escape") {
        seen.push(event.defaultPrevented);
        event.preventDefault();
      }
    });

    const event = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    input.dispatchEvent(event);
    expect(seen).toEqual([false]);
    expect(event.defaultPrevented).toBe(true);
  });

  it("preserves Cmd-M, modified Escape shortcuts, and IME composition Escape", () => {
    cleanup = installEscapeGuard();

    const cmdM = new KeyboardEvent("keydown", { key: "m", metaKey: true, bubbles: true, cancelable: true });
    document.dispatchEvent(cmdM);
    expect(cmdM.defaultPrevented).toBe(false);

    const cmdEsc = new KeyboardEvent("keydown", { key: "Escape", metaKey: true, bubbles: true, cancelable: true });
    document.dispatchEvent(cmdEsc);
    expect(cmdEsc.defaultPrevented).toBe(false);

    const composingEsc = new KeyboardEvent("keydown", { key: "Escape", isComposing: true, bubbles: true, cancelable: true });
    document.dispatchEvent(composingEsc);
    expect(composingEsc.defaultPrevented).toBe(false);
  });
});
