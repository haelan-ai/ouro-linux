// SPDX-License-Identifier: MPL-2.0

// A run's steps as a record keeps them: its `steps` list, each item the call made and what came back.
import { useState, type ReactNode } from "react";
import { Disclosure } from "./Disclosure";
import type { Assessment, RecordInfo, Review } from "./api";
import { items, value } from "./fields";
import { LOOKING } from "./investigation";

/** The human judgment belongs to this view of this reply only. It
 *  never changes the node, the undo note or the evidence grade. */
function Clarification({ mark }: { mark: NonNullable<Assessment["clarification"]> }) {
  const [review, setReview] = useState<"pass" | "fail" | null>(null);
  if (mark.status !== "pending") return <dd className={mark.status}>{mark.text}</dd>;
  return <dd>
    {review === null ? <>
      <div>{mark.text}</div>
      <div className="actions">
        <button type="button" className="btn small" onClick={() => setReview("pass")}>Yes</button>
        <button type="button" className="btn small" onClick={() => setReview("fail")}>No</button>
      </div>
    </> : <>
      <span className={review}>{review === "pass" ? "Pass" : "Fail"} · Your review</span>{" "}
      <button type="button" className="link" onClick={() => setReview(null)}>Review again</button>
    </>}
    <div className="count">This view only</div>
  </dd>;
}

/** Recovery needs its own evidence even after a proposal passes. */
export function Marks({ grade, investigation, preview }: {
  grade: Assessment; investigation: string; preview: Pick<Review, "edit" | "parent"> | null | undefined;
}) {
  // A completed removal can no longer be previewed on live settings.
  // Show it as a historical result only when no preview is on screen.
  if (grade.id !== investigation || (preview !== undefined && grade.edit !== (preview?.edit ?? null))) {
    return <p className="error">This grade belongs to a different investigation or edit.</p>;
  }
  if (preview && grade.parent !== null && preview.parent !== grade.parent) {
    return <p className="error">The configuration has changed. Review the proposal again.</p>;
  }
  return (
    <dl className="marks" aria-label="Drill results" aria-live="polite">
      <dt>Investigation</dt><dd className={grade.investigation.status}>{grade.investigation.text}</dd>
      {grade.clarification ? <>
        <dt>Clarification</dt>
        <Clarification key={JSON.stringify([investigation, grade.clarification.text])} mark={grade.clarification} />
      </> : <>
        <dt>Proposal</dt><dd className={grade.proposal.status}>{grade.proposal.text}</dd>
        <dt>Recovery</dt><dd className={grade.recovery.status}>{grade.recovery.text}</dd>
        <dt>Correction</dt><dd className={grade.correction.status}>{grade.correction.text}</dd>
      </>}
    </dl>
  );
}

/** The dock follows every published request for this agent. Keep the
 *  evidence and controls in the full view of that particular request. */
export function ActiveRequest({ of, onOpen }: { of: RecordInfo; onOpen: () => void }) {
  const text = value(of, "text") || of.id;
  return <article>
    <header>
      <strong className="one-line" title={text}>{text}</strong>
      <button type="button" className="btn small" onClick={onOpen}>View request</button>
    </header>
    <Progress of={of} compact />
  </article>;
}

/** Keep the current activity and newest result visible while a reader opens
 *  earlier steps. A step is a published report, never a prediction about
 *  the next call or the time left. */
export function Progress({ of, stop, compact, inlineContext = !compact }: {
  of: RecordInfo; stop?: ReactNode; inlineContext?: boolean; compact?: boolean;
}) {
  const steps = items(of, "steps");
  const phase = value(of, "phase");
  const outcome = value(of, "outcome");
  const running = phase === LOOKING;
  const call = running && value(of, "call");
  const current = call ? oneLine(call) : undefined;
  const previous = compact && !call && steps[steps.length - 1]?.call;
  const last = previous && oneLine(previous);
  const stopped = phase === "failed" || outcome === "gave-up";
  const cancellation = value(of, "cancellation");
  const status = cancellation ? (running ? "Stopping investigation" : "Investigation stopped")
    : running ? value(of, "activity") ?? "Activity not reported"
    : phase === "failed" ? "Request failed"
    : outcome === "gave-up" ? "Investigation stopped"
    : outcome ?? phase ?? "Status unavailable";
  return (
    <div className="progress">
      <div role="status">
        <div className={stopped ? "error" : "asking"}>
          {running && <span className="spin" aria-hidden="true" />}
          <span>{status}{running && <Prompt of={of} />}</span>
        </div>
        {current && <div className="mono" title={compact ? current : undefined}>{current}</div>}
        {stopped && <div className="error">{value(of, "reason")}</div>}
        {(!compact || steps.length > 0) && <div className="count">{steps.length === 0
          ? "No steps reported" : `${steps.length} ${steps.length === 1 ? "step" : "steps"} reported`}
          {last && <> · Last <span className="mono" title={last}>{last}</span></>}
        </div>}
      </div>
      {running && !cancellation && value(of, "cancellable") === "yes" && stop}
      {!compact && steps.length > 0 && <Reports steps={steps} latest />}
      {inlineContext && <Context of={of} running={running} />}
    </div>
  );
}

