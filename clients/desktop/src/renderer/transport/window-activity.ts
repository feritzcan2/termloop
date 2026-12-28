/** Reports when the user activates or leaves the main window. */
export function onWindowActiveChanged(listener: (active: boolean) => void): () => void {
  const receive = (event: MessageEvent<unknown>) => {
    if (event.source !== window || !event.data || typeof event.data !== "object") return;
    const message = event.data as { source?: unknown; type?: unknown; payload?: unknown };
    if (message.source !== "termloop" || message.type !== "window-active") return;
    if (typeof message.payload === "boolean") listener(message.payload);
  };
  window.addEventListener("message", receive);
  return () => window.removeEventListener("message", receive);
}
