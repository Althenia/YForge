import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it } from "vitest";
import type { AiFeatureSummary } from "../ipc/bindings/AiFeatureSummary";
import type { ProviderStatus } from "../ipc/bindings/ProviderStatus";
import type { ProviderSummary } from "../ipc/bindings/ProviderSummary";
import { AiSettings } from "./AiSettings";
import { buttonNamed, flush, mountWithApp, type } from "./testkit";

let dispose: (() => void) | undefined;

afterEach(async () => {
  dispose?.();
  dispose = undefined;
  await flush();
  document.body.innerHTML = "";
  clearMocks();
});

const summary = (id: string, overrides: Partial<ProviderSummary["config"]> = {}, status: ProviderStatus = { kind: "ready" }): ProviderSummary => ({
  config: { id, kind: "claude", auth_mode: "api_key", name: "Claude", base_url: null, has_api_key: false, created_at: 1, ...overrides },
  status,
});

type Call = { cmd: string; args: Record<string, unknown> };

const featureList = (overrides: Partial<AiFeatureSummary>[] = []): AiFeatureSummary[] =>
  (["generate_commit", "recompose", "conflict_fix"] as const).map((feature, index) => ({
    feature,
    config: null,
    enabled: false,
    available: false,
    default_prompt_template: `Default ${feature} prompt with {context}`,
    ...overrides[index],
  }));

async function mount(initial: ProviderSummary[], respond: (call: Call) => unknown = () => undefined, features: AiFeatureSummary[] = featureList()) {
  const calls: Call[] = [];
  let list = initial;
  mockIPC(
    (cmd, args) => {
      const call = { cmd, args: (args ?? {}) as Record<string, unknown> };
      calls.push(call);
      if (cmd === "ai_providers_list") return list;
      if (cmd === "ai_feature_config_list") return features;
      if (cmd === "ai_models") return [{ id: "sonnet", display_name: "Claude Sonnet" }];
      const custom = respond(call);
      if (custom !== undefined) {
        if (cmd === "ai_provider_add") list = [...list, custom as ProviderSummary];
        return custom;
      }
      return null;
    },
    { shouldMockEvents: true },
  );
  const view = mountWithApp(() => <AiSettings />);
  dispose = view.dispose;
  await flush(40);
  return { ...view, calls, setList: (next: ProviderSummary[]) => (list = next) };
}

const dialog = () => document.querySelector<HTMLElement>('[role="dialog"]');

