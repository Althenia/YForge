import { createForm } from "@tanstack/solid-form";
import { createSignal, For, onMount, Show } from "solid-js";
import type { RemoteInfo } from "../ipc/bindings/RemoteInfo";
import { client } from "../ipc/client";
import { removeRemoteCopy } from "../state/confirmCopy";
import { failureNotice } from "../state/errorNotice";
import { remoteProblem } from "../state/settingsModel";
import { ConfirmDialog } from "./ConfirmDialog";
import { DialogFrame } from "./DialogFrame";

export type RemoteDialogState =
  | { kind: "list" }
  | { kind: "view"; name: string }
  | { kind: "edit"; original: string | undefined; name: string; url: string };

function RemoteEditForm(props: {
  initial: { original: string | undefined; name: string; url: string };
  busy: boolean;
  failure: string | undefined;
  onSubmit: (values: { name: string; url: string }) => Promise<void>;
  onCancel: () => void;
}) {
  let nameInput: HTMLInputElement | undefined;
  const form = createForm(() => ({
    defaultValues: { name: props.initial.name, url: props.initial.url },
    validators: {
      onMount: ({ value }) => remoteProblem(value.name, value.url),
      onChange: ({ value }) => remoteProblem(value.name, value.url),
    },
    onSubmit: ({ value }) => props.onSubmit({ name: value.name.trim(), url: value.url.trim() }),
  }));
  const problem = form.useSelector((state) => state.errors[0] as string | undefined);
  const name = form.useSelector((state) => state.values.name);
  const url = form.useSelector((state) => state.values.url);

  onMount(() => {
    nameInput?.focus();
    if (props.initial.original !== undefined) nameInput?.select();
  });

  const isAdd = () => props.initial.original === undefined;

  return (
    <form
      class="entry-form"
      onSubmit={(event) => {
        event.preventDefault();
        if (!props.busy && problem() === undefined) void form.handleSubmit();
      }}
    >
      <label class="field">
        <span class="field-label">Name</span>
        <span class="input">
          <form.Field name="name">
            {(field) => (
              <input
                ref={nameInput}
                type="text"
                aria-label="Remote name"
                placeholder="origin"
                disabled={props.busy}
                value={field().state.value}
                onInput={(event) => field().handleChange(event.currentTarget.value)}
              />
            )}
          </form.Field>
        </span>
      </label>
      <label class="field">
        <span class="field-label">Address</span>
        <span class="input">
          <form.Field name="url">
            {(field) => (
              <input
                type="text"
                aria-label="Remote address"
                placeholder="https://github.com/example/repo.git"
                disabled={props.busy}
                value={field().state.value}
                onInput={(event) => field().handleChange(event.currentTarget.value)}
              />
            )}
          </form.Field>
        </span>
      </label>
      <Show when={url() !== "" && remoteProblem(name() || "x", url())}>
        {(text) => <p class="field-note error">{text()}</p>}
      </Show>
      <Show when={props.failure}>
        {(text) => <p class="field-note error" role="alert">{text()}</p>}
      </Show>
      <div class="hrow">
        <button type="submit" class="btn primary" disabled={props.busy || problem() !== undefined}>
          {isAdd() ? "Add remote" : "Save"}
        </button>
        <button type="button" class="btn" disabled={props.busy} onClick={props.onCancel}>
          Cancel
        </button>
      </div>
    </form>
  );
}

