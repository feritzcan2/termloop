import type { PackageRegistryChangeResult, PackageRegistryDto, PackageRegistryNeedDto, PackageRegistryPasswordParams, PackageRegistryRefusal, PackageRegistryStatusDto } from "@termloop/contract/current";
import type { PackageRegistryPort, PackageRegistryResult } from "../../state/package-registries.js";

const DAY = 24 * 60 * 60_000;

/** `none`: no Project needs one. `unreadable`: the server lost its key. */
export type FixtureRegistries = "some" | "none" | "unreadable";

export function parseFixtureRegistries(value: string | null): FixtureRegistries {
  return value === "none" || value === "unreadable" ? value : "some";
}

export type FixtureRegistryPort = PackageRegistryPort & Readonly<{ /** When this page gave the password of a host. */ givenAt: (host: string) => number | undefined }>;

/** Passwords of package registries in memory, which keeps none of them.
    "wrong" is refused by every registry, and all else is accepted. */
export function fixturePackageRegistries(now: () => number, scenario: FixtureRegistries = "some"): FixtureRegistryPort {
  const at = now();
  const stored = (host: string, kind: NonNullable<PackageRegistryDto["kind"]>, state: PackageRegistryDto["state"], days: number, projectIds: string[]): PackageRegistryDto => ({ host, kind, state, sinceEpochMs: at - days * DAY, givenAtEpochMs: at - 90 * DAY, projectIds });
  const all = [
    stored("npm.pkg.github.com", "npm", "accepted", 0, ["proj-payments", "proj-checkout"]),
    stored("pkgs.dev.azure.com", "nuget", "rejected", 2, ["proj-notify"]),
    stored("maven.acme.example:8443", "maven", "unchecked", 90, []),
  ];
  let status: PackageRegistryStatusDto = {
    registries: scenario === "some" ? all : [],
    needed: scenario === "none" ? [] : [{ host: "pkgs.acme.example", kind: "nuget", projectIds: ["proj-infra"] }, ...(scenario === "unreadable" ? all.filter(({ projectIds }) => projectIds.length).map(needOf) : [])],
    ...(scenario === "unreadable" ? { storedUnreadable: true as const } : {}),
  };
  const given = new Map<string, number>();
  const settle = <T>(value: T, afterMs = 200) => new Promise<PackageRegistryResult<T>>((resolve) => setTimeout(() => resolve({ ok: true, value }), afterMs));
  const refuse = (refusal: PackageRegistryRefusal, afterMs?: number) => settle<PackageRegistryChangeResult>({ accepted: false, refusal, status }, afterMs);
  const find = (host: string) => status.registries.find((registry) => registry.host === host);
  const put = ({ host, password }: PackageRegistryPasswordParams, replaces: boolean) => {
    const before = find(host);
    if (replaces !== (before !== undefined)) return refuse(replaces ? "notGiven" : "alreadyGiven");
    if (password === "wrong") return refuse("rejected", 900);
    const { kind, projectIds } = before ?? status.needed.find((need) => need.host === host) ?? { projectIds: [] };
    given.set(host, now());
    status = {
      registries: [...status.registries.filter((registry) => registry.host !== host), { host, ...(kind ? { kind } : {}), state: "accepted", sinceEpochMs: now(), givenAtEpochMs: now(), projectIds }],
      needed: status.needed.filter((need) => need.host !== host),
    };
    return settle<PackageRegistryChangeResult>({ accepted: true, status }, 900);
  };
  return {
    givenAt: (host) => given.get(host),
    list: () => settle(status),
    give: (password) => put(password, false),
    replace: (password) => put(password, true),
    remove: (host) => {
      const before = find(host);
      if (!before) return refuse("notGiven");
      given.delete(host);
      status = { registries: status.registries.filter((registry) => registry !== before), needed: before.projectIds.length ? [...status.needed, needOf(before)] : status.needed };
      return settle<PackageRegistryChangeResult>({ accepted: true, status });
    },
  };
}

function needOf({ host, kind, projectIds }: PackageRegistryDto): PackageRegistryNeedDto {
  return { host, ...(kind ? { kind } : {}), projectIds };
}
