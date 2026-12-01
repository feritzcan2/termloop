import { useEffect, useState } from "react";
import type { PlaybookStewardDelivery } from "@termloop/contract/current";

import {
  PLAYBOOK_STEWARD_DELIVERIES,
  playbookStewardDeliveryDescription,
  playbookStewardDeliveryLabel,
} from "./playbook-policy.js";
import "./playbook-check.css";

/** When one Playbook step's unpassed check is handed to the Steward. */
export function PlaybookStewardDeliverySelector({
  stewardDelivery,
  busy,
  save,
}: {
  stewardDelivery: PlaybookStewardDelivery;
  busy: boolean;
  save(stewardDelivery: PlaybookStewardDelivery): Promise<void>;
}) {
  const [choice, setChoice] = useState(stewardDelivery);
  useEffect(() => { setChoice(stewardDelivery); }, [stewardDelivery]);
  return <div className="ap-section ap-step-check">
    <span className="ap-label">When the check does not pass</span>
    <div className="ap-step-check-fields">
      <label>Wake the Steward
        <select aria-label="Steward delivery" value={choice} disabled={busy}
          onChange={(event) => setChoice(event.target.value as PlaybookStewardDelivery)}>
          {PLAYBOOK_STEWARD_DELIVERIES.map((delivery) => <option key={delivery} value={delivery}>
            {playbookStewardDeliveryLabel(delivery)}</option>)}
        </select>
      </label>
      <button type="button" className="ap-btn primary" disabled={busy || choice === stewardDelivery}
        onClick={() => void save(choice)}>Save</button>
    </div>
    <p className="ap-hint">{playbookStewardDeliveryDescription(choice)}</p>
  </div>;
}
