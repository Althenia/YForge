import { createSignal, createUniqueId, For, onMount, Show } from "solid-js";
import { client } from "../ipc/client";
import type { AuthorEditPlan } from "../ipc/bindings/AuthorEditPlan";
import type { RepoSession } from "../state/repoSession";
import { ConfirmDialog } from "./ConfirmDialog";
import { DialogFrame } from "./DialogFrame";

type Identity = { name: string; email: string };

const problemOf = ({ name, email }: Identity): string | undefined => {
  const invalid = /[<>\u0000-\u001f\u007f-\u009f]/u;
  if (name === "" || invalid.test(name)) return "Enter an author name without angle brackets or control characters.";
  if (!/^[^@\s]+@[^@\s]+$/u.test(email) || invalid.test(email)) return "Enter an email address in the form name@example.com.";
  return undefined;
};

export function AuthorEditDialog(props: { session: RepoSession; shas: readonly string[]; onClose: () => void }) {
  const [plan, setPlan] = createSignal<AuthorEditPlan>();
  const [name, setName] = createSignal("");
  const [email, setEmail] = createSignal("");
  const [review, setReview] = createSignal<Identity>();
  const [applying, setApplying] = createSignal(false);
  const [failure, setFailure] = createSignal<string>();
  const nameId = createUniqueId();
  const emailId = createUniqueId();
  let field: HTMLInputElement | undefined;
  const identity = () => ({ name: name().trim(), email: email().trim() });
  const problem = () => problemOf(identity());
  const count = () => `${props.shas.length} ${props.shas.length === 1 ? "commit" : "commits"}`;
  const branch = (preview: AuthorEditPlan) => preview.branch.replace(/^refs\/heads\//u, "");
  const close = () => { if (!applying()) props.onClose(); };

  onMount(() => {
    field?.focus();
    void client.authorEditPreview(props.session.path, props.shas).then(setPlan, (error: unknown) => {
      setFailure(error instanceof Error ? error.message : String(error));
    });
  });

  async function apply(preview: AuthorEditPlan, confirmed: Identity): Promise<void> {
    setReview(undefined);
    setApplying(true);
    setFailure(undefined);
    try {
      const result = await client.authorEditApply(props.session.path, preview, confirmed.name, confirmed.email);
      props.session.inform(`Edited the author of ${count()}. Previous tip saved at ${result.recovery_ref}.`);
      await props.session.refresh();
      props.onClose();
    } catch (error) {
      setFailure(error instanceof Error ? error.message : String(error));
      setPlan(undefined);
    } finally {
      setApplying(false);
    }
  }

  return (
    <Show when={review()} keyed fallback={
      <DialogFrame title={`Edit author of ${count()}`} onEscape={close}>
        <form class="entry-form" noValidate onSubmit={(event) => {
          event.preventDefault();
          if (plan() !== undefined && problem() === undefined && !applying()) setReview(identity());
        }}>
          <Show when={plan()} fallback={<Show when={failure() === undefined}><p class="field-note" role="status">Checking the selected history…</p></Show>}>
            {(preview) => (
              <>
                <p>Branch <strong>{branch(preview())}</strong> · tip <code>{preview().tip.slice(0, 12)}</code></p>
                <ul class="dialog-names scrollable" tabIndex={0} aria-label="Selected commits">
                  <For each={preview().commits}>{(commit) => (
                    <li><code>{commit.sha.slice(0, 12)}</code> {commit.summary} · {commit.author}</li>
                  )}</For>
                </ul>
                <p class="field-note">{preview().descendants.length} other descendants will receive new commit IDs and keep their authors.</p>
                <Show when={preview().descendants.length > 0}>
                  <ul class="dialog-names scrollable" tabIndex={0} aria-label="Other affected descendants">
                    <For each={preview().descendants}>{(commit) => (
                      <li><code>{commit.sha.slice(0, 12)}</code> {commit.summary}</li>
                    )}</For>
                  </ul>
                </Show>
                <p class="field-note">The range is unsigned and unique to this branch according to local refs. Fetch first if your remote-tracking refs may be out of date.</p>
              </>
            )}
          </Show>
          <label class="field" for={nameId}>
            <span class="field-label">Author name</span>
            <span class="input"><input ref={field} id={nameId} value={name()} disabled={applying()} onInput={(event) => setName(event.currentTarget.value)} /></span>
          </label>
          <label class="field" for={emailId}>
            <span class="field-label">Author email</span>
            <span class="input"><input id={emailId} type="email" value={email()} disabled={applying()} onInput={(event) => setEmail(event.currentTarget.value)} /></span>
          </label>
          <Show when={failure()}>{(message) => <p class="field-note error" role="alert">{message()}</p>}</Show>
          <Show when={problem()}>{(message) => <p class="field-note">{message()}</p>}</Show>
          <div class="foot">
            <button type="button" class="btn" disabled={applying()} onClick={close}>Cancel</button>
            <button type="submit" class="btn primary" disabled={plan() === undefined || problem() !== undefined || applying()}>
              {applying() ? "Editing author…" : "Review author change"}
            </button>
          </div>
        </form>
      </DialogFrame>
    }>
      {(confirmed) => <Show when={plan()} keyed>{(preview) => (
        <ConfirmDialog
          copy={{
            title: `Rewrite author of ${count()}?`,
            warning: true,
            lead: `Set the author to ${confirmed.name} <${confirmed.email}> on ${branch(preview)}.`,
            names: preview.commits.map((commit) => `${commit.sha.slice(0, 12)} ${commit.summary}`),
            showAllNames: true,
            consequences: [
              `${preview.descendants.length} other descendants will get new commit IDs.`,
              "Author dates and all committer metadata are preserved. The previous tip is saved for recovery.",
              "This changes the local branch only.",
            ],
            confirmLabel: "Rewrite author",
          }}
          onConfirm={() => void apply(preview, confirmed)}
          onCancel={close}
        />
      )}</Show>}
    </Show>
  );
}
