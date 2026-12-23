// SPDX-License-Identifier: MPL-2.0

import type { RecordInfo } from "./api";
import { Chip } from "./Chip";
import { local, value, values } from "./fields";
import { FIXES, declined, followup, namesFinding, recurrence, repairEvidence } from "./investigation";
import type { Open } from "./open";

export type OpenAssessment = (target: Omit<Open, "at">) => void;

function AssessmentPhase({ phase }: { phase: string }) {
  return <Chip met={phase === "ready" ? true : phase === "unready" || phase === "failed" ? false : undefined}>
    {phase}
  </Chip>;
}

/** Use the limited space in the dock to show what the operator is waiting for.
 *  The expanded assessment still shows the node's reported phase. */
export function AssessmentSummary({ record }: { record: RecordInfo }) {
  const repair = repairEvidence(record);
  const phase = value(record, "phase") || "unknown";
  return <>Current assessment {repair?.evidence === "awaiting" ? <Chip>awaiting evidence</Chip>
    : repair?.evidence === "reported" ? <Chip>awaiting recovery</Chip>
    : repair?.awaitingConfirmation ? <Chip>ready · unverified</Chip>
    : repair?.evidence === "missing" ? <Chip>missing evidence</Chip>
    : <AssessmentPhase phase={phase} />}</>;
}

export function FollowupPhase({ phase }: { phase: string }) {
  return <Chip met={phase === "verified" ? true : phase === "returned" ? false : undefined}>{phase}</Chip>;
}

/** Describe the exact interval, including windows that span a fraction of an hour. */
function interval(seconds: number, count = false) {
  if (seconds === 0) return "0 seconds";
  for (const [size, unit] of [[86400, "day"], [3600, "hour"], [60, "minute"]] as const) {
    if (seconds === size) return count ? `1 ${unit}` : unit;
    if (seconds % size === 0) return `${seconds / size} ${unit}s`;
  }
  return seconds === 1 ? (count ? "1 second" : "second") : `${seconds} seconds`;
}

/** Keep the operator's measured interval separate from current health.
 *  Opening its evidence is a read, independent of proposal review. */
export function Followup({ record, onRecord }: { record: RecordInfo; onRecord?: OpenAssessment }) {
  const observation = followup(record);
  if (!observation) return <div className="assessment">
    <strong className="mono">{value(record, "agent")}</strong>
    <span className="count">Follow-up evidence incomplete.</span>
  </div>;
  const { agent, origin, phase, target, conditions, started, window, evidence } = observation;
  return <div className="assessment">
    <header>
      <strong className="mono">{agent}</strong>
      <FollowupPhase phase={phase} />
      <span className="mono">{target}{evidence && ` · revision ${evidence.revision}`}</span>
      {onRecord && <button type="button" className="btn small"
        onClick={() => onRecord({ point: record.point, id: record.id })}>View record</button>}
    </header>
    <span className="count">{origin === "recovery" ? "After recovery" : "After preventive change"} · {local(started)}</span>
    <p className="mono">{conditions.join(", ")}</p>
    {evidence && <p className="mono">{evidence.input}</p>}
    {observation.phase === "observing" && <p>{!evidence ? `Observation window of ${interval(window, true)}.`
      : evidence.first ? `Observation ${evidence.first} received. Waiting for the next independent observation.`
      : "Waiting for a fresh observation."}</p>}
    {observation.phase === "verified" && evidence &&
      <p>Verified by observations {evidence.first} and {evidence.confirmation}.</p>}
    {observation.phase === "quiet" && <p>No failure observed for {interval(observation.elapsed, true)}.</p>}
    {observation.phase === "returned" && <p><span className="mono">{observation.failed}</span> failed again
      {observation.elapsed ? ` after ${interval(observation.elapsed, true)}.` : " within the first second."}</p>}
    {observation.phase === "unknown" && <p>Observation interrupted.
      {observation.elapsed > 0 && ` Observed for at least ${interval(observation.elapsed, true)}.`}</p>}
  </div>;
}

/** The assessment selects a single background run. A similar question,
 *  a newer run or an earlier incident cannot supply a missing finding. */
