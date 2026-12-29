// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it } from "vitest";
import { ProjectAvatar } from "../src/renderer/ui/ProjectAvatar.js";

it("preserves pixel colors and size without rotating the character in an open Project menu", () => {
  const css = readFileSync("src/app.css", "utf8");
  // Isolate SVG and Project rules from unrelated styles unsupported by jsdom.
  const rules = css.split("\n").filter((line) => /^(svg |\.project-trigger|\.project-avatar|\.project-menu button)/.test(line));
  const style = document.createElement("style");
  style.textContent = rules.join("\n");
  document.head.append(style);
  const host = document.createElement("div");
  const avatar = renderToStaticMarkup(<ProjectAvatar name="TermLoop" />);
  host.innerHTML = `<button class="project-trigger" aria-expanded="true">${avatar}<svg class="chevron"></svg></button><div class="project-menu"><button role="menuitem">${avatar}</button></div>`;
  document.body.append(host);
  try {
    for (const icon of host.querySelectorAll(".project-character")) {
      const computed = getComputedStyle(icon);
      expect(computed.stroke).toBe("none");
      expect(computed.width).toBe("20px");
      expect(computed.height).toBe("20px");
      expect(computed.transform).not.toContain("rotate");
    }
    expect(getComputedStyle(host.querySelector(".chevron")!).transform).toBe("rotate(180deg)");
  } finally {
    host.remove();
    style.remove();
  }
});
