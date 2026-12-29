// @vitest-environment jsdom

import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isTextEntryTarget, trapDialogFocus } from "../src/renderer/ui/changes-dialog-keys.js";

describe("changes dialog text entry targets", () => {
  it.each(["input", "textarea", "select"])("treats a %s as text entry", (tag) => {
    expect(isTextEntryTarget(document.createElement(tag))).toBe(true);
  });

  // jsdom does not implement isContentEditable, so the browser's answer is supplied here.
  it.each([true, false])("follows isContentEditable = %s for other elements", (editable) => {
    const element = document.createElement("div");
    Object.defineProperty(element, "isContentEditable", { value: editable });
    expect(isTextEntryTarget(element)).toBe(editable);
  });

  it("rejects a missing target and targets that are not HTML elements", () => {
    expect(isTextEntryTarget(null)).toBe(false);
    expect(isTextEntryTarget(document)).toBe(false);
    expect(isTextEntryTarget(document.createElementNS("http://www.w3.org/2000/svg", "svg"))).toBe(false);
  });
});

describe("changes dialog focus trap", () => {
  let dialog: HTMLDivElement;

  beforeEach(() => {
    dialog = document.createElement("div");
    dialog.tabIndex = -1;
    document.body.append(dialog);
  });

  afterEach(() => document.body.replaceChildren());

  function element(id: string) {
    return dialog.querySelector<HTMLElement>(`#${id}`)!;
  }

  /** Presses Tab with focus on `from` and reports whether the trap replaced the browser's own move. */
  function tab(from: HTMLElement, shiftKey = false) {
    from.focus();
    expect(document.activeElement).toBe(from);
    const preventDefault = vi.fn();
    trapDialogFocus({ currentTarget: dialog, shiftKey, preventDefault } as unknown as ReactKeyboardEvent<HTMLElement>);
    return preventDefault.mock.calls.length > 0;
  }

  describe("with several controls", () => {
    beforeEach(() => {
      dialog.innerHTML = '<button id="first"></button><input id="middle"><button id="last"></button>';
    });

    it.each([
      { direction: "forwards", shiftKey: false, from: "last", to: "first" },
      { direction: "backwards", shiftKey: true, from: "first", to: "last" },
    ])("wraps $direction from the $from control to the $to", ({ shiftKey, from, to }) => {
      expect(tab(element(from), shiftKey)).toBe(true);
      expect(document.activeElement).toBe(element(to));
    });

    it.each([
      { direction: "forwards", shiftKey: false, to: "first" },
      { direction: "backwards", shiftKey: true, to: "last" },
    ])("moves $direction from the dialog itself to the $to control", ({ shiftKey, to }) => {
      expect(tab(dialog, shiftKey)).toBe(true);
      expect(document.activeElement).toBe(element(to));
    });

    it.each([
      { direction: "forwards", shiftKey: false, from: "first" },
      { direction: "forwards", shiftKey: false, from: "middle" },
      { direction: "backwards", shiftKey: true, from: "middle" },
      { direction: "backwards", shiftKey: true, from: "last" },
    ])("leaves a move $direction from the $from control to the browser", ({ shiftKey, from }) => {
      expect(tab(element(from), shiftKey)).toBe(false);
      expect(document.activeElement).toBe(element(from));
    });
  });

  it.each([
    ["link", '<a id="edge" href="#file"></a>'],
    ["button", '<button id="edge"></button>'],
    ["input", '<input id="edge">'],
    ["select", '<select id="edge"></select>'],
    ["textarea", '<textarea id="edge"></textarea>'],
    ["element with a tabindex", '<div id="edge" tabindex="0"></div>'],
  ])("counts a %s as a control at either end", (_name, edge) => {
    dialog.innerHTML = `${edge}<button id="other"></button>`;
    expect(tab(element("other"))).toBe(true);
    expect(document.activeElement).toBe(element("edge"));

    dialog.innerHTML = `<button id="other"></button>${edge}`;
    expect(tab(element("other"), true)).toBe(true);
    expect(document.activeElement).toBe(element("edge"));
  });

  it("skips disabled, hidden and unfocusable elements at both ends", () => {
    const skipped = '<button disabled></button><input disabled><select disabled></select><textarea disabled></textarea>'
      + '<button hidden></button><a></a><div tabindex="-1"></div>';
    dialog.innerHTML = `${skipped}<button id="first"></button><button id="last"></button>${skipped}`;
    expect(tab(element("last"))).toBe(true);
    expect(document.activeElement).toBe(element("first"));
    expect(tab(element("first"), true)).toBe(true);
    expect(document.activeElement).toBe(element("last"));
  });

  it.each([false, true])("keeps focus on a single control with shift = %s", (shiftKey) => {
    dialog.innerHTML = '<button id="only"></button>';
    expect(tab(element("only"), shiftKey)).toBe(true);
    expect(document.activeElement).toBe(element("only"));
  });

  it.each([false, true])("holds focus on the dialog when it has no controls with shift = %s", (shiftKey) => {
    dialog.innerHTML = "<p>No changes</p>";
    expect(tab(dialog, shiftKey)).toBe(true);
    expect(document.activeElement).toBe(dialog);
  });

  // The selector excludes tabindex="-1" only for elements that match by tabindex alone.
  it("counts a native button with tabindex -1 as the last control", () => {
    dialog.innerHTML = '<button id="first"></button><button id="last"></button><button id="untabbable" tabindex="-1"></button>';
    expect(tab(element("last"))).toBe(false);
    expect(tab(element("first"), true)).toBe(true);
    expect(document.activeElement).toBe(element("untabbable"));
  });
});