export function RemoteDialogs(props: {
  path: string;
  remotes: readonly RemoteInfo[];
  dialog: RemoteDialogState | undefined;
  pendingRemoval: RemoteInfo | undefined;
  onChangeDialog: (next: RemoteDialogState | undefined) => void;
  onRequestRemoval: (remote: RemoteInfo | undefined) => void;
  onCopyUrl: (url: string) => void;
  onMutated: () => Promise<void>;
}) {
  const [busy, setBusy] = createSignal(false);
  const [failure, setFailure] = createSignal<string | undefined>();

  const close = () => {
    if (busy()) return;
    setFailure(undefined);
    props.onChangeDialog(undefined);
  };

  const viewed = (): RemoteInfo | undefined => {
    const current = props.dialog;
    if (current?.kind !== "view") return undefined;
    return props.remotes.find((remote) => remote.name === current.name);
  };

  const submitEdit = async (values: { name: string; url: string }) => {
    const current = props.dialog;
    if (current?.kind !== "edit" || busy()) return;
    setBusy(true);
    setFailure(undefined);
    try {
      if (current.original === undefined) await client.remoteAdd(props.path, values.name, values.url);
      else await client.remoteEdit(props.path, current.original, values.name, values.url);
      await props.onMutated();
      props.onChangeDialog(undefined);
    } catch (error) {
      setFailure(failureNotice(error));
    } finally {
      setBusy(false);
    }
  };

  const confirmRemoval = async () => {
    const target = props.pendingRemoval;
    props.onRequestRemoval(undefined);
    if (target === undefined || busy()) return;
    setBusy(true);
    setFailure(undefined);
    try {
      await client.remoteRemove(props.path, target.name);
      await props.onMutated();
      const current = props.dialog;
      if (current?.kind === "view" && current.name === target.name) props.onChangeDialog(undefined);
    } catch (error) {
      setFailure(failureNotice(error));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <Show when={props.dialog} keyed>
        {(current) => (
          <>
            <Show when={current.kind === "list"}>
              <DialogFrame title="Remotes" onEscape={close}>
                <div class="dialog-body entry-form">
                  <ul class="remotes">
                    <For each={props.remotes} fallback={<li class="setting-note">No remotes configured.</li>}>
                      {(remote) => (
                        <li>
                          <span class="ref">{remote.name}</span>
                          <span class="remote-url path-line" title={remote.fetch_url}>
                            <bdi dir="ltr">{remote.fetch_url}</bdi>
                          </span>
                          <span class="recent-acts">
                            <button type="button" class="btn sm" onClick={() => props.onCopyUrl(remote.fetch_url)}>
                              Copy URL
                            </button>
                            <button
                              type="button"
                              class="btn sm"
                              onClick={() => {
                                setFailure(undefined);
                                props.onChangeDialog({ kind: "edit", original: remote.name, name: remote.name, url: remote.fetch_url });
                              }}
                            >
                              Edit
                            </button>
                            <button type="button" class="btn sm text-danger" onClick={() => props.onRequestRemoval(remote)}>
                              Remove
                            </button>
                          </span>
                        </li>
                      )}
                    </For>
                  </ul>
                  <Show when={failure()}>
                    {(text) => <p class="field-note error" role="alert">{text()}</p>}
                  </Show>
                  <div class="hrow">
                    <button
                      type="button"
                      class="btn primary"
                      onClick={() => {
                        setFailure(undefined);
                        props.onChangeDialog({ kind: "edit", original: undefined, name: "", url: "" });
                      }}
                    >
                      Add remote…
                    </button>
                    <button type="button" class="btn" onClick={close}>
                      Close
                    </button>
                  </div>
                </div>
              </DialogFrame>
            </Show>
            <Show when={current.kind === "view" && current}>
              {(view) => (
              <DialogFrame title={`Remote ${view().name}`} onEscape={close}>
                <div class="dialog-body entry-form">
                  <Show when={viewed()} fallback={<p class="setting-note">Remote details are unavailable.</p>}>
                    {(remote) => (
                      <dl class="dialog-details">
                        <div class="dialog-detail">
                          <dt>Name</dt>
                          <dd class="ref">{remote().name}</dd>
                        </div>
                        <div class="dialog-detail">
                          <dt>Fetch address</dt>
                          <dd class="path-line">
                            <bdi dir="ltr">{remote().fetch_url}</bdi>
                          </dd>
                        </div>
                        <div class="dialog-detail">
                          <dt>Push address</dt>
                          <dd class="path-line">
                            <bdi dir="ltr">{remote().push_url ?? remote().fetch_url}</bdi>
                          </dd>
                        </div>
                      </dl>
                    )}
                  </Show>
                  <Show when={failure()}>
                    {(text) => <p class="field-note error" role="alert">{text()}</p>}
                  </Show>
                  <div class="hrow">
                    <Show when={viewed()}>
                      {(remote) => (
                        <>
                          <button type="button" class="btn" onClick={() => props.onCopyUrl(remote().fetch_url)}>
                            Copy URL
                          </button>
                          <button
                            type="button"
                            class="btn primary"
                            onClick={() => {
                              setFailure(undefined);
                              props.onChangeDialog({ kind: "edit", original: remote().name, name: remote().name, url: remote().fetch_url });
                            }}
                          >
                            Edit
                          </button>
                          <button type="button" class="btn text-danger" onClick={() => props.onRequestRemoval(remote())}>
                            Remove
                          </button>
                        </>
                      )}
                    </Show>
                    <button type="button" class="btn" onClick={close}>
                      Close
                    </button>
                  </div>
                </div>
              </DialogFrame>
              )}
            </Show>
            <Show when={current.kind === "edit" && current}>
              {(draft) => (
                <DialogFrame title={draft().original === undefined ? "Add remote" : "Edit remote"} onEscape={close}>
                  <RemoteEditForm
                    initial={draft()}
                    busy={busy()}
                    failure={failure()}
                    onSubmit={submitEdit}
                    onCancel={close}
                  />
                </DialogFrame>
              )}
            </Show>
          </>
        )}
      </Show>
      <Show when={props.pendingRemoval} keyed>
        {(target) => (
          <ConfirmDialog
            copy={removeRemoteCopy(target.name, target.fetch_url)}
            onConfirm={() => void confirmRemoval()}
            onCancel={() => props.onRequestRemoval(undefined)}
          />
        )}
      </Show>
    </>
  );
}