export function Assessment({ record, investigations, onOpen, onIncident }: {
  record: RecordInfo; investigations: RecordInfo[] | undefined; onOpen: OpenAssessment;
  onIncident?: (id: string) => void;
}) {
  const agent = value(record, "agent");
  if (!agent || agent !== record.id) return null;
  const phase = value(record, "phase") || "unknown";
  const request = value(record, "request");
  const unmet = values(record, "unmet");
  const pattern = recurrence(record);
  const repair = repairEvidence(record);
  if (pattern === null) return <div className="assessment">
    <strong className="mono">{agent}</strong>
    <span className="count">Incident history incomplete or expired.</span>
  </div>;
  const run = investigations?.find((r) => namesFinding(record, r));
  return <div className="assessment">
    <header>
      <strong className="mono">{agent}</strong>
      {pattern && <Chip met>ready now</Chip>}
      {pattern && phase === "failed" ? <Chip met={false}>Investigation failed</Chip> : <AssessmentPhase phase={phase} />}
      {unmet.length > 0 && <span className="count">Unmet</span>}
      {unmet.map((condition) => <Chip key={condition} met={false}>{condition}</Chip>)}
      {run && <button type="button" className="btn small"
        onClick={() => onOpen({ of: agent, id: run.id })}>View investigation</button>}
      {request && (phase === "investigating" || phase === "failed" || repair?.awaitingConfirmation) &&
        <button type="button" className="btn small"
          onClick={() => onOpen({ of: agent, id: "", published: request })}>View request</button>}
    </header>
    {repair === null && <span className="count">Repair evidence incomplete.</span>}
    {repair && <>
      <p>{repair.evidence === "awaiting" ? "Waiting for a fresh observation."
        : repair.evidence === "reported" ? `Observation ${repair.observation} succeeded. Waiting for the condition to recover.`
        : repair.evidence === "failure" ? `Observation ${repair.observation} confirmed the failure.`
        : repair.awaitingConfirmation ? "The confirming observation is missing. Recovery is unverified."
        : "A required observation or condition report is missing. Recovery is unverified."}</p>
      <p className="mono">{repair.target} · revision {repair.revision}</p>
      <p className="mono">{repair.input}</p>
    </>}
    {pattern && <>
      <p><span className="mono">{pattern.condition}</span> failed at least {pattern.incidents.length} times in the last {interval(pattern.seconds)}.
        {pattern.trend === "longer" && " The last three failures lasted progressively longer."}
        {pattern.trend === "closer" && " The last three failures started closer together."}
        {pattern.trend === "both" && " The last three failures started closer together and lasted progressively longer."}
      </p>
      <details className="incidents">
        <summary>Incident records</summary>
        <ol className="mono">{pattern.incidents.map((id) => <li key={id}>
          {onIncident ? <button type="button" className="link" onClick={() => onIncident(id)}>{id}</button> : id}
        </li>)}</ol>
      </details>
    </>}
    {phase === "assessed" && !run && <span className="count">
      {investigations ? "Investigation unavailable" : "Reading investigation…"}
    </span>}
    {run && <Finding run={run} />}
  </div>;
}

/** The proposal's recorded action and the model's explanation are
 *  separate. Only the investigation pane can open a review. */
function Finding({ run }: { run: RecordInfo }) {
  const outcome = value(run, "outcome") ?? "";
  const reason = value(run, "reason");
  if (outcome === "gave-up") return <p className="error">Investigation stopped. {reason}</p>;
  if (FIXES.includes(outcome)) {
    const hypothesis = value(run, "hypothesis");
    return <>
      {hypothesis && <p><strong>Model hypothesis</strong> {hypothesis}</p>}
      {declined(run) ? <span className="count">Proposal declined</span>
        : <p><strong>Proposed change</strong> {hypothesis && reason ? reason : "See investigation"}</p>}
    </>;
  }
  const finding = outcome === "answer" ? value(run, "answer") : outcome === "nothing" ? reason : undefined;
  return finding ? <p><strong>Agent finding</strong> {finding}</p> : null;
}
