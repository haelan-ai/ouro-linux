// SPDX-License-Identifier: MPL-2.0

import { useEffect, useRef, useState } from "react";
import {
  approve, cancelInvestigation, cancelReview, decline, forgetRequest, gradeDrill, pendingHistory,
  records as listRecords, report, review, text as readText, useReport, why,
  type Assessment, type Attempt, type RecordInfo, type Review, type Ticket,
} from "../api";
import { Chip } from "../Chip";
import { AnswerQuestion, listQuestions, Question, useQuestions } from "../Questions";
import { ago, items, local, value, values } from "../fields";
import { FieldInfo, TypeInfo, useSchema } from "../Info";
import { useChanged, useLiveness } from "../Changes";
import { useOpen, type Open } from "../open";
import { Cmd, Section } from "../Section";
import { Marks, Progress, Steps } from "../Steps";
import { EVERY } from "../read";
import { useAnswers, useReports } from "../reports";
import {
  ASKED, ASSESSMENT, CLARIFICATION, FIXES, INVESTIGATIONS, LOOKING, OPERATOR, awaitingReply, declined, investigationOf, linkedQuestions,
  openSelection, questionId, selectedRun, waiting, type Selection,
} from "../investigation";

/** Only the original request can report completion. Keep observing it after
 *  a successful stop, including any tool result already in flight. */
function StopInvestigation({ node, request }: { node: string; request: string }) {
  const stop = cancelInvestigation(node, request);
  const [state, setState] = useState<"ready" | "sending" | "accepted">("ready");
  const [error, setError] = useState<string>();
  async function send() {
    setState("sending");
    setError(undefined);
    try {
      await stop;
      setState("accepted");
    } catch (err) {
      setError(why(err));
      setState("ready");
    }
  }
  return (
    <div>
      <button type="button" className="btn small" onClick={send} disabled={state !== "ready"}>
        {state === "ready" ? "Stop investigation" : state === "sending" ? "Requesting stop…" : "Stop requested"}
      </button>
      {error && <div role="alert" className="error">{error}</div>}
      <Cmd of={stop} />
    </div>
  );
}

export function InvestigationProgress({ node, of, inlineContext }: {
  node: string; of: RecordInfo; inlineContext?: boolean;
}) {
  return <Progress of={of} inlineContext={inlineContext}
    stop={<StopInvestigation key={JSON.stringify([node, of.id])} node={node} request={of.id} />} />;
}

export { ASKED, FIXES, INVESTIGATIONS, OPERATOR, declined, waiting };

export const AGENT = "operator.Agent.v1.configuration";
/** An ask of an agent: an intent naming the `agent` and its `text`. */
export const ASK = "operator.Ask.v1.action";
/** Where the models an agent runs on are served, each by its name: an agent can be asked only while its model is loaded. */
export const MODELS = { namespace: "inference", type: "inference.Model.v1.state" };
export const isInvestigations = (type: string) => (INVESTIGATIONS as readonly string[]).includes(type);

/** Which of an agent's investigations its list shows: all, those that proposed nothing to change, every proposal
 *  (declined ones marked), the open ones still waiting on a person, or only the declined. */
type Filter = "all" | "other" | "proposals" | "open" | "declined";
const FILTERS: Record<Filter, { label: string; holds: typeof waiting; none: (agent: string) => string }> = {
  all: { label: "All", holds: () => true, none: (agent) => `${agent} has no investigation yet.` },
  other: { label: "Not a proposal", holds: (r) => !FIXES.includes(value(r, "outcome") ?? ""), none: (agent) => `${agent} has no investigation that is not a proposal.` },
  proposals: { label: "Proposals", holds: (r) => FIXES.includes(value(r, "outcome") ?? ""), none: (agent) => `${agent} has proposed nothing.` },
  open: { label: "Open", holds: waiting, none: (agent) => `${agent} has no open proposal.` },
  declined: { label: "Declined", holds: declined, none: (agent) => `${agent} has no declined proposal.` },
};

