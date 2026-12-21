import { describe, expect, it } from "vitest";
import { cleanLine, cleanText, httpsUrl, pullRequestRef, shortCommit } from "../src/renderer/model/untrusted.js";

describe("httpsUrl", () => {
  it("keeps plain https links", () => {
    expect(httpsUrl("https://github.com/acme/api/pull/12")).toBe("https://github.com/acme/api/pull/12");
    expect(httpsUrl("  HTTPS://github.com/a  ")).toBe("https://github.com/a");
  });

  it.each([
    "javascript:alert(1)",
    " javascript:alert(1)",
    "JaVaScRiPt:alert(1)",
    "data:text/html,<script>alert(1)</script>",
    "http://github.com/acme/api/pull/12",
    "//github.com/acme",
    "/relative/path",
    "https://user:pass@github.com/acme",
    "https://",
    "https:github.com",
    "vbscript:msgbox",
    "",
  ])("refuses %j", (value) => {
    expect(httpsUrl(value)).toBeNull();
  });

  it("refuses null and undefined", () => {
    expect(httpsUrl(null)).toBeNull();
    expect(httpsUrl(undefined)).toBeNull();
  });
});

describe("cleanText", () => {
  it("removes bidi overrides and control characters but keeps newlines and tabs", () => {
    expect(cleanText("a\u202Egnp.exe\u0007b\tc\r\nd")).toBe("agnp.exeb\tc\nd");
  });

  it("leaves markup as literal text for React to escape", () => {
    expect(cleanText("<img src=x onerror=alert(1)>")).toBe("<img src=x onerror=alert(1)>");
  });

  it("cuts long text with an ellipsis without splitting surrogate pairs", () => {
    expect(cleanText("abcdef", 4)).toBe("abc…");
    expect(cleanText("😀😀😀😀", 3)).toBe("😀😀…");
  });

  it("treats missing text as empty", () => {
    expect(cleanText(null)).toBe("");
  });
});

describe("cleanLine", () => {
  it("collapses whitespace and line breaks", () => {
    expect(cleanLine("  fix:\n  retry\t jitter ")).toBe("fix: retry jitter");
  });
});

describe("shortCommit", () => {
  it("shortens hex object ids and refuses anything else", () => {
    expect(shortCommit("4C1E9A7B2D3F40AA9E6B5C7D8E9F0A1B2C3D4E5F")).toBe("4c1e9a7");
    expect(shortCommit("abc")).toBeNull();
    expect(shortCommit("<script>")).toBeNull();
    expect(shortCommit(undefined)).toBeNull();
  });
});

describe("pullRequestRef", () => {
  it("formats owner/repo#N", () => {
    expect(pullRequestRef("acme", "payments-api", 418)).toBe("acme/payments-api#418");
  });
});
