import { createSignal } from "solid-js";

export type FileHistoryRequest = { file: string; sha?: string; view?: "file" | "diff" | "blame"; line?: number };

const [pending, setPending] = createSignal<FileHistoryRequest | undefined>();

export function requestFileHistory(request: FileHistoryRequest): void {
  setPending(() => request);
}

export function takeFileHistoryRequest(): FileHistoryRequest | undefined {
  const request = pending();
  setPending(undefined);
  return request;
}
