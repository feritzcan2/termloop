import assert from "node:assert/strict";
import test from "node:test";
// Contract tests check the exact schema; clients read tolerantly by default.
const validateMcpToolResult = (name, value) => validateMcpToolResultTolerant(name, value, true);
import {
  MCP_INTERACTIVE_TOOLS,
  MCP_IMPROVER_TOOLS,
  MCP_AGENT_CREATOR_TOOLS,
  MCP_STEWARD_TOOLS,
  MCP_HELPER_TOOLS,
  MCP_TOOL_DEFINITIONS,
  MCP_TOOLS,
  METHODS,
  validateMcpToolResult as validateMcpToolResultTolerant,
} from "../dist/current.js";

test("MCP role definitions are generated and excluded from control methods", () => {
  assert.deepEqual(MCP_INTERACTIVE_TOOLS, [
    "ask_to",
    "send_to_agent",
    "workflow_delegate",
    "workflow_step_complete",
    "playbook_step_read",
    "playbook_step_report",
    "propose_jira_task",
    "set_session_title",
  ]);
  assert.deepEqual(MCP_HELPER_TOOLS, ["ask_to", "send_to_agent", "reply_to_request"]);
  assert.deepEqual(MCP_IMPROVER_TOOLS, [
    "ask_to",
    "send_to_agent",
    "routine_report_read",
    "companion_transcript_read",
    "steward_transcript_tail_read",
    "configuration_version_read",
    "configuration_version_write",
    "configuration_version_patch",
  ]);
  assert.ok(!MCP_STEWARD_TOOLS.includes("steward_transcript_tail_read"));
  assert.deepEqual(MCP_AGENT_CREATOR_TOOLS, ["ask_to", "send_to_agent", "agent_library_read", "agent_profile_create"]);
  assert.ok(MCP_STEWARD_TOOLS.includes("task_create"));
  assert.ok(MCP_STEWARD_TOOLS.includes("send_to_agent"));
  assert.ok(MCP_STEWARD_TOOLS.includes("task_agent_start"));
  assert.ok(MCP_STEWARD_TOOLS.includes("task_set_jira_url"));
  assert.ok(!MCP_STEWARD_TOOLS.includes("project_branch_read"));
  assert.ok(!MCP_STEWARD_TOOLS.includes("task_worktree_provision"));
  assert.ok(!MCP_STEWARD_TOOLS.includes("task_agent_launch"));
  assert.ok(!MCP_STEWARD_TOOLS.includes("ask_to"));
  assert.ok(MCP_STEWARD_TOOLS.includes("task_agent_transcript_tail_read"));
  assert.ok(MCP_STEWARD_TOOLS.includes("task_agent_request"));
  assert.ok(MCP_STEWARD_TOOLS.includes("steward_next_assignment"));
  assert.ok(MCP_STEWARD_TOOLS.includes("steward_complete_assignment"));
  assert.ok(MCP_TOOLS.every((tool) => !METHODS.includes(tool)));
  assert.equal(MCP_TOOL_DEFINITIONS[0].inputSchema.properties.message.maxLength, 32768);
  assert.equal(MCP_TOOL_DEFINITIONS[0].inputSchema.properties.conversationId.maxLength, 128);
  const workflowCompletion = MCP_TOOL_DEFINITIONS.find((tool) => tool.name === "workflow_step_complete");
  assert.ok(workflowCompletion);
  assert.deepEqual(workflowCompletion.inputSchema.required, ["outcome", "summary"]);
  assert.equal(workflowCompletion.inputSchema.properties.summary.maxLength, 2048);
});

test("MCP result validation is generated and strict", () => {
  assert.equal(validateMcpToolResult("ask_to", {
    requestId: "request-1",
    conversationId: "conversation-1",
    status: "completed",
  }), true);
  assert.equal(validateMcpToolResult("ask_to", {
    requestId: "request-1",
    conversationId: "conversation-1",
    status: "unknown",
  }), false);
  assert.equal(validateMcpToolResult("ask_to", {
    requestId: "request-1",
    conversationId: "conversation-1",
    status: "completed",
    message: "answers are pushed, not returned by ask_to",
  }), false);
});