/** What an investigation is about, as its list names it: what it proposed, or else what it was asked. */
export const about = (investigation: RecordInfo) =>
  value(investigation, "type") ?? value(investigation, "remove") ?? value(investigation, "ask") ?? value(investigation, "outcome") ?? "investigation";

/** A memory's name as a person reads it: its first characters, as `ouro` takes them. */
const short = (id: string) => id.slice(0, 8);

/** The document an investigation proposed, as a person reads it: its type, then its spec. */
function proposed(investigation: RecordInfo): string {
  const type = value(investigation, "type");
  // One multi-line text, the document's exact YAML.
  const spec = values(investigation, "spec").flatMap((text) => text.split("\n")).map((line) => `  ${line}`).join("\n");
  return `${type ?? "(no type named)"}\nspec:\n${spec}`;
}

/** Diagnosis and citations are model output. Only the Rust review
 * supplies the action and differences next to the signing controls. */
export function Hypothesis({ text }: { text?: string }) {
  return text ? (
    <details>
      <summary>Model hypothesis and evidence</summary>
      <p style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{text}</p>
    </details>
  ) : null;
}

/** What one agent's investigations found and proposed, each fix waiting on a person to sign it in. */
export function Investigations({ node, agent, open, onRecord }: {
  node: string; agent: string; open?: Open;
  /** Opens a record in Records. */
  onRecord?: (type: string, id: string) => void;
}) {
  const [selection, select] = useState<Selection | null>(null);
  const [filter, setFilter] = useState<Filter>("all");
  const { investigations: kept, assessments } = useReports();
  const type = INVESTIGATIONS[0];
  const failed = kept?.error;
  const investigations = kept?.rows.filter((r) => value(r, "agent") === agent)
    .sort((a, b) => Number(value(b, "time") ?? 0) - Number(value(a, "time") ?? 0)) ?? null;
  const { answers, unavailable } = useAnswers(agent);
  const supportsQuestions = !!useSchema(CLARIFICATION) || !!answers?.some(questionId);
  const questions = useQuestions(node, supportsQuestions);
  const owned = useRef<Ticket | null>(null);
  const resumed = (issued: Ticket) => {
    owned.current = issued;
    setFilter("all");
    select({ kind: "request", id: issued.id, ticket: issued });
  };
  const openReply = (id: string) => {
    setFilter("all");
    select({ kind: "request", id });
  };
  const ticket = selection?.kind === "request" ? selection.ticket : undefined;
  const tracked = useReport(node, ticket ?? null);
  // A receipt borrowed from Practice remains owned by that view.
  useEffect(() => {
    if (!ticket || owned.current !== ticket) return;
    return () => { void forgetRequest(node, ticket); };
  }, [node, ticket]);

  useOpen(open, (target) => {
    setFilter("all");
    select(openSelection(target));
    return true;
  });

  const shown = investigations?.filter((r) => FILTERS[filter].holds(r, assessments?.rows)) ?? null;
  const { answer, following, picked, question } = selectedRun(selection, answers, tracked.answer, investigations, shown?.[0]);
  // Pin the live result even if another identical question arrives. Only
  // the investigation named by this answer can replace it in the pane.
  useEffect(() => {
    if (!selection && answer) select((s) => s ?? { kind: "request", id: answer.id });
    if (following && picked) {
      if (!FILTERS[filter].holds(picked, assessments?.rows)) setFilter("all");
      // Opening a different request in the same render takes precedence.
      select((current) => current === selection ? { kind: "investigation", id: picked.id, question } : current);
    }
  }, [selection, answer, following, picked, question, filter, assessments]);
  const requests = answers?.filter((r) => {
    const id = investigationOf(r);
    return !id || !investigations?.some((i) => i.id === id);
  }) ?? [];
  const outcome = picked ? value(picked, "outcome") : undefined;
  const canReview = picked && waiting(picked, assessments?.rows);
  const related = (row: RecordInfo) => linkedQuestions(questions?.rows ?? [], row);
  const visible = picked ? related(picked).filter((r) => question === undefined || r.id === question) : [];

  return (
    <>
      <div role="tablist" aria-label="Investigations shown" style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
        {(Object.keys(FILTERS) as Filter[]).map((k) => (
          <button key={k} type="button" role="tab" aria-selected={filter === k} className={`chip pick${filter === k ? " on" : ""}`}
            onClick={() => setFilter(k)}>{FILTERS[k].label}</button>
        ))}
      </div>
      {failed && <p className="error">{failed}</p>}
      <div className="panes">
        <Section as="nav" className="list pane" label="Investigations" style={{ width: 380 }}
          from={[listRecords(node, OPERATOR, ASKED), listRecords(node, OPERATOR, type),
            ...(assessments ? [listRecords(node, OPERATOR, ASSESSMENT)] : []),
            ...(supportsQuestions ? [listQuestions(node)] : [])]}>
          <span className="ns">Investigations<TypeInfo type={type} /></span>
          {shown === null && !failed && <span className="count">asking…</span>}
          {requests.map((r) => {
            const text = value(r, "text") ?? r.id;
            const running = value(r, "phase") === LOOKING;
            const count = items(r, "steps").length;
            const current = answer?.id === r.id && !picked;
            return (
              <button key={`request-${r.id}`} title={text} className={current ? "on" : undefined}
                onClick={() => { if (!current) select({ kind: "request", id: r.id }); }}>
                <span className="name">{text}</span>
                <span className="count asking" style={{ whiteSpace: "nowrap" }}>
                  {running ? <><span className="spin" aria-hidden="true" />{count ? `${count} ${count === 1 ? "step" : "steps"}` : "running"}</> : value(r, "phase")}
                </span>
              </button>
            );
          })}
          {unavailable && <span className="error">{unavailable}</span>}
          {questions?.error && <span className="error">{questions.error}</span>}
          {shown?.length === 0 && answers && requests.length === 0 && <span className="empty">{FILTERS[filter].none(agent)}</span>}
          {shown?.map((r) => (
            <button key={r.id} className={r === picked ? "on" : undefined} onClick={() => select({ kind: "investigation", id: r.id })}
              title={FIXES.includes(value(r, "outcome") ?? "") ? undefined : value(r, "reason") ?? undefined}>
              <span className="name">{about(r)}</span>
              <span className="count" style={{ whiteSpace: "nowrap" }}>{related(r).some(awaitingReply) ? "Reply needed · " : declined(r) ? "declined · " : ""}{ago(Number(value(r, "time") ?? 0))}</span>
            </button>
          ))}
        </Section>
        {ticket?.awaiting_publication && <span className="count">{pendingHistory}</span>}
        {following && !answer && <p role="status" className="count">
          {ticket ? tracked.unavailable ?? "Checking the answer…" : unavailable ?? (answers ? "This request is unavailable." : "Reading progress…")}
        </p>}
        {answer && !picked && (
          <Section as="article" key={answer.id} className="pane investigation"
            from={ticket ? report(node, ticket) : readText(node, OPERATOR, ASKED, answer.id)}>
            <header>
              <span className="lbl">Request</span>{" "}
              <button className="link" onClick={() => onRecord?.(ASKED, answer.id)}>{answer.id}</button>
            </header>
            <p>{value(answer, "text")}</p>
            <InvestigationProgress node={node} of={answer} />
            <AnswerQuestion node={node} record={answer} onResume={resumed} onOpen={openReply} />
            {value(answer, "phase") === "done" && value(answer, "outcome") !== "gave-up" &&
              <p>{value(answer, "reason") ?? value(answer, "reply") ?? value(answer, "answer")}</p>}
          </Section>
        )}
        {picked && (
          <Section as="article" key={picked.id} className="pane investigation" from={readText(node, OPERATOR, type, picked.id)}>
            <header style={{ display: "flex", flexWrap: "wrap", gap: 10, alignItems: "baseline" }}>
              <h2 className="mono">{short(picked.id)}</h2>
              <span className="count">{local(Number(value(picked, "time") ?? 0))}</span>
              <Chip met={outcome === "nothing" ? true : outcome === "gave-up" ? false : undefined}>{outcome ?? "—"}</Chip>
              {declined(picked) && <Chip>declined</Chip>}
              {FIXES.includes(outcome ?? "") && !declined(picked) && !canReview && <Chip>historical</Chip>}
              {value(picked, "domain") && <Chip>{value(picked, "domain")}</Chip>}
            </header>
            {visible.map((question) => (
              <Question key={question.id} record={question} node={node} investigation={picked.id}
                onResume={resumed} onOpen={openReply} />
            ))}
            <Hypothesis text={value(picked, "hypothesis") ?? undefined} />
            {!FIXES.includes(outcome ?? "") && value(picked, "reason") && (
              <>
                <span className="lbl">Why</span>
                <p style={{ margin: 0 }}>{value(picked, "reason")}</p>
              </>
            )}
            {outcome === "proposal" && !canReview && (
              <>
                <span className="lbl">Proposed document</span>
                <pre className="doc">{proposed(picked)}</pre>
              </>
            )}
            {outcome === "removal" && !canReview && (
              <>
                <span className="lbl">Proposed removal</span>
                <p className="mono" style={{ margin: 0 }}>{value(picked, "remove")}</p>
              </>
            )}
            {canReview && <Approve key={picked.id} node={node} investigation={picked.id} />}
            {value(picked, "answer") && (visible.length
              ? <Hypothesis text={value(picked, "answer")} />
              : <p style={{ margin: 0 }}>{value(picked, "answer")}</p>)}
            <table className="t">
              <tbody>
                <tr><td style={{ width: "24%" }}>asked by<FieldInfo type={type} field="requester" /></td><td>{value(picked, "requester") ?? "—"}</td></tr>
                <tr><td>ask<FieldInfo type={type} field="ask" /></td><td>{value(picked, "ask") ?? "—"}</td></tr>
                <tr><td>model<FieldInfo type={type} field="model" /></td><td>{value(picked, "model")?.slice(0, 16) ?? "—"} on {value(picked, "placement") ?? "—"}</td></tr>
                {value(picked, "reasoning_effort") && <tr><td>Reasoning effort<FieldInfo type={type} field="reasoning_effort" /></td><td>{value(picked, "reasoning_effort")}</td></tr>}
                <tr><td>steps<FieldInfo type={type} field="steps" /></td><td><Steps of={picked} /></td></tr>
              </tbody>
            </table>
          </Section>
        )}
      </div>
    </>
  );
}

