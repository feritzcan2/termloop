import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { ProjectAvatar } from "../src/renderer/ui/ProjectAvatar.js";

const render = (name?: string) => renderToStaticMarkup(<ProjectAvatar name={name} />);

describe("ProjectAvatar", () => {
  it("keeps a Project's pixel character consistent across renders and name casing", () => {
    expect(render("TermLoop")).toBe(render("TermLoop"));
    expect(render("TERMLOOP")).toBe(render("termloop"));
    expect(render("TermLoop")).toContain('shape-rendering="crispEdges"');
    expect(render("TermLoop")).toContain('aria-hidden="true"');
    expect(render("TermLoop")).toContain('viewBox="-2 -2 20 20"');
  });

  it("gives different Project names distinct characters or palettes", () => {
    expect(render("TermLoop")).not.toBe(render("Mergeyard"));
    expect(render("Nucleus")).not.toBe(render("Mergeyard"));
  });

  it("keeps the empty selection placeholder without assigning a character", () => {
    expect(render()).toBe('<span class="project-avatar" aria-hidden="true">–</span>');
  });

  it("renders Unicode and empty names without injecting name text into SVG", () => {
    for (const name of ["", "Türkçe 🚀", '<script>alert("test")</script>']) {
      const markup = render(name);
      expect(markup).toContain('<path');
      expect(markup).not.toContain('undefined');
      expect(markup).not.toContain('<script>');
    }
  });
});