test("Ask-To advertises independent defaults and user-requested initial selection", () => {
  const definition = MCP_TOOL_DEFINITIONS.find((tool) => tool.name === "ask_to");
  const { properties, required, allOf } = definition.inputSchema;
  assert.deepEqual(required, ["target", "message"]);
  assert.equal(properties.model.default, "default");
  assert.equal(properties.reasoning.default, "default");
  for (const model of ["gpt-6.3-astra", "gpt-6.2-sol", "gpt-6.2-astra", "gpt-6.1-terra", "gpt-6-astra", "gpt-6.1-sol", "gpt-6-sol", "gpt-6-luna"]) {
    assert.ok(properties.model.enum.includes(model));
  }
  assert.deepEqual(properties.reasoning.enum, ["default", "low", "medium", "high", "xhigh", "max"]);
  assert.match(definition.description, /only when the user explicitly requests/);
  assert.match(definition.description, /Never infer or choose a non-default setting/);
  for (const target of ["claude", "codex"]) {
    const rule = allOf.find((rule) => rule.if.properties?.target?.const === target);
    for (const model of ["gpt-6.3-astra", "gpt-6.2-sol", "gpt-6.2-astra", "gpt-6.1-terra", "gpt-6-astra", "gpt-6.1-sol", "gpt-6-sol", "gpt-6-luna"]) {
      assert.equal(rule.then.properties.model.enum.includes(model), target === "codex");
    }
    assert.equal(rule.then.properties.model.enum.includes("opus"), target === "claude");
  }
  const reuse = allOf.find((rule) => rule.if.required.includes("conversationId"));
  assert.equal(reuse.then.additionalProperties, false);
  assert.equal(Object.hasOwn(reuse.then.properties, "model"), false);
  assert.equal(Object.hasOwn(reuse.then.properties, "reasoning"), false);
});

test("send_to_agent accepts exact Session IDs and typed delivery outcomes", () => {
  const sessionId = "123e4567-e89b-42d3-a456-426614174000";
  const definition = MCP_TOOL_DEFINITIONS.find((tool) => tool.name === "send_to_agent");
  assert.ok(definition);
  assert.match(definition.description, /any Project, Task, checkout, or worktree/);
  assert.equal(validateMcpToolResult("send_to_agent", { sessionId, status: "delivered" }), true);
  assert.equal(validateMcpToolResult("send_to_agent", {
    sessionId,
    status: "failed",
    reason: "targetAgentTurnFailed",
    suggestedAction: "waitForUser",
    message: "The target Agent's previous turn failed.",
  }), true);
  assert.equal(validateMcpToolResult("send_to_agent", { sessionId, status: "failed" }), false);
  assert.equal(validateMcpToolResult("send_to_agent", {
    sessionId,
    status: "delivered",
    reason: "targetAgentTurnFailed",
  }), false);
  assert.equal(validateMcpToolResult("send_to_agent", { sessionId, status: "pending" }), false);
});

test("task_agent_request is exact-step scoped and returns a typed handoff outcome", () => {
  const sessionId = "123e4567-e89b-42d3-a456-426614174000";
  const definition = MCP_TOOL_DEFINITIONS.find((tool) => tool.name === "task_agent_request");
  assert.ok(definition);
  assert.deepEqual(definition.inputSchema.required, ["checkId", "taskId", "sessionId", "message"]);
  assert.equal(definition.inputSchema.properties.message.maxLength, 8192);
  assert.match(definition.description, /exact focused Task/);
  assert.equal(validateMcpToolResult("task_agent_request", { sessionId, status: "submitting" }), true);
  assert.equal(validateMcpToolResult("task_agent_request", { sessionId, status: "pending" }), false);
});

test("Steward Task Agent results validate provider/model pairs", () => {
  const result = {
    taskId: "task-1",
    sessionId: "session-1",
    branchName: "termloop/task-1",
    worktreePath: "/tmp/task-1",
    agentId: "claude",
    model: "opus",
    permission: "default",
    reasoning: "default",
    assignmentDelivered: true,
    reusedSession: false,
    status: "ready",
  };
  assert.equal(validateMcpToolResult("task_agent_start", result), true);
  for (const model of ["gpt-6.3-astra", "gpt-6.2-sol", "gpt-6.2-astra", "gpt-6.1-terra", "gpt-6-astra", "gpt-6.1-sol"]) {
    assert.equal(validateMcpToolResult("task_agent_start", {
      ...result,
      agentId: "codex",
      model,
      reasoning: "max",
    }), true);
  }
  assert.equal(validateMcpToolResult("task_agent_start", {
    ...result,
    agentId: "codex",
  }), false);
});