/** The grade has no approval handle. A different edit, even for the
 *  same question, cannot inherit these marks. */
export function Grade({ node, attempt, investigation, preview }: {
  node: string; attempt: Attempt; investigation: string; preview: Review | null | undefined;
}) {
  const { ticket, published, run } = attempt;
  const { live } = useLiveness();
  const changed = useChanged((t) => t === "condition" || t.startsWith("history.") ||
    t.endsWith(".configuration") || t === ASKED || isInvestigations(t), EVERY);
  const [checked, setChecked] = useState<Assessment | string | null>(null);
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    if (live !== true) { setChecked(null); return; }
    let current = true;
    gradeDrill(node, attempt)
      .then((result) => { if (current) setChecked(result); })
      .catch((error) => { if (current) setChecked(why(error)); });
    return () => { current = false; };
  }, [node, ticket, published, run, live, changed, retry]);
  if (live !== true) return <p className="count">Waiting to verify the drill.</p>;
  if (!checked) return <p className="count">Checking the drill…</p>;
  return <>
    {typeof checked === "string"
      ? <p className="error">Grade unavailable. {checked} <button type="button" className="link" onClick={() => setRetry((n) => n + 1)}>Check again</button></p>
      : <Marks grade={checked} investigation={investigation} preview={preview} />}
    <Cmd of={gradeDrill(node, attempt)} />
  </>;
}

