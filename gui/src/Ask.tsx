// SPDX-License-Identifier: MPL-2.0

// Asking an agent the node keeps to look into something that's wrong: one click from where the trouble shows. The
// ask is an ordinary signed intent; the agent's answer comes back as a record, and a fix it proposes waits for the
// person's approval. Only agents whose `when` takes a person's request are asked.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { forgetRequest, intend, pendingHistory, resumeDrill, type RecordInfo, records as listRecords, useReport, why, type Attempt, type Ticket } from "./api";
import { useChanged, useLiveness } from "./Changes";
import { named, value, values } from "./fields";
import { EVERY, useRead } from "./read";
import { AGENT, ASK, ASKED, Approve, FIXES, Grade, Hypothesis, InvestigationProgress, MODELS, OPERATOR } from "./screens/Operator";
import { investigationOf, LOOKING, questionId } from "./investigation";
import { AnswerQuestion } from "./Questions";
import { createPortal } from "react-dom";
import { Context } from "./Steps";

/** Reopening a card follows the same admission, even when its initial reply is still in flight. */
interface Request { agent: string; reply: Promise<Ticket>; continuation?: boolean }
const sent = new Map<string, Request>();

export type OpenAgent = (agent: string, investigation?: string, ticket?: Ticket, published?: string) => void;

/** An agent that takes a person's request, offered for `about`, with its progress and answer, inside `row`; nothing
 *  when the node keeps no agent. */
interface AskProps {
  node: string; about: string; row: (body: ReactNode) => ReactNode;
  /** What the ask belongs to beyond its words, such as one drill: an ask made in another scope isn't shown here. */
  scope?: string;
  drillRun?: string | null;
  graded?: boolean;
  followingOnly?: boolean;
  /** Practice keeps the context control beside its fixed footer actions. */
  footer?: HTMLElement | null;
  /** Opens the agent's own screen, at the investigation this ask became once there is one. */
  onAgent: OpenAgent;
  /** Opens a record in Records. */
  onRecord: (type: string, id: string) => void;
}

export function AskAbout(props: AskProps) {
  // A drill can report a different failing condition while we follow its ask.
  const asked = JSON.stringify([props.node, props.scope === undefined ? ["question", props.about] : ["scope", props.scope]]);
  return <Question key={asked} {...props} asked={asked} />;
}

/** Only a fresh window without a receipt uses public discovery. Once
 *  selected, never switch to another attempt on a later watch event. */
function usePublished(node: string, run: string | null): { checking?: boolean; answer?: RecordInfo; error?: string } {
  const changed = useChanged((type) => type === ASKED || type.startsWith("history."), EVERY);
  const { live } = useLiveness();
  const selected = useRef<string | null>(null);
  const [seen, setSeen] = useState<{ answer?: RecordInfo; error?: string } | null>(null);
  useEffect(() => {
    if (!run || live !== true) {
      setSeen(null);
      return;
    }
    let current = true;
    resumeDrill(node, run, ASKED).then((answer) => {
      if (!current) return;
      if (selected.current && selected.current !== answer?.id) {
        setSeen({ error: "The published drill request changed. Check Investigations." });
        return;
      }
      if (answer) selected.current = answer.id;
      setSeen({ answer: answer ?? undefined });
    }).catch((err) => { if (current) setSeen({ error: why(err) }); });
    return () => { current = false; };
  }, [node, run, live, changed]);
  if (!run) return {};
  if (live === false) return { error: "Disconnected. Waiting to check drill history." };
  if (!seen || live !== true) return { checking: true };
  return seen;
}

