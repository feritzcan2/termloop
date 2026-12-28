import { useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { RunConfiguration } from "../model.js";
import { Icon } from "./Icon.js";

/// Asks which dev server to edit when the Project has more than one.
export function DevServerMenu(props: {
  anchor: HTMLElement;
  configurations: readonly RunConfiguration[];
  close(): void;
  edit(configuration: RunConfiguration): void;
}) {
  const menu = useRef<HTMLElement>(null);
  const [position, setPosition] = useState({ left: 8, top: 8 });
  useLayoutEffect(() => {
    const panel = menu.current?.getBoundingClientRect();
    if (!panel) return;
    const anchor = props.anchor.getBoundingClientRect();
    setPosition({
      left: Math.max(8, Math.min(anchor.left, window.innerWidth - panel.width - 8)),
      top: Math.max(8, Math.min(anchor.bottom + 4, window.innerHeight - panel.height - 8)),
    });
  }, [props.anchor, props.configurations.length]);
  useLayoutEffect(() => {
    menu.current?.querySelector<HTMLButtonElement>('button[role="menuitem"]')?.focus();
  }, []);
  const keyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (event.key === "Escape" || event.key === "Tab") { event.preventDefault(); props.close(); return; }
    const items = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('button[role="menuitem"]')];
    if (!items.length) return;
    const current = Math.max(0, items.indexOf(event.currentTarget.ownerDocument.activeElement as HTMLButtonElement));
    let next: number | undefined;
    if (event.key === "ArrowDown") next = (current + 1) % items.length;
    if (event.key === "ArrowUp") next = (current - 1 + items.length) % items.length;
    if (event.key === "Home") next = 0;
    if (event.key === "End") next = items.length - 1;
    if (next === undefined) return;
    event.preventDefault();
    items[next]?.focus();
  };
  return <div className="context-menu-layer">
    <button type="button" tabIndex={-1} className="context-menu-backdrop" aria-label="Close dev server menu" onClick={props.close} />
    <section ref={menu} className="context-menu dev-server-menu" role="menu" aria-label="Edit a dev server" style={position} onKeyDown={keyDown}>
      {props.configurations.map((configuration) => <button
        key={configuration.id}
        type="button"
        role="menuitem"
        aria-label={`Edit run configuration ${configuration.name}`}
        onClick={() => props.edit(configuration)}
      ><Icon name="edit" /><span><strong>{configuration.name}</strong><small>{configuration.command}</small></span></button>)}
    </section>
  </div>;
}
