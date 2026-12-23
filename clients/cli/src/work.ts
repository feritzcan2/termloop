import { randomUUID } from "node:crypto";
import type { AgentWorkDto, Method } from "@termloop/contract/current";
import { plain, type ControlCaller, type FileReader, type TeamsOutput } from "./teams.js";

/// Asking a Team agent for coding work, and looking at what became of it.
export type WorkCommand = "work-start" | "work-list" | "work-cancel";

export type WorkParams =
  | { command: "work-start"; projectId: string; baseBranch: string; title: string; teamAgentId: string; file: string }
  | { command: "work-list"; projectId: string }
  | { command: "work-cancel"; projectId: string; id: string };

export const WORK_METHODS: Record<WorkCommand, Method> = {
  "work-start": "agentWork.start",
  "work-list": "agentWork.list",
  "work-cancel": "agentWork.cancel",
};

export function isWorkCommand(value: string): value is WorkCommand {
  return Object.hasOwn(WORK_METHODS, value);
}

export function isWorkParams(params: { command: string }): params is WorkParams {
  return isWorkCommand(params.command);
}

export function parseWorkArgs(command: WorkCommand, required: (name: string) => string): WorkParams {
  const projectId = required("--project");
  if (command === "work-list") return { command, projectId };
  if (command === "work-cancel") return { command, projectId, id: required("--id") };
  return { command, projectId, baseBranch: required("--base"), title: required("--title"), teamAgentId: required("--agent"), file: required("--file") };
}

export async function runWork(client: ControlCaller, params: WorkParams, readFile: FileReader): Promise<TeamsOutput> {
  const { projectId } = params;
  switch (params.command) {
    case "work-start": {
      const { baseBranch, title, teamAgentId, file } = params;
      const instructions = (await readFile(file)).trim();
      const result = await client.call("agentWork.start", { projectId, baseBranch, title, teamAgentId, instructions, source: "cli", requestId: randomUUID() });
      if (!result.accepted || !result.work) throw new Error(`the daemon refused the request: ${plain(result.refusal ?? "no reason given")}`);
      return { json: result, human: ["Asked for the work.", ...workLines(result.work)].join("\n") };
    }
    case "work-list": {
      const result = await client.call("agentWork.list", { projectId });
      return { json: result, human: result.work.flatMap(workLines).join("\n") || "Nobody has asked an agent for work in this Project." };
    }
    case "work-cancel": {
      const result = await client.call("agentWork.cancel", { projectId, id: params.id });
      if (!result.cancelled) throw new Error(`the daemon did not cancel it: ${plain(result.refusal ?? "no reason given")}`);
      return { json: result, human: ["Cancelled.", ...workLines(result.work)].join("\n") };
    }
  }
}

function workLines(work: AgentWorkDto): string[] {
  const reason = work.waitReason ?? work.failure ?? work.finding;
  const by = work.workflow ? `step ${work.workflow.milestoneTitle}, answered ${work.workflow.answer} for #${work.workflow.pullRequestNumber},` : work.requestedBy.kind === "local" ? "the server's owner" : work.requestedBy.deviceName ?? "a paired device";
  return [
    `${plain(work.title)} (${plain(work.id)}): ${plain(work.state)}${reason ? `, ${plain(reason)}` : ""}`,
    `  From ${plain(work.baseBranch)}, by ${plain(work.teamAgentName)}; asked by ${plain(by)} through ${plain(work.source)}`,
    ...(work.branch ? [`  Branch ${plain(work.branch)}${work.pullRequestNumber === undefined ? "" : `, pull request #${work.pullRequestNumber}`}`] : []),
    ...(work.detail ? [`  ${plain(work.detail)}`] : []),
  ];
}