/** Approving a proposed fix: what it would change now, then signing exactly that; or saying no to it. */
export function Approve({ node, investigation, attempt }: { node: string; investigation: string; attempt?: Attempt }) {
  const [preview, setPreview] = useState<Review | null>(null);
  const changes = preview?.changes;
  const anything = preview?.anything;
  const [state, setState] = useState<"reading" | "ready" | "applying" | "applied" | "declining" | "declined">("reading");
  const [failed, setFailed] = useState<string | null>(null);

  const [read, setRead] = useState(0);
  const pending = useRef<{ preview?: Review } | null>(null);

  useEffect(() => {
    const request: { preview?: Review } = {};
    pending.current = request;
    setState("reading");
    setPreview(null);
    setFailed(null);
    review(node, investigation)
      .then((r) => {
        if (pending.current !== request) {
          if (r.handle) void cancelReview(node, investigation, r.handle).catch(() => {});
          return;
        }
        request.preview = r;
        setPreview(r);
        setState(r.declined ? "declined" : "ready");
      })
      .catch((err) => { if (pending.current === request) setFailed(String(err)); });
    return () => {
      pending.current = null;
      if (request.preview?.handle) void cancelReview(node, investigation, request.preview.handle).catch(() => {});
    };
  }, [node, investigation, read]);

  const decide = (choice: "approve" | "decline") => {
    const request = pending.current;
    if (!request || !preview?.handle || request.preview !== preview) return;
    request.preview = undefined;
    setState(choice === "approve" ? "applying" : "declining");
    const submit = choice === "approve" ? approve : decline;
    submit(node, investigation, preview.handle)
      .then(() => { if (pending.current === request) setState(choice === "approve" ? "applied" : "declined"); })
      .catch((err) => { if (pending.current === request) setFailed(String(err)); });
  };

  return (
    <Section className="approve" from={review(node, investigation)}>
      <span className="lbl">What approving changes</span>
      {preview && <p className="mono" style={{ margin: 0, overflowWrap: "anywhere" }}>{preview.action}</p>}
      {state === "reading" && !failed && <span className="count">reading…</span>}
      {changes && !anything && state !== "declined" && <p style={{ margin: 0 }}>Nothing to approve: the config already has this fix.</p>}
      {changes && anything && state !== "declined" && changes.length > 0 && (
        <ul className="mono" style={{ margin: 0, paddingLeft: 18 }}>{changes.map((c, i) => <li key={i}>{c}</li>)}</ul>
      )}
      {attempt && (preview || failed) && <>
        {!preview && <span className="count">Results for the saved answer</span>}
        <Grade key={attempt.ticket?.handle ?? attempt.published} node={node} attempt={attempt} investigation={investigation} preview={preview ?? undefined} />
      </>}
      {failed && (
        <>
          <p className="error">{failed}</p>
          <button className="btn" onClick={() => setRead((n) => n + 1)}>Review again</button>
        </>
      )}
      {state === "applied"
        ? <p style={{ margin: 0 }}><b>Applied.</b> Check History for the new change.</p>
        : state === "declined"
          ? <p style={{ margin: 0 }}><b>Declined.</b> The node refuses to approve this proposal.</p>
          : changes && !failed && (
            // Decline whether or not approving would change anything: a fix the config already holds can still be said no to.
            <div style={{ display: "flex", gap: 8 }}>
              {anything && <button className="btn primary" disabled={state !== "ready"} onClick={() => decide("approve")}>{state === "applying" ? "Applying…" : "Approve"}</button>}
              <button className="btn" disabled={state !== "ready"} onClick={() => decide("decline")}>{state === "declining" ? "Declining…" : "Decline"}</button>
            </div>
          )}
    </Section>
  );
}