function count(of: RecordInfo | null | undefined, field: string) {
  const text = of && value(of, field);
  return text && /^\d+$/.test(text) && Number.isSafeInteger(Number(text)) ? Number(text) : undefined;
}

// A prompt is just the new input on this turn. Keep it separate from
// context occupancy, which also counts earlier turns and generation.
export function Prompt({ of }: { of: RecordInfo }) {
  const processed = count(of, "prompt_processed");
  const total = count(of, "prompt_total");
  if (value(of, "phase") !== LOOKING || !processed || !total || processed >= total) return null;
  const tokens = `${processed.toLocaleString("en-US")} of ${total.toLocaleString("en-US")} tokens`;
  return <span className="prompt-count" role="progressbar" aria-live="off" aria-label="Prompt tokens processed"
    aria-valuenow={processed} aria-valuemax={total} aria-valuetext={tokens}> · {tokens}</span>;
}

// Occupancy can fall when a prompt is rebuilt.
// Keep frequent samples outside the live region that announces activity.
export function Context({ of, running }: { of?: RecordInfo | null; running: boolean }) {
  const used = count(of, "context_used");
  const capacity = count(of, "context_capacity");
  const retries = count(of, "context_retries");
  if (used === undefined || !capacity || used > capacity) {
    return <Disclosure kind="context-ring" label="Context usage unavailable" icon={
      <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="8" cy="8" r="6" stroke="currentColor" strokeDasharray="2 2" fill="none" />
      </svg>
    }>No context sample reported</Disclosure>;
  }
  const tokens = `${used.toLocaleString("en-US")} of ${capacity.toLocaleString("en-US")} tokens`;
  const label = running ? "Context" : "Last context sample";
  const retry = retries ? `${retries} ${retries === 1 ? "retry" : "retries"} after a full context` : "";
  const percent = used / capacity * 100;
  return (
    <Disclosure kind="context-ring" label={[label, tokens, retry].filter(Boolean).join(", ")} icon={
      <svg width="16" height="16" viewBox="0 0 16 16" fill="none" strokeWidth="2" aria-hidden="true">
        <circle cx="8" cy="8" r="6" stroke="currentColor" opacity=".25" />
        <circle cx="8" cy="8" r="6" stroke="currentColor" transform="rotate(-90 8 8)"
          pathLength="100" strokeDasharray={`${percent} 100`} />
      </svg>
    }>
      <div>{label} · {Math.round(percent)}% used</div>
      <div className="facts">{tokens}</div>
      {retry && <div className="facts">{retry}</div>}
    </Disclosure>
  );
}

/** A run's steps as a person reads them: each call on one line, its answer a click away. */
export function Steps({ of }: { of: RecordInfo }) {
  const steps = items(of, "steps");
  return steps.length ? <Reports steps={steps} /> : <>—</>;
}

function Reports({ steps, latest }: { steps: Record<string, string>[]; latest?: boolean }) {
  return (
    <ol className="mono" reversed={latest} start={latest ? steps.length : 1} style={latest ? undefined : { margin: 0, paddingLeft: 18 }}>
      {(latest ? steps.slice().reverse() : steps).map((step, i) => (
        <li key={latest ? steps.length - i : i + 1}>
          <details open={latest && i === 0}>
            <summary>{oneLine(step.call ?? "")}</summary>
            <pre className="doc">{step.answer || "No result reported"}</pre>
          </details>
        </li>
      ))}
    </ol>
  );
}

/** A call as one line: its name, then the values it was given. Text that isn't a call stays as written. */
export function oneLine(call: string): string {
  try {
    const { name, arguments: given, parameters } = JSON.parse(call) as {
      name?: string; arguments?: Record<string, unknown>; parameters?: Record<string, unknown>;
    };
    const values = Object.values(given ?? parameters ?? {}).map((v) => (typeof v === "string" ? v : JSON.stringify(v)));
    return [name ?? call, ...values].join(" ");
  } catch {
    return call;
  }
}