function Question({ node, about, row, onAgent, onRecord, asked, drillRun, graded, followingOnly, footer }: AskProps & { asked: string }) {
  const [agents] = useRead(() => listRecords(node, OPERATOR, AGENT), useChanged((t) => t === AGENT), node);
  const [models] = useRead(() => listRecords(node, MODELS.namespace, MODELS.type), useChanged((t) => t === MODELS.type), node);
  const [request, setRequest] = useState<Request | null>(sent.get(asked) ?? null);
  const [ticket, setTicket] = useState<Ticket | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const tracked = useReport(node, ticket);
  const [dismissed, setDismissed] = useState(false);
  const published = usePublished(node, !request && !dismissed ? drillRun ?? null : null);
  const answer = tracked.answer ?? published.answer;
  const unavailable = tracked.unavailable;
  useEffect(() => {
    if (!request) return;
    let current = true;
    request.reply.then((issued) => { if (current) setTicket(issued); })
      .catch((err) => { if (current) setFailed(why(err)); });
    return () => { current = false; };
  }, [request]);
  const running = !!(request || answer) && !failed && !unavailable && (!answer || value(answer, "phase") === LOOKING);
  const context = footer && createPortal(<Context of={answer} running={running} />, footer);
  const show = (body: ReactNode) => <>{context}{row(body)}</>;
  if (published.checking) return show(<span className="count">Checking drill history…</span>);
  if (followingOnly && !request && !answer && !unavailable && !published.error) return context;
  if (published.error) return show(<>
    <span className="error">{published.error}</span>{" "}
    <button type="button" className="link" onClick={() => setDismissed(true)}>Dismiss</button>
  </>);
  // A clarification reply has its own signed text and admission. Its
  // outcome cannot inherit a grade for the initial drill question.
  const attempt: Attempt | undefined = !graded || !drillRun || request?.continuation ? undefined
    : ticket ? { ticket, run: drillRun }
    : published.answer ? { published: published.answer.id, run: drillRun } : undefined;
  const taking = agents?.find((a) => values(a, "when").includes("request"));
  const agent = request?.agent ?? (answer && value(answer, "agent")) ?? taking?.id;
  if (!agent) {
    if (!agents?.length) return context;
    const one = agents[0];
    return show(<span className="count">{named(one.id)} doesn't take requests. Add <code>request</code> to its <code>when</code> in Configuration to ask it.</span>);
  }
  // It thinks with its model: until that's loaded, an ask would only wait and fail.
  const model = taking && value(taking, "model");
  const served = model ? models?.find((m) => m.id === model) : undefined;
  const phase = served ? value(served, "phase") : undefined;
  if (!request && !answer && model && models && phase !== "loaded") {
    return show(<span className="count">{named(agent)} can't be asked until its model,{" "}
      <button type="button" className="link" disabled={!served} onClick={() => onRecord(MODELS.type, model)}>{model}</button>,
      is loaded{phase ? ` (${phase})` : ""}.</span>);
  }
  const ask = () => {
    const existing = sent.get(asked);
    if (existing) return setRequest(existing);
    // Materialize once. Awaiting a Call twice would submit twice.
    const reply = intend(node, ASK, [["agent", agent], ["text", about]]).run();
    // A card can close before its listener sees a rejected submission.
    void reply.catch(() => {});
    const pending = { agent, reply };
    sent.set(asked, pending);
    setRequest(pending);
  };
  const resume = (issued: Ticket) => {
    const next = { agent, reply: Promise.resolve(issued), continuation: true };
    sent.set(asked, next);
    setRequest(next);
    setTicket(issued);
    if (ticket) void forgetRequest(node, ticket);
  };
  const dismiss = () => {
    if (sent.get(asked) === request) sent.delete(asked);
    if (ticket) void forgetRequest(node, ticket);
    setDismissed(true);
    setRequest(null);
    setTicket(null);
    setFailed(null);
  };
  const investigation = answer ? investigationOf(answer) : undefined;
  // The agent's name goes to its own screen and back again with the window's back button.
  const who = <button type="button" className="link" onClick={() => {
    if (investigation) onAgent(agent, investigation);
    else onAgent(agent, undefined, ticket ?? undefined, published.answer?.id);
  }}>{named(agent)}</button>;
  return show(
    <>
      {!request && !answer && !unavailable && <>{who} can investigate. <button type="button" className="link" onClick={ask}>Ask</button></>}
      {ticket?.awaiting_publication && <span className="count">{pendingHistory}</span>}
      {running && !answer && <span className="count asking"><span className="spin" aria-hidden="true" />{ticket ? "Checking the answer" : "Sending the request"}</span>}
      {answer && <>
        <span className="count">{published.answer ? "Following a published request to" : "Asked"} {who}.</span>
        <InvestigationProgress node={node} of={answer} inlineContext={footer === undefined} />
        {questionId(answer) && <AnswerQuestion node={node} record={answer} onResume={resume}
          onOpen={(id) => onAgent(agent, undefined, undefined, id)} />}
        {value(answer, "phase") === "done" && <Answered node={node} answer={answer} attempt={attempt} />}
        {!running && !followingOnly && <button type="button" className="link" onClick={dismiss}>
          {questionId(answer) ? "Start a separate request" : "Ask again"}
        </button>}
      </>}
      {(failed || unavailable) && <>
        <span className="error">{failed ?? unavailable}</span>{" "}
        <button type="button" className="link" onClick={dismiss}>Dismiss</button>
      </>}
    </>,
  );
}

/** What an agent answered: its reason, and for a fix, what approving it would change. */
function Answered({ node, answer, attempt }: { node: string; answer: Parameters<typeof value>[0]; attempt?: Attempt }) {
  const outcome = value(answer, "outcome") ?? "";
  const investigation = investigationOf(answer);
  // Review the field that carries the citations for this outcome.
  const said = outcome === "answer" ? value(answer, "answer") ?? value(answer, "reply")
    : value(answer, "reason") ?? value(answer, "reply") ?? value(answer, "answer");
  return (
    <>
      <Hypothesis text={value(answer, "hypothesis") ?? undefined} />
      {said && outcome !== "gave-up" && !(FIXES.includes(outcome) && investigation) &&
        (questionId(answer) ? <Hypothesis text={said} /> : <span className="said">{said}</span>)}
      {FIXES.includes(outcome) && investigation
        ? <Approve node={node} investigation={investigation} attempt={attempt} />
        : <>
          {!said && outcome === "nothing" && <span>It found nothing to fix.</span>}
          {attempt && (investigation
            ? <Grade key={attempt.ticket?.handle ?? attempt.published} node={node} attempt={attempt} investigation={investigation} preview={null} />
            : <span className="error">No saved investigation to grade.</span>)}
        </>}
    </>
  );
}
