/** Helpers for text and links that come from outside TermLoop: pull request
    titles, branch names, author logins, evaluator evidence. React already
    escapes text children; these helpers additionally strip characters that
    can disguise text and refuse links that are not plain https. Nothing in
    this package renders untrusted text as HTML. */

// C0/C1 controls except tab and newline, plus bidirectional overrides and
// isolates that can visually reorder text (CVE-2021-42574 style spoofing).
const DISGUISING_CHARACTERS = /[\u0000-\u0008\u000B-\u001F\u007F-\u009F\u061C\u200E\u200F\u202A-\u202E\u2066-\u2069\uFEFF]/g;

/** Untrusted text made safe to show as text: disguising characters removed,
    CRLF normalized, and cut to `maxLength` characters with an ellipsis. */
export function cleanText(value: string | null | undefined, maxLength = 4000): string {
  if (!value) return "";
  const cleaned = value.replace(/\r\n?/g, "\n").replace(DISGUISING_CHARACTERS, "");
  const characters = Array.from(cleaned);
  if (characters.length <= maxLength) return cleaned;
  return `${characters.slice(0, Math.max(0, maxLength - 1)).join("").trimEnd()}…`;
}

/** Untrusted single-line text: like `cleanText` with line breaks and tabs
    collapsed to single spaces. */
export function cleanLine(value: string | null | undefined, maxLength = 300): string {
  return cleanText((value ?? "").replace(/\s+/g, " ").trim(), maxLength);
}

/** The URL as an absolute `https://` link, or null. Anything else (javascript:,
    data:, http:, relative paths, embedded credentials, unparsable input) is
    refused, so a caller renders plain text instead of a link. */
export function httpsUrl(value: string | null | undefined): string | null {
  if (!value) return null;
  const trimmed = value.trim();
  if (!/^https:\/\//i.test(trimmed)) return null;
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return null;
  }
  if (parsed.protocol !== "https:" || !parsed.hostname || parsed.username || parsed.password) return null;
  return parsed.href;
}

/** A commit id shortened for display, or null when it is not a hex object id. */
export function shortCommit(oid: string | null | undefined): string | null {
  if (!oid || !/^[0-9a-f]{7,64}$/i.test(oid)) return null;
  return oid.slice(0, 7).toLowerCase();
}

/** A commit's page on GitHub, or null unless the repository and the full
    commit id are plain GitHub names. The repository must be the one the
    server's pull-request source reported, never one an agent wrote. */
export function githubCommitUrl(repository: Readonly<{ owner: string; name: string }> | null, oid: string | null | undefined): string | null {
  if (!oid || !/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/i.test(oid)) return null;
  const page = githubRepositoryUrl(repository);
  return page && `${page}/commit/${oid.toLowerCase()}`;
}

/** A pull request's page on GitHub, on the same terms. */
export function githubPullRequestUrl(repository: Readonly<{ owner: string; name: string }> | null, number: number): string | null {
  const page = githubRepositoryUrl(repository);
  return page && Number.isSafeInteger(number) && number > 0 ? `${page}/pull/${number}` : null;
}

function githubRepositoryUrl(repository: Readonly<{ owner: string; name: string }> | null): string | null {
  if (!repository) return null;
  const { owner, name } = repository;
  if (!/^[A-Za-z0-9_-]+$/.test(owner) || !/^[A-Za-z0-9._-]+$/.test(name) || /^\.{1,2}$/.test(name)) return null;
  return `https://github.com/${owner}/${name}`;
}

/** `owner/repo#N` for a pull request. */
export function pullRequestRef(owner: string, repository: string, number: number): string {
  return `${cleanLine(owner, 100)}/${cleanLine(repository, 100)}#${Number.isSafeInteger(number) ? number : "?"}`;
}