describe("AI providers", () => {
  it("states what is sent, and lists each provider with its status word and no model or active marker", async () => {
    const { host } = await mount([
      summary("p1", { name: "Claude Code" }, { kind: "ready" }),
      summary("p2", { kind: "openrouter", name: "OpenRouter", has_api_key: true }, { kind: "key_rejected" }),
    ]);

    expect(host.querySelector(".privacy-notice")?.textContent).toContain("Repository content is sent only when you run an AI action");
    expect(host.querySelector(".privacy-notice")?.textContent).toContain("Files named .env*");
    const storage = host.querySelector(".privacy-notice")?.textContent ?? "";
    expect(storage).toContain("stored unencrypted in YForge's database");
    expect(storage).toContain("anyone who can read the database or its backups can read them");
    expect(storage).toContain("never shows a saved secret again");
    expect(storage).toContain("reads Claude Code's sign-in from the macOS Keychain without changing it");
    expect(storage).toContain("keeps its own copy of a token it reconnects or refreshes in its database");
    expect(storage).not.toContain("never reads");
    expect(storage).not.toContain("never in YForge's database");
    const rows = [...host.querySelectorAll(".provider-row")];
    expect(rows).toHaveLength(2);
    expect(rows[0]?.textContent).toContain("Ready");
    expect(rows[0]?.textContent).not.toContain("Active");
    expect(rows[1]?.textContent).toContain("Key rejected");
    expect(rows[1]?.textContent).not.toContain("default model");
    expect(buttonNamed(rows[0] as HTMLElement, "Use")).toBeUndefined();
  });

  it("says there are no providers and that Git works without one", async () => {
    const { host } = await mount([]);
    expect(host.textContent).toContain("No providers yet");
    expect(host.textContent).toContain("Every Git workflow works without a provider");
  });

  it("offers the four provider kinds as cards in the add dialog", async () => {
    const { host } = await mount([]);

    buttonNamed(host, "Add provider")?.click();
    await flush();

    const cards = [...(dialog()?.querySelectorAll(".provider-card") ?? [])].map((card) => card.querySelector(".provider-card-title")?.textContent);
    expect(cards).toEqual(["ChatGPT", "Claude", "OpenRouter", "OpenAI-compatible"]);
  });

  it("explains that the add dialog sends repository content only for AI actions", async () => {
    const { host } = await mount([]);

    buttonNamed(host, "Add provider")?.click();
    await flush();

    expect(dialog()?.textContent).toContain("Repository content is sent only when you run an AI action.");
    expect(dialog()?.textContent).not.toContain("choose one to use");
  });

  it("validates an OpenAI-compatible endpoint, then adds it with the trimmed key and moves to its panel", async () => {
    const added = summary("p9", { kind: "openai_compatible", name: "Local", base_url: "http://localhost:11434/v1", has_api_key: true });
    const { host, calls } = await mount([], (call) => (call.cmd === "ai_provider_add" ? added : undefined));
    buttonNamed(host, "Add provider")?.click();
    await flush();
    ([...document.querySelectorAll<HTMLElement>(".provider-card")].find((card) => card.textContent?.includes("OpenAI-compatible")))?.click();
    await flush();

    type(dialog()?.querySelector('input[aria-label="Name"]'), "Local");
    type(dialog()?.querySelector('input[aria-label="Base URL"]'), "http://example.com/v1");
    type(dialog()?.querySelector('input[aria-label="API key"]'), " sk-test ");
    buttonNamed(dialog() as HTMLElement, "Add provider")?.click();
    await flush();
    expect(dialog()?.textContent).toContain("http is only accepted for localhost; use https for remote endpoints");
    expect(calls.some((call) => call.cmd === "ai_provider_add")).toBe(false);

    type(dialog()?.querySelector('input[aria-label="Base URL"]'), "http://localhost:11434/v1");
    buttonNamed(dialog() as HTMLElement, "Add provider")?.click();
    await flush(60);

    expect(calls.find((call) => call.cmd === "ai_provider_add")?.args).toEqual({ input: { kind: "openai_compatible", auth_mode: "api_key", name: "Local", base_url: "http://localhost:11434/v1", api_key: "sk-test" } });
    expect(dialog()?.textContent).toContain("Key saved in the YForge database (unencrypted)");
    expect(dialog()?.querySelector('input[aria-label="API key"]')).toBeNull();
  });

  it("never shows a saved key again: Replace reveals an empty field, Clear sends a clear change", async () => {
    const { host, calls } = await mount([summary("p2", { kind: "openrouter", name: "OpenRouter", has_api_key: true })], (call) => (call.cmd === "ai_provider_update" ? summary("p2", { kind: "openrouter", name: "OpenRouter" }, { kind: "key_missing" }) : undefined));
    host.querySelector<HTMLElement>('[aria-label="Edit OpenRouter"]')?.click();
    await flush(60);

    expect(dialog()?.querySelector('input[aria-label="API key"]')).toBeNull();
    buttonNamed(dialog() as HTMLElement, "Replace")?.click();
    await flush();
    expect((dialog()?.querySelector('input[aria-label="API key"]') as HTMLInputElement).value).toBe("");
    buttonNamed(dialog() as HTMLElement, "Keep the saved key")?.click();
    await flush();
    buttonNamed(dialog() as HTMLElement, "Clear")?.click();
    await flush();
    buttonNamed(dialog() as HTMLElement, "Save changes")?.click();
    await flush();
    expect(dialog()?.textContent).toContain("OpenRouter needs an API key");

    buttonNamed(dialog() as HTMLElement, "Keep it")?.click();
    await flush();
    type(dialog()?.querySelector('input[aria-label="Name"]'), "OR main");
    buttonNamed(dialog() as HTMLElement, "Save changes")?.click();
    await flush(60);
    expect(calls.find((call) => call.cmd === "ai_provider_update")?.args).toEqual({ update: { id: "p2", auth_mode: "api_key", name: "OR main", api_key: { kind: "keep" } } });
  });

  it("offers a key or a subscription for the two subscription kinds, and shows the Claude Code sign-in note", async () => {
    const { host } = await mount([summary("p3", { kind: "claude", name: "Claude", auth_mode: "subscription" }, { kind: "ready" })]);
    host.querySelector<HTMLElement>('[aria-label="Edit Claude"]')?.click();
    await flush(60);

    expect(dialog()?.textContent).toContain("YForge reads your Claude Code sign-in");
    expect(buttonNamed(dialog() as HTMLElement, "API key")).toBeTruthy();
    expect(buttonNamed(dialog() as HTMLElement, "Subscription")).toBeTruthy();
  });

  it("signs a ChatGPT provider in by device code, showing the URL and code of its own operation, and cancels through the operation id", async () => {
    let release: (status: ProviderStatus) => void = () => undefined;
    const { host, calls } = await mount([summary("p3", { kind: "chatgpt", name: "ChatGPT", auth_mode: "subscription" }, { kind: "signed_out" })], (call) => {
      if (call.cmd === "ai_sign_in") return new Promise<ProviderStatus>((resolve) => (release = resolve));
      return undefined;
    });
    host.querySelector<HTMLElement>('[aria-label="Edit ChatGPT"]')?.click();
    await flush(60);

    expect(buttonNamed(dialog() as HTMLElement, "Sign in with browser")).toBeDefined();
    buttonNamed(dialog() as HTMLElement, "No browser? Use a code")?.click();
    await flush();
    const signIn = calls.find((call) => call.cmd === "ai_sign_in");
    expect(signIn?.args).toMatchObject({ provider: "p3", method: "device_code" });
    await emit("ai-sign-in", { operation: signIn?.args.id, provider: "p3", stage: { kind: "device_code", url: "https://auth.openai.com/codex/device", code: "AB12-CD34" } });
    await flush();
    expect(dialog()?.textContent).toContain("https://auth.openai.com/codex/device");
    expect(dialog()?.textContent).toContain("AB12-CD34");
    expect(dialog()?.querySelectorAll(".copy-row button")).toHaveLength(2);

    buttonNamed(dialog() as HTMLElement, "Cancel sign-in")?.click();
    await flush();
    expect(calls.find((call) => call.cmd === "operation_cancel")?.args).toEqual({ id: signIn?.args.id });
    release({ kind: "signed_out" });
  });

  it("offers a browser sign-in but no device code for Claude, and both for ChatGPT", async () => {
    const claude = await mount([summary("p1", { kind: "claude", name: "Claude", auth_mode: "subscription" }, { kind: "signed_out" })]);
    claude.host.querySelector<HTMLElement>('[aria-label="Edit Claude"]')?.click();
    await flush(60);

    expect(buttonNamed(dialog() as HTMLElement, "Read Claude Code sign-in")).toBeDefined();
    expect(buttonNamed(dialog() as HTMLElement, "No browser? Use a code")).toBeUndefined();
    claude.dispose();
    await flush();

    const chatgpt = await mount([summary("p1", { kind: "chatgpt", name: "ChatGPT", auth_mode: "subscription" }, { kind: "signed_out" })]);
    chatgpt.host.querySelector<HTMLElement>('[aria-label="Edit ChatGPT"]')?.click();
    await flush(60);

    expect(buttonNamed(dialog() as HTMLElement, "Sign in with browser")).toBeDefined();
    expect(buttonNamed(dialog() as HTMLElement, "No browser? Use a code")).toBeDefined();
    chatgpt.dispose();
  });

  it("shows Reconnect and Sign out for a ready subscription provider, and Sign out calls ai_provider_sign_out", async () => {
    const { host, calls } = await mount([summary("p1", { kind: "chatgpt", name: "ChatGPT", auth_mode: "subscription" }, { kind: "ready" })], (call) =>
      call.cmd === "ai_provider_sign_out" ? { kind: "signed_out" } : undefined,
    );
    host.querySelector<HTMLElement>('[aria-label="Edit ChatGPT"]')?.click();
    await flush(60);

    expect(buttonNamed(dialog() as HTMLElement, "Reconnect in browser")).toBeDefined();
    expect(buttonNamed(dialog() as HTMLElement, "Use a code")).toBeDefined();
    buttonNamed(dialog() as HTMLElement, "Sign out")?.click();
    await flush(60);

    expect(calls.find((call) => call.cmd === "ai_provider_sign_out")?.args).toEqual({ id: "p1" });
  });

  it("shows Refresh Claude Code sign-in and Sign out for a ready Claude subscription", async () => {
    const { host } = await mount([summary("p1", { kind: "claude", name: "Claude", auth_mode: "subscription" }, { kind: "ready" })]);
    host.querySelector<HTMLElement>('[aria-label="Edit Claude"]')?.click();
    await flush(60);

    expect(buttonNamed(dialog() as HTMLElement, "Refresh Claude Code sign-in")).toBeDefined();
    expect(buttonNamed(dialog() as HTMLElement, "Sign out")).toBeDefined();
  });

  it("offers no model choice in the provider dialog, because each feature chooses its own", async () => {
    const { host, calls } = await mount([summary("p1", { name: "Claude" }, { kind: "ready" })]);
    host.querySelector<HTMLElement>('[aria-label="Edit Claude"]')?.click();
    await flush(60);

    expect(dialog()?.querySelector('[aria-label="Model"]')).toBeNull();
    expect(buttonNamed(dialog() as HTMLElement, "Load models")).toBeUndefined();
    expect(buttonNamed(dialog() as HTMLElement, "Use this provider")).toBeUndefined();
    expect(calls.some((call) => call.cmd === "ai_models")).toBe(false);
  });

  it("names the stored sign-in token, not an unchanged Mac, when a subscription provider with no API key is removed", async () => {
    const { host, calls } = await mount([summary("p3", { kind: "claude", name: "Claude", auth_mode: "subscription", has_api_key: false }, { kind: "ready" })]);

    host.querySelector<HTMLElement>('[aria-label="Remove Claude"]')?.click();
    await flush();
    const confirm = document.querySelector('[role="alertdialog"]');

    expect(confirm?.textContent).toContain("Any saved API key or sign-in token is deleted from the YForge database. Claude Code's own sign-in is not changed.");
    expect(confirm?.textContent).not.toContain("Nothing else on this Mac changes");
    expect(calls.some((call) => call.cmd === "ai_provider_remove")).toBe(false);
  });

  it("confirms before removing a provider and names the database consequence", async () => {
    const { host, calls } = await mount([summary("p2", { kind: "openrouter", name: "OpenRouter", has_api_key: true })]);

    host.querySelector<HTMLElement>('[aria-label="Remove OpenRouter"]')?.click();
    await flush();
    const confirm = document.querySelector('[role="alertdialog"]');
    expect(confirm?.textContent).toContain("Any saved API key or sign-in token is deleted from the YForge database. Claude Code's own sign-in is not changed.");
    expect(calls.some((call) => call.cmd === "ai_provider_remove")).toBe(false);
    buttonNamed(confirm as HTMLElement, "Remove provider")?.click();
    await flush();

    expect(calls.find((call) => call.cmd === "ai_provider_remove")?.args).toEqual({ id: "p2" });
  });

  it("names the tools that pause when their provider is removed", async () => {
    const used = featureList([{ config: { feature: "generate_commit", provider_id: "p2", model_id: "m", prompt_template: "{context}" }, enabled: true, available: true }]);
    const { host } = await mount([summary("p2", { kind: "openrouter", name: "OpenRouter", has_api_key: true })], () => undefined, used);

    host.querySelector<HTMLElement>('[aria-label="Remove OpenRouter"]')?.click();
    await flush();

    expect(document.querySelector('[role="alertdialog"]')?.textContent).toContain("It is set up for Generate commit message, so that tool pauses until you choose a replacement.");
  });
});

