import { formatAgo, formatTimestamp } from "../model/duration.js";
import type { SentMessage } from "../model/developer-message.js";
import { routeHref } from "../state/route.js";

/** The messages behind the number on a card: to whom, about what, and
    when. */
export function SentMessages(props: { messages: readonly SentMessage[]; projectId: string; now: number; /** Everything about the step. */ onAll: () => void }) {
  const { messages, projectId } = props;
  return <div className="step-panel">
    <section className="step-changes counted">
      <h4><span>{messages.length} sent</span><button type="button" className="link-button" onClick={props.onAll}>About this step</button></h4>
      <ul>
        {messages.map(({ key, taskId, to, change, atEpochMs }) => <li key={key}>
          <strong>{to.name}</strong>{to.where ? <span className="quiet"> {to.where}</span> : null}
          <p><a href={routeHref({ view: "change", projectId, taskId })}>{change}</a></p>
          <p className="quiet"><time dateTime={new Date(atEpochMs).toISOString()} title={formatTimestamp(atEpochMs)}>{formatAgo(atEpochMs, props.now)}</time></p>
        </li>)}
      </ul>
    </section>
  </div>;
}
