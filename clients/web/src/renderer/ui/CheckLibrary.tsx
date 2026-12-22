import { useId, useState } from "react";
import type { PlaybookCheckDto, PlaybookCheckListResult } from "@termloop/contract/current";
import { deterministicCheckLabel } from "../model/change-model.js";
import { cleanLine, cleanText } from "../model/untrusted.js";
import { questionProblem } from "../model/workflow-draft.js";
import type { CheckDraft, ChecksResult, WorkflowPort } from "../state/workflow.js";
import type { Loaded } from "./parts.js";

const CHECK_NAME_MAX = 80;

/** The questions steps can copy. Everyone sees them; `edit` lets an admin
    change the Project's own. */
export function CheckLibrary(props: {
  projectId: string;
  checks: Loaded<PlaybookCheckListResult>;
  edit: Readonly<{ port: WorkflowPort; connected: boolean }> | null;
  onListed: (checks: PlaybookCheckListResult) => void;
  onReload: () => void;
}) {
  const { projectId, checks, edit } = props;
  const [opened, setOpened] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (checks.kind === "loading") return null;
  if (checks.kind === "failed") {
    return <section className="detail-section"><h3 className="section-title">Checks</h3><p className="quiet" role="status">{checks.message} A step can still ask its own question.</p></section>;
  }
  const { revision, checks: listed } = checks.value;
  const run = (change: (port: WorkflowPort) => Promise<ChecksResult<PlaybookCheckListResult>>) => {
    if (!edit || busy) return;
    setBusy(true);
    setError(null);
    void change(edit.port).then((result) => {
      setBusy(false);
      if (result.ok) { setOpened(null); props.onListed(result.value); return; }
      setError(result.message);
      if (result.conflict) props.onReload();
    });
  };
  const save = (draft: CheckDraft) => run((port) => port.saveCheck(projectId, revision, draft));
  const disabled = busy || !edit?.connected;
  return <section className="detail-section">
    <h3 className="section-title">Checks</h3>
    <p className="field-hint">A Check is a yes/no question to use in more than one step. A step copies it when you pick it, so editing or deleting a Check changes no step.</p>
    <ul className="step-agents">
      {listed.map((check) => <li key={check.id}>
        <p><strong>{cleanLine(check.name, 80)}</strong> <span className="quiet">{check.builtIn ? "built in" : "this Project's"} · {check.kind === "agent" ? "answered by an agent" : "no agent"}</span></p>
        {opened === check.id
          ? <CheckForm check={check} disabled={disabled} onSave={save} onCancel={() => setOpened(null)} />
          : <p className="check-question">{check.deterministicCheck ? deterministicCheckLabel(check.deterministicCheck) : cleanText(check.question, 9_300)}</p>}
        {edit && !check.builtIn && opened !== check.id ? <div className="access-actions">
          {check.kind === "agent" ? <button type="button" className="button" disabled={disabled} onClick={() => setOpened(check.id)}>Edit</button> : null}
          <button type="button" className="button" disabled={disabled} onClick={() => run((port) => port.deleteCheck(projectId, revision, check.id))}>Delete</button>
        </div> : null}
      </li>)}
    </ul>
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    {!edit ? <p className="field-hint">Only an admin can change the Checks.</p>
      : opened === "" ? <CheckForm check={null} disabled={disabled} onSave={save} onCancel={() => setOpened(null)} />
      : <div className="access-actions"><button type="button" className="button" disabled={disabled} onClick={() => { setOpened(""); setError(null); }}>New Check</button></div>}
  </section>;
}

function CheckForm(props: { check: PlaybookCheckDto | null; disabled: boolean; onSave: (draft: CheckDraft) => void; onCancel: () => void }) {
  const { check } = props;
  const id = useId();
  const [name, setName] = useState(check?.name ?? "");
  const [question, setQuestion] = useState(check?.question ?? "");
  const problem = !name.trim() ? "Give the Check a name." : questionProblem(question);
  return <form className="access-form step-form" onSubmit={(event) => {
    event.preventDefault();
    if (!problem) props.onSave({ ...(check ? { id: check.id } : {}), name: name.trim(), kind: "agent", question: question.trim() });
  }}>
    <label htmlFor={`${id}-name`}>Name</label>
    <input id={`${id}-name`} value={name} maxLength={CHECK_NAME_MAX} onChange={(event) => setName(event.target.value)} />
    <label htmlFor={`${id}-question`}>Question: the answer is yes when</label>
    <textarea id={`${id}-question`} className="decide-reason" rows={4} value={question} onChange={(event) => setQuestion(event.target.value)} />
    <div className="access-actions">
      <button type="submit" className="button primary" disabled={props.disabled || problem !== null} title={problem ?? undefined}>Save Check</button>
      <button type="button" className="button" onClick={props.onCancel}>Cancel</button>
    </div>
  </form>;
}