describe("reconnecting an existing provider", () => {
  it("checks a replacement key in place and surfaces failure without reloading models", async () => {
    const { host, calls } = await mount([summary("p1", { kind: "openrouter", name: "OpenRouter", has_api_key: true })], ({ cmd }) =>
      cmd === "ai_reconnect_key" ? Promise.reject({ kind: "ai_auth_required", message: "Replacement rejected" }) : undefined,
    );
    const opener = host.querySelector<HTMLButtonElement>('button[aria-label="Reconnect OpenRouter"]')!;
    opener.focus();
    opener.click();
    await flush();
    expect(document.activeElement).toBe(dialog());
    const input = dialog()?.querySelector<HTMLInputElement>('input[aria-label="Replacement API key"]');
    type(input, "temporary-fixture-key");
    buttonNamed(dialog()!, "Reconnect")!.click();
    await flush(70);
    expect(dialog()?.querySelector('[role="alert"]')?.textContent).toContain("Replacement rejected");
    expect(host.querySelector(".provider-row")?.textContent).toContain("Ready");
    expect(calls.filter((call) => ["ai_reconnect_key", "ai_models", "ai_provider_add", "ai_provider_update"].includes(call.cmd)))
      .toEqual([{ cmd: "ai_reconnect_key", args: { provider: "p1", id: expect.any(String), key: "temporary-fixture-key" } }]);
    dialog()!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(dialog()).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it("opens the existing subscription reauthorization flow on the same provider record", async () => {
    const { host, calls } = await mount([summary("p1", { kind: "chatgpt", name: "ChatGPT", auth_mode: "subscription" }, { kind: "expired" })],
      ({ cmd }) => cmd === "ai_sign_in" ? { kind: "ready" } : undefined);
    expect(host.querySelector(".provider-row")?.textContent).toContain("Expired");
    host.querySelector<HTMLButtonElement>('button[aria-label="Reconnect ChatGPT"]')!.click();
    buttonNamed(dialog()!, "Reconnect in browser")!.click();
    await flush(70);
    const call = calls.find((entry) => entry.cmd === "ai_sign_in");
    expect(call?.args).toMatchObject({ provider: "p1", method: "browser", reconnect: true });
    expect(calls.some((entry) => entry.cmd === "ai_models")).toBe(false);
  });
});
