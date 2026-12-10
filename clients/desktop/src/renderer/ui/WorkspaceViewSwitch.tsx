import { Icon, agentIconName, type IconName } from "./Icon.js";
import type { AgentCapabilityDto } from "@termloop/contract/current";
import type { SidebarView } from "../all-projects-view-memory.js";
import type { ReactNode } from "react";
import type { QuickActionShortcut } from "../quick-action-shortcuts.js";
import { groupQuickActionShortcuts } from "../quick-action-shortcut-order.js";
import { AgentLaunchButton } from "./AgentLaunchButton.js";
import { QuickActionShortcutIcon } from "./QuickActionShortcutIcon.js";
import { QuickActionShortcutLaunchers, type QuickActionShortcutLaunchersProps } from "./QuickActionShortcutLaunchers.js";

export type { WorkspaceView } from "../workspace-view-memory.js";

export function WorkspaceViewSwitch({ view, viewActive = true, disabled, agents = [], select, launchTerminal, launchAgent, setupDevServer, runDevServer, attentionCount = 0, taskAttentionCount = 0, showAllProjects = false, otherProjectsAttentionCount = 0, viewAction, settingsAction, setupAgents, workflowLauncher, shortcutLaunchers, providerShortcuts = [], configureAgent }: {
  view: SidebarView;
  /// False while another rail (Skills, MCP, Prompts) owns the sidebar: the bar
  /// keeps its place and its launch actions, but no tab claims to be showing
  /// what is below it.
  viewActive?: boolean;
  disabled: boolean;
  agents?: readonly AgentCapabilityDto[];
  select(view: SidebarView): void;
  launchTerminal(): Promise<void>;
  launchAgent(agentId: string): Promise<void>;
  workflowLauncher?: ReactNode;
  shortcutLaunchers?: Omit<QuickActionShortcutLaunchersProps, "capabilities" | "disabled">;
  providerShortcuts?: readonly QuickActionShortcut[];
  configureAgent?: ((agentId: string) => void) | undefined;
  setupAgents?(): void;
  /// Present only until this Project has a dev server to run. It states the
  /// whole offer in words because nothing on screen has taught the icon yet.
  setupDevServer?: (() => void) | undefined;
  /// Replaces that offer once the dev server exists: the same slot, now a bare
  /// RUN button that starts it in the Project's own checkout. A Project has one
  /// dev server, so the slot itself identifies it and the name it runs lives in
  /// the tooltip and the accessible label instead of spending rail width.
  /// `edit` opens its settings — the only Project-level route to them, and to
  /// Improve with agent.
  runDevServer?: { name: string; running: boolean; start(): void; edit(): void } | undefined;
  /// Live agents waiting on the user. Every tab marks waiting work with the
  /// same dot rather than a number: the count is for assistive technology,
  /// the glance only needs to know that someone is waiting.
  attentionCount?: number;
  /// The subset of those agents running inside a Task, so the Tasks tab lights
  /// up too even while another view has the rail.
  taskAttentionCount?: number;
  /// Offers the cross-Project agent view. It compares Projects, so the caller
  /// leaves it off until there is more than one.
  showAllProjects?: boolean;
  /// Live agents waiting on the user in Projects other than the selected one:
  /// the waiting work no other tab on this bar can show.
  otherProjectsAttentionCount?: number;
  /// The selected view's one primary action — Create Task, agent search —
  /// rendered beside the tabs. The rails below carry no title row of their
  /// own, so this slot is where those actions live. The bar is two rows: the
  /// tabs and this action say what the rail shows, with the Project's dev
  /// server slot at its far edge; the launch row beneath (terminal, agents,
  /// history) starts Sessions. One row could not hold both at the default width.
  viewAction?: { label: string; icon: IconName; run(): void; pressed?: boolean; disabled?: boolean } | undefined;
  /// A trailing settings destination for the selected view. It stays at the
  /// far edge so Create Task remains beside the Tasks tab.
  settingsAction?: { label: string; icon: IconName; run(): void; pressed?: boolean; disabled?: boolean } | undefined;
}) {
  const selected = (candidate: SidebarView) => viewActive && view === candidate;
  return (
    <div className="workspace-view-bar">
      <div className="workspace-view-row">
        <div className="workspace-view-switch" role="tablist" aria-label="Workspace view">
          <button
            type="button"
            role="tab"
            aria-label="All active agents view"
            aria-selected={selected("agents")}
            className={selected("agents") ? "selected" : undefined}
            title="All active agents"
            onClick={() => select("agents")}
          ><Icon name="agent" /><span className="workspace-view-label">Agents</span>{attentionCount > 0 ? <span className="workspace-view-attention" role="img" aria-label={`${attentionCount} agents need you`} /> : null}</button>
          <button
            type="button"
            role="tab"
            aria-label="Tasks and Sessions view"
            aria-selected={selected("overview")}
            className={selected("overview") ? "selected" : undefined}
            title="Tasks and Sessions"
            onClick={() => select("overview")}
          ><Icon name="task" /><span className="workspace-view-label">Tasks</span>{taskAttentionCount > 0 ? <span className="workspace-view-attention" role="img" aria-label={`${taskAttentionCount} Tasks need you`} /> : null}</button>
          {showAllProjects ? <button
            type="button"
            role="tab"
            aria-label="Agents across all Projects view"
            aria-selected={selected("allProjects")}
            className={selected("allProjects") ? "selected" : undefined}
            title="Agents across all Projects, grouped by state"
            onClick={() => select("allProjects")}
          ><Icon name="layers" /><span className="workspace-view-label">All</span>{otherProjectsAttentionCount > 0 ? <span className="workspace-view-attention" role="img" aria-label={`${otherProjectsAttentionCount} agents in other Projects need you`} /> : null}</button> : null}
      </div>
      {viewAction ? (
        <button
          type="button"
          className="workspace-view-action"
          title={viewAction.label}
          aria-label={viewAction.label}
          aria-pressed={viewAction.pressed}
          disabled={viewAction.disabled}
          onClick={viewAction.run}
        ><Icon name={viewAction.icon} /></button>
      ) : null}
      {setupDevServer || runDevServer ? (
        <span className="workspace-dev-server-slot">
          {setupDevServer ? (
            <button
              type="button"
              className="setup-dev-server"
              title="Describe this Project's dev server once, then start it here or in any Task"
              disabled={disabled}
              onClick={setupDevServer}
            ><Icon name="play" />Set up dev server</button>
          ) : runDevServer ? (
            <span className="run-dev-server-chip">
              <button
                type="button"
                className={`setup-dev-server run-dev-server${runDevServer.running ? " running" : ""}`}
                title={runDevServer.running
                  ? `${runDevServer.name} is already running in this Project's checkout — opens its terminal`
                  : `Start ${runDevServer.name} in this Project's own checkout`}
                aria-label={runDevServer.running
                  ? `Open the running ${runDevServer.name}`
                  : `Run ${runDevServer.name} in this Project's own checkout`}
                disabled={disabled}
                onClick={runDevServer.start}
                onContextMenu={(event) => { event.preventDefault(); runDevServer.edit(); }}
              >{runDevServer.running
                ? <span className="run-dev-server-dot" aria-hidden="true" />
                : <Icon name="play" />}<span className="run-dev-server-label">RUN</span></button>
              <button
                type="button"
                className="run-dev-server-edit"
                title={`Edit ${runDevServer.name}`}
                aria-label={`Edit run configuration ${runDevServer.name}`}
                disabled={disabled}
                onClick={runDevServer.edit}
              ><Icon name="edit" /></button>
            </span>
          ) : null}
        </span>
      ) : null}
      {settingsAction ? (
        <button
          type="button"
          className="workspace-view-action settings"
          title={settingsAction.label}
          aria-label={settingsAction.label}
          aria-pressed={settingsAction.pressed}
          disabled={settingsAction.disabled}
          onClick={settingsAction.run}
        ><Icon name={settingsAction.icon} /><span className="workspace-view-settings-label">{settingsAction.label}</span></button>
      ) : null}
      </div>
      <div className="workspace-launch-actions" aria-label="Launch Session">
        <span className="workspace-session-launchers">
        <button id="new-terminal" type="button" title="New Terminal" aria-label="New Terminal" disabled={disabled} onClick={() => void launchTerminal()}><Icon name="terminal" /></button>
        {groupQuickActionShortcuts(shortcutLaunchers?.shortcuts ?? [], agents.map((agent) => agent.agent_id)).map((group) => {
          const agent = agents.find((item) => item.agent_id === group.agentId);
          const shortcut = providerShortcuts.find((item) => item.agentId === group.agentId);
          const title = agent && !agent.available
            ? `${agent.label} CLI unavailable — set up in Settings`
            : `New ${shortcut?.name ?? agent?.label} Session${agent?.integration_level === "launchOnly" ? " (launch only)" : ""}`;
          return <span className="workspace-agent-launch-group" key={group.agentId}>{agent ? <AgentLaunchButton
            type="button"
            className={agent.agent_id}
            title={`${title}${configureAgent ? "\nHold or right-click to configure" : ""}`}
            aria-label={title}
            disabled={disabled || (!agent.available && !setupAgents)}
            onClick={() => agent.available ? void launchAgent(agent.agent_id) : setupAgents?.()}
            configure={configureAgent ? () => configureAgent(agent.agent_id) : undefined}
          >{shortcut ? <QuickActionShortcutIcon agentId={agent.agent_id} icon={shortcut.icon} /> : <Icon name={agentIconName(agent.agent_id)} />}</AgentLaunchButton> : null}
            {shortcutLaunchers ? <QuickActionShortcutLaunchers {...shortcutLaunchers} shortcuts={group.shortcuts} capabilities={agents} disabled={disabled} /> : null}
          </span>;
        })}
        {workflowLauncher}
        <span className="workspace-history-separator" aria-hidden="true" />
        <button
          type="button"
          className={`workspace-history${selected("history") ? " selected" : ""}`}
          title="Session History"
          aria-label="Session History"
          aria-pressed={selected("history")}
          onClick={() => select("history")}
        ><Icon name="history" /></button>
        </span>
      </div>
    </div>
  );
}
