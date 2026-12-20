const isPlainEscape = (event: KeyboardEvent): boolean =>
  event.key === "Escape" && !event.metaKey && !event.ctrlKey && !event.altKey && !event.isComposing;

export function installEscapeGuard(target: Window = window): () => void {
  const onBubble = (event: KeyboardEvent) => {
    if (!isPlainEscape(event)) return;
    if (!event.defaultPrevented) event.preventDefault();
  };

  target.addEventListener("keydown", onBubble, false);
  return () => {
    target.removeEventListener("keydown", onBubble, false);
  };
}
