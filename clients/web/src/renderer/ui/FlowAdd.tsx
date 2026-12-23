import { useEffect, useRef } from "react";
import type { PlaybookJobDto } from "@termloop/contract/current";
import type { AddOffer } from "../model/flow-words.js";
import { Glyph } from "./icons.js";
import type { Loaded } from "./parts.js";

export const ADD_WIDTH_REM = 24;

/** The + between two steps. */
export function AddButton(props: { after: string; open: boolean; onToggle: (button: HTMLButtonElement) => void; style?: React.CSSProperties }) {
  const label = `Add after ${props.after}`;
  return <button type="button" className="flow-add" style={props.style} aria-label={label} title={label} aria-haspopup="dialog" aria-expanded={props.open} onClick={(event) => props.onToggle(event.currentTarget)}><Glyph name="add" /></button>;
}

/** What could come behind a step. Choosing only writes the request into the
    assistant's box; nothing is sent. */
export function AddPopover(props: {
  after: string; offers: readonly AddOffer[]; jobs: Loaded<readonly PlaybookJobDto[]>; opener: HTMLButtonElement | null;
  onPick: (request: string | null) => void; onClose: () => void; style?: React.CSSProperties;
}) {
  const { opener, onClose, jobs } = props;
  const root = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => { root.current?.querySelector("button")?.focus({ preventScroll: true }); }, []);
  useEffect(() => {
    const outside = (event: MouseEvent) => {
      const target = event.target as Node;
      if (root.current?.contains(target) || opener?.contains(target)) return;
      close.current();
      // A click on another control keeps the focus it took.
      if (!(target instanceof Element) || !target.closest("a, button, input, textarea, summary")) opener?.focus({ preventScroll: true });
    };
    document.addEventListener("click", outside, true);
    return () => document.removeEventListener("click", outside, true);
  }, [opener]);
  return <div
    ref={root} className="flow-popover" role="dialog" aria-label={`Add after ${props.after}`} style={props.style}
    onKeyDown={(event) => {
      if (event.key !== "Escape") return;
      // Escape would leave the page.
      event.preventDefault();
      onClose();
      opener?.focus({ preventScroll: true });
    }}
    onBlur={(event) => { if (event.relatedTarget && event.relatedTarget !== opener && !event.currentTarget.contains(event.relatedTarget)) onClose(); }}
  >
    <p className="flow-popover-title">Add after {props.after}</p>
    {jobs.kind === "loading" ? <p className="flow-popover-note">Loading…</p> : jobs.kind === "failed" ? <p className="flow-popover-note">{jobs.message}</p> : null}
    {props.offers.length ? <ul>{props.offers.map((offer) => <li key={offer.id}><button type="button" onClick={() => props.onPick(offer.request)}><strong>{offer.name}</strong><span>{offer.hint}</span></button></li>)}</ul> : null}
    <button type="button" className="flow-popover-else" onClick={() => props.onPick(null)}>Describe something else</button>
  </div>;
}
