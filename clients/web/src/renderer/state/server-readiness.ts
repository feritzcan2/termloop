import type { AgentAuthStatusDto, AgentCapabilityDto, AgentModelReasoningDto, IntegrationStatusDto } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import type { GitHubAppStatus } from "./github-app.js";

/** Whether the programs this server needs are installed and signed in, and
    what to run on it when not. "Add project" and Settings › Runtimes both show
    it. */

/** One thing the server needs before a Project can run on its own. `ok` is
    null when the dashboard could not tell. `next` is what to run on the
    server, as the OS user the daemon runs as. */
export type SetupCheck = Readonly<{ ok: boolean | null; title: string; detail: string; next?: string }>;

export type SetupAgent = Readonly<{
  agentId: string;
  label: string;
  models: readonly string[];
  /** The reasoning levels it offers, and those of a model that differs. */
  reasoning: readonly string[];
  modelReasoning: readonly AgentModelReasoningDto[];
  /** Installed and signed in (or sign-in state unknown). */
  usable: boolean;
  check: SetupCheck;
}>;

export type SetupReadiness = Readonly<{ github: SetupCheck; agents: readonly SetupAgent[] }>;

const GH_SIGN_IN = "As the OS user the daemon runs as, run gh auth login, then check with gh auth status. For private repositories also run gh auth setup-git so Git can clone with that sign-in.";

/** GitHub sign-in, read the same way `termloopctl teams status` reads it:
    a `connected` GitHub integration or a stored access token counts. */
export function githubCheck(integrations: readonly IntegrationStatusDto[] | null, status: GitHubAppStatus | null = null): SetupCheck {
  const title = "GitHub sign-in on the server";
  const usable = status?.tokens?.filter((token) => token.state === "accepted") ?? [];
  if (usable.length) {
    const login = integrations?.find((entry) => entry.provider === "github" && entry.state === "connected");
    const owners = usable.map((token) => `${cleanLine(token.owner, 40)} (as ${cleanLine(token.accountLogin, 40)})`).join(", ");
    return { ok: true, title, detail: `Access token stored for ${owners}. ${login ? `Other repositories use the server's login${login.account ? `, ${cleanLine(login.account, 80)}` : ""}.` : "Other owners' repositories need their own."}` };
  }
  if (!integrations) return { ok: null, title, detail: "The dashboard could not read it.", next: GH_SIGN_IN };
  const github = integrations.filter((entry) => entry.provider === "github");
  const connected = github.find((entry) => entry.state === "connected");
  if (connected) return { ok: true, title, detail: `Connected${connected.account ? ` as ${cleanLine(connected.account, 80)}` : ""}.` };
  const state = github[0]?.state ?? "notConfigured";
  return {
    ok: false,
    title,
    detail: state === "notInstalled" ? "The GitHub CLI (gh) is not installed on the server." : "Not signed in.",
    next: state === "notInstalled" ? `Install the GitHub CLI (gh) on the daemon's PATH. ${GH_SIGN_IN}` : GH_SIGN_IN,
  };
}

/** Each agent the server offers, with whether it can run now, read
    the same way `termloopctl teams status` reads the evaluator agent. `auth` is null when
    the sign-in states could not be read. */
export function agentChoices(capabilities: readonly AgentCapabilityDto[], auth: readonly AgentAuthStatusDto[] | null): readonly SetupAgent[] {
  return capabilities.filter((capability) => capability.models.length > 0).map((capability) => {
    const label = cleanLine(capability.label, 60) || cleanLine(capability.agent_id, 60);
    const known = capability.agent_id === "claude" || capability.agent_id === "codex";
    if (!capability.available) {
      return {
        agentId: capability.agent_id, label, models: capability.models, reasoning: capability.reasoning, modelReasoning: capability.model_reasoning ?? [], usable: false,
        check: {
          ok: false, title: label, detail: "Not installed on the server.",
          next: known ? `termloopctl agent install --agent ${capability.agent_id}, then termloopctl agent status` : `Install the ${label} CLI on the daemon's PATH and restart the daemon.`,
        },
      };
    }
    const state = auth?.find((entry) => entry.agentId === capability.agent_id)?.authState;
    if (state === "signedOut") {
      return {
        agentId: capability.agent_id, label, models: capability.models, reasoning: capability.reasoning, modelReasoning: capability.model_reasoning ?? [], usable: false,
        check: {
          ok: false, title: label, detail: "Installed, not signed in.",
          next: known ? `termloopctl agent login --agent ${capability.agent_id}` : `Sign in ${label} as the OS user the daemon runs as.`,
        },
      };
    }
    return {
      agentId: capability.agent_id, label, models: capability.models, reasoning: capability.reasoning, modelReasoning: capability.model_reasoning ?? [], usable: true,
      check: state === "signedIn"
        ? { ok: true, title: label, detail: "Installed and signed in." }
        : { ok: null, title: label, detail: auth === null ? "Installed; the dashboard could not read whether it is signed in." : "Installed; the server could not tell whether it is signed in." },
    };
  });
}
