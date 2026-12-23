import type { DeveloperDto, DeveloperListResult, Method } from "@termloop/contract/current";
import { plain, type ControlCaller, type TeamsOutput } from "./teams.js";

/// Whose changes a Project works on, from a shell.
export type DevelopersParams = {
  command: "developers";
  projectId: string;
  change?: { login: string; enabled: boolean };
};

export const DEVELOPERS_METHOD: Method = "developer.list";

export function parseDevelopersArgs(option: (name: string) => string | undefined, argv: string[], projectId: string): DevelopersParams {
  if (argv.includes("--on") && argv.includes("--off")) throw new Error("use either --on or --off");
  const flag = argv.includes("--on") ? "--on" : argv.includes("--off") ? "--off" : undefined;
  if (flag === undefined) return { command: "developers", projectId };
  const login = option(flag);
  if (login === undefined || login.startsWith("--")) throw new Error(`missing ${flag} <login>`);
  return { command: "developers", projectId, change: { login, enabled: flag === "--on" } };
}

export async function runDevelopers(client: ControlCaller, { projectId, change }: DevelopersParams): Promise<TeamsOutput> {
  const result = change
    ? await client.call("developer.setEnabled", { projectId, ...change })
    : await client.call("developer.list", { projectId });
  const said = change ? [`${plain(change.login)} is ${change.enabled ? "on" : "off"}.`] : [];
  return { json: result, human: [...said, ...developerLines(result)].join("\n") };
}

function developerLines({ projectId, onlyEnabled, developers }: DeveloperListResult): string[] {
  const works = onlyEnabled
    ? "TermLoop works only on changes of the developers that are on."
    : "TermLoop works on changes of every developer.";
  if (developers.length === 0) return [works, "No developer seen yet; they are listed with the next refresh of the pull-request source."];
  const off = onlyEnabled && developers.every((developer) => !developer.enabled)
    ? [`Nobody is on. Next: termloopctl developers --project ${plain(projectId)} --on <login>`]
    : [];
  return [works, ...developers.map(developerLine), ...off];
}

function developerLine({ login, bot, enabled, openPullRequests, lastPullRequestAtEpochMs }: DeveloperDto): string {
  const latest = lastPullRequestAtEpochMs === undefined ? "" : `, latest ${new Date(lastPullRequestAtEpochMs).toISOString()}`;
  return `  ${enabled ? "on " : "off"} ${plain(login)}${bot ? " (bot)" : ""}: ${openPullRequests} open pull request${openPullRequests === 1 ? "" : "s"}${latest}`;
}
