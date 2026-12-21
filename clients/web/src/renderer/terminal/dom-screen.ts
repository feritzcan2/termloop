import type { ScreenDocument, ScreenElement } from "../terminal-watch.js";
import type { ScreenModel, ScreenRun } from "./xterm/watch-emulator.js";

/** Draws a `ScreenModel` as rows of spans.

    Terminal text only ever becomes `textContent`; nothing from the stream
    becomes markup, an attribute, a URL or a class name. Colours are CSS
    colours this dashboard computed from numbers (`#rrggbb`), set through the
    CSSOM (`element.style.color`), which a `style-src 'self'` policy permits;
    no `style` attribute or `<style>` element is ever written. Rows whose
    content did not change are left alone. */

function runClass(run: ScreenRun): string {
  const classes = ["tw-run"];
  if (run.bold) classes.push("tw-bold");
  if (run.italic) classes.push("tw-italic");
  if (run.underline) classes.push("tw-underline");
  if (run.dim) classes.push("tw-dim");
  if (run.strike) classes.push("tw-strike");
  return classes.join(" ");
}

const SAFE_COLOR = /^#[0-9a-f]{6}$/;

function signature(runs: readonly ScreenRun[]): string {
  return JSON.stringify(runs);
}

export class DomScreen {
  readonly #rows: ScreenElement[] = [];
  readonly #signatures: string[] = [];

  constructor(private readonly document: ScreenDocument, private readonly container: ScreenElement) {}

  render(screen: ScreenModel): void {
    if (this.#rows.length !== screen.rows) {
      this.#rows.length = 0;
      this.#signatures.length = 0;
      for (let index = 0; index < screen.rows; index += 1) {
        const row = this.document.createElement("div");
        row.className = "tw-row";
        this.#rows.push(row);
        this.#signatures.push("");
      }
      this.container.replaceChildren(...this.#rows);
    }
    for (let index = 0; index < screen.rows; index += 1) {
      const runs = screen.lines[index] ?? [];
      const key = signature(runs);
      if (this.#signatures[index] === key) continue;
      this.#signatures[index] = key;
      this.#rows[index]!.replaceChildren(...runs.map((run) => this.#span(run)));
    }
  }

  #span(run: ScreenRun): ScreenElement {
    const span = this.document.createElement("span");
    span.className = runClass(run);
    if (run.fg && SAFE_COLOR.test(run.fg)) span.style.color = run.fg;
    if (run.bg && SAFE_COLOR.test(run.bg)) span.style.backgroundColor = run.bg;
    span.textContent = run.text;
    return span;
  }
}
