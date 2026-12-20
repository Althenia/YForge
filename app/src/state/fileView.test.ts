import { describe, expect, it } from "vitest";
import { IpcError } from "../ipc/client";
import { createEditorDraftStore, editorDraftKey, fileLines, fileViewError, fileViewTargetOf, formatBytes, isWorktreeRevision, normalizeRevision, stashFileViewTarget, WORKTREE_REVISION } from "./fileView";

describe("file view target", () => {
  it("reads the staged blob, the work tree file, or the commit, from the diff the user came from", () => {
    expect(fileViewTargetOf({ source: "working", area: "staged", file: "a.ts" })).toEqual({ file: "a.ts", rev: ":index", source: "Staged" });
    expect(fileViewTargetOf({ source: "working", area: "unstaged", file: "a.ts" })).toEqual({ file: "a.ts", rev: ":worktree", source: "Working tree" });
    expect(fileViewTargetOf({ source: "working", area: "untracked", file: "a.ts" })).toEqual({ file: "a.ts", rev: ":worktree", source: "Working tree" });
    expect(fileViewTargetOf({ source: "commit", sha: "abcdef1234567", file: "a.ts" })).toEqual({ file: "a.ts", rev: "abcdef1234567", source: "abcdef1" });
    expect(fileViewTargetOf({ source: "stash", index: 1, sha: "f".repeat(40), file: "a.ts" })).toEqual({ file: "a.ts", rev: "f".repeat(40), source: "stash@{1}" });
  });

  it("reads an untracked file of a stash from the stash's untracked commit", () => {
    const details = { index: 2, sha: "f".repeat(40), untracked_sha: "7".repeat(40) };

    expect(stashFileViewTarget(details, { path: "n.txt", untracked: true })).toEqual({ file: "n.txt", rev: "7".repeat(40), source: "stash@{2} (untracked)" });
    expect(stashFileViewTarget(details, { path: "a.ts", untracked: false })).toEqual({ file: "a.ts", rev: "f".repeat(40), source: "stash@{2}" });
  });
});

describe("file lines", () => {
  it("splits on LF and CRLF and does not add a line for the final newline", () => {
    expect(fileLines("a\nb\n")).toEqual(["a", "b"]);
    expect(fileLines("a\r\nb")).toEqual(["a", "b"]);
    expect(fileLines("")).toEqual([]);
    expect(fileLines("\n")).toEqual([""]);
  });
});

describe("sizes and errors", () => {
  it("formats byte sizes", () => {
    expect(formatBytes(0)).toBe("0 bytes");
    expect(formatBytes(1)).toBe("1 byte");
    expect(formatBytes(1023)).toBe("1,023 bytes");
    expect(formatBytes(2048)).toBe("2.0 KiB");
    expect(formatBytes(2_097_153)).toBe("2.0 MiB");
    expect(formatBytes(5 * 1024 * 1024 * 1024)).toBe("5.0 GiB");
  });

  it("explains a file over the limit with its size, and passes other messages through", () => {
    const tooLarge = new IpcError({ kind: "file_too_large", message: "too large", output: "3145728" });
    expect(fileViewError(tooLarge)).toBe("This file is 3.0 MiB, over the 2.0 MiB limit of the file view. Open it in your editor instead.");
    expect(fileViewError(new IpcError({ kind: "file_too_large", message: "too large", output: null }))).toBe("This file is over the 2.0 MiB limit of the file view. Open it in your editor instead.");
    expect(fileViewError(new IpcError({ kind: "invalid_request", message: "a.ts is not a file in that revision", output: null }))).toBe("a.ts is not a file in that revision");
    expect(fileViewError(new Error("boom"))).toBe("boom");
  });

  it("words the same refusal for a diff by the diff view's limit", () => {
    const tooLarge = new IpcError({ kind: "file_too_large", message: "too large", output: "3145728" });
    expect(fileViewError(tooLarge, "diff")).toBe("This diff is 3.0 MiB, over the 2.0 MiB limit of the diff view. Open it in your editor instead.");
  });
});

describe("editor draft isolation", () => {
  it("normalizes missing revisions to the working tree revision", () => {
    expect(normalizeRevision(undefined)).toBe(WORKTREE_REVISION);
    expect(normalizeRevision("")).toBe(WORKTREE_REVISION);
    expect(normalizeRevision(":worktree")).toBe(WORKTREE_REVISION);
    expect(normalizeRevision("abc1234")).toBe("abc1234");
    expect(isWorktreeRevision(undefined)).toBe(true);
    expect(isWorktreeRevision(":worktree")).toBe(true);
    expect(isWorktreeRevision("abc1234")).toBe(false);
  });

  it("produces distinct keys across repo, path, and revision even with delimiters in paths", () => {
    const k1 = editorDraftKey({ repoPath: "/r:1", file: "a:b.ts", revision: "rev1" });
    const k2 = editorDraftKey({ repoPath: "/r", file: "1:a:b.ts", revision: "rev1" });
    const k3 = editorDraftKey({ repoPath: "/r:1", file: "a:b.ts", revision: "rev2" });
    const k4 = editorDraftKey({ repoPath: "/r:1", file: "a:b.ts" });
    expect(new Set([k1, k2, k3, k4]).size).toBe(4);
  });

  it("isolates drafts per repo, path, and revision and reports dirty status", () => {
    const store = createEditorDraftStore();
    const revA = { repoPath: "/r1", file: "src/a.ts", revision: "a".repeat(40) };
    const revB = { repoPath: "/r1", file: "src/a.ts", revision: "b".repeat(40) };
    const otherRepo = { repoPath: "/r2", file: "src/a.ts", revision: "a".repeat(40) };

    store.set(revA, { text: "draft A", saved: "base A" });
    store.set(revB, { text: "base B", saved: "base B" });
    store.set(otherRepo, { text: "draft other", saved: "base other" });

    expect(store.get(revA)).toEqual({ text: "draft A", saved: "base A" });
    expect(store.get(revB)).toEqual({ text: "base B", saved: "base B" });
    expect(store.get(otherRepo)).toEqual({ text: "draft other", saved: "base other" });
    expect(store.hasDirty(revA)).toBe(true);
    expect(store.hasDirty(revB)).toBe(false);

    store.delete(revA);
    expect(store.get(revA)).toBeUndefined();
    expect(store.get(otherRepo)).toEqual({ text: "draft other", saved: "base other" });
  });
});
