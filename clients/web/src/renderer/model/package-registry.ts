import type { PackageRegistryKind, PackageRegistryRefusal, PackageRegistryStatusDto } from "@termloop/contract/current";
import { cleanLine } from "./untrusted.js";

/** What kind of token is enough, around a link to where it is made. */
export type TokenAdvice = Readonly<{ before: string; link: Readonly<{ label: string; href: string }> | null; after: string }>;

type KnownRegistry = Readonly<{ is: (host: string) => boolean; advice: TokenAdvice; /** It takes a token without a name, whatever the packages are. */ nameless?: true }>;

/** Hosts are named by the repository, so only exact ones are known: no other
    is given a link. */
const KNOWN: readonly KnownRegistry[] = [
  {
    is: (host) => host === "pkgs.dev.azure.com" || host.endsWith(".pkgs.visualstudio.com"), nameless: true,
    advice: { before: "A ", link: { label: "personal access token", href: "https://learn.microsoft.com/azure/devops/organizations/accounts/use-personal-access-tokens-to-authenticate" }, after: " of Azure DevOps with only Packaging: Read is enough." },
  },
  {
    is: (host) => host.endsWith(".pkg.github.com"),
    advice: { before: "A ", link: { label: "classic token", href: "https://github.com/settings/tokens/new?scopes=read:packages" }, after: " of GitHub with only read:packages is enough." },
  },
  {
    is: (host) => host === "gitlab.com",
    advice: { before: "A ", link: { label: "personal access token", href: "https://gitlab.com/-/user_settings/personal_access_tokens" }, after: " of GitLab with only read_api is enough." },
  },
  {
    is: (host) => host === "registry.npmjs.org", nameless: true,
    advice: { before: "A ", link: { label: "granular access token", href: "https://www.npmjs.com/settings/~/tokens" }, after: " of npm that can only read packages is enough." },
  },
];

const known = (host: string) => KNOWN.find(({ is }) => is(host.toLowerCase()));

export function tokenAdvice(host: string): TokenAdvice {
  return known(host)?.advice ?? { before: "A token that can only read packages is enough.", link: null, after: "" };
}

/** Whether the form has a field for a user name. npm and Cargo send a token
    alone, unless the registry refused that once. */
export function asksUserName(host: string, kind: PackageRegistryKind | undefined, refused: boolean): boolean {
  return !known(host)?.nameless && (refused || kind !== "npm" && kind !== "cargo");
}

const REFUSALS: Record<PackageRegistryRefusal, string> = {
  hostMalformed: "The server cannot use this address.",
  userNameMalformed: "The user name has characters it cannot have.",
  passwordMalformed: "The token or password has characters it cannot have.",
  alreadyGiven: "Somebody added one meanwhile. Send yours again to replace it.",
  notGiven: "The stored one was removed meanwhile. Send yours again to add it.",
  tooMany: "The server has 100 passwords, which is the most it keeps. Remove one first.",
  rejected: "",
  storageFailed: "The server could not store the change.",
  unavailable: "This server cannot keep passwords.",
};

export function refusalWords(refusal: PackageRegistryRefusal | undefined, host: string): string {
  if (refusal === "rejected") return `${cleanLine(host, 260)} does not accept it. It may be wrong or expired.`;
  return (refusal && REFUSALS[refusal]) || "The server did not do it.";
}

export type RegistryRow = Readonly<{ host: string; kind?: PackageRegistryKind | undefined; label: string; tone: "passed" | "waiting" | "pending"; /** The server has a password for it. */ stored: boolean; rejected: boolean; projectIds: readonly string[] }>;

/** Every registry in one list, first those that need somebody. */
export function registryRows({ registries, needed }: PackageRegistryStatusDto): readonly RegistryRow[] {
  const stored = registries.map(({ host, kind, state, projectIds }): RegistryRow => ({
    host, kind, projectIds, stored: true, rejected: state === "rejected",
    ...state === "accepted" ? { label: "Works", tone: "passed" } : state === "rejected" ? { label: "Wrong or expired", tone: "waiting" } : { label: "Not checked yet", tone: "pending" },
  }));
  return [
    ...needed.map(({ host, kind, projectIds }): RegistryRow => ({ host, kind, projectIds, stored: false, rejected: false, label: "Password missing", tone: "waiting" })),
    ...stored.filter(({ rejected }) => rejected), ...stored.filter(({ rejected }) => !rejected),
  ];
}
