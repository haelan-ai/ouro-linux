// SPDX-License-Identifier: MPL-2.0

// Chatting with a record the node keeps, found from what the node publishes: an intent kind whose schema says
// `chat` and whose field links to the record's type. Each turn is one such intent, applied through the one way in
// and naming its conversation; its answer shows each step as it ends, then the reply, or why it failed. The
// conversation is a record of its own, found through the link of the kind's `conversation` field.
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { forgetRequest, intend, pendingHistory, records as listRecords, report, schemas, useReport, why, type Described, type RecordInfo } from "../api";
import { useChanged } from "../Changes";
import { revise, unsaved, type Writing } from "../conversation";
import { Dictate, type Dictating } from "../Dictation";
import { ago, items, named, recordAddress, recordParts, typeParts, value } from "../fields";
import { FieldInfo, TypeInfo } from "../Info";
import { useRead } from "../read";
import { Section } from "../Section";
import { Context, Prompt, oneLine } from "../Steps";

/** The fields the word `chat` makes a kind carry: what a person says and the conversation it's in; its answer
 *  carries the reply. */
const SAID = "text";
const IN = "conversation";
const REPLY = "reply";
/** An answer's phase while its owner works, and when it failed, and why, as every intent's answer writes them. */
const RUNNING = "running";
const FAILED = "failed";
const REASON = "reason";

/** A way to chat with a record of one type: the intent kind, its field that names the record, where its
 *  conversations are kept, the field of a kept conversation that names the record too, and the fields of its answer
 *  that name a record, such as a run a turn kept. */
export interface Channel { kind: string; result: string; field: string; conversations: string | null; by: string | null; records: string[] }

/** The ways to chat with a record of `type`, from the node's schemas: each intent kind that says `chat` and links a
 *  field to `type`. */
export function channels(all: Described[], type: string): Channel[] {
  return all.filter((d) => d.chat && d.class.startsWith("intent")).flatMap((kind) => {
    const field = kind.fields.find((f) => f.link === type && f.name !== IN);
    if (!field || !kind.result) return [];
    const conversations = kind.fields.find((f) => f.name === IN)?.link || null;
    const kept = conversations ? all.find((d) => d.type === conversations) : undefined;
    const by = kept?.fields.find((f) => f.link === type)?.name ?? null;
    const answer = all.find((d) => d.type === kind.result);
    const records = answer?.fields.filter((f) => f.link === "record").map((f) => f.name) ?? [];
    return [{ kind: kind.type, result: kind.result, field: field.name, conversations, by, records }];
  });
}

/** The records of `type`, read from its namespace. */
const recordsOf = (node: string, type: string) => listRecords(node, typeParts(type).namespace, type);

/** A new conversation's name: an ID no one has used. */
const fresh = () => crypto.randomUUID().replace(/-/g, "").slice(0, 16);

/** The turns a conversation's record holds, each its named texts. */
export const turnsOf = (conversation: RecordInfo) => items(conversation, "turns");

/** A conversation as a person names it in a list: the first thing they said. */
export const opening = (conversation: RecordInfo) => turnsOf(conversation).find((t) => t.person?.trim())?.person.trim() ?? "(nothing said)";

/** Chat with `id`, a record of `type`, through whatever on the node offers it; a run a turn kept opens with
 *  `onRun`. */
export function Chat({ node, type, id, visible = true, onRun }: {
  node: string; type: string; id: string; visible?: boolean;
  onRun: (type: string, id: string) => void;
}) {
  const [described, failed] = useRead(() => schemas(node), useChanged((t) => t.endsWith(".schema")), node);
  if (!described) return failed ? <p className="error">{failed}</p> : <span className="count">asking…</span>;
  const channel = channels(described, type)[0];
  if (!channel) return <span className="empty">Nothing on this node offers chat with {named(recordAddress(type, id))}.</span>;
  return <Talk key={JSON.stringify([node, channel.kind, channel.result, id])}
    node={node} id={id} channel={channel} visible={visible} schemaError={failed} onRun={onRun} />;
}

function Talk({ node, id, channel, visible, schemaError, onRun }: {
  node: string; id: string; channel: Channel; visible: boolean; schemaError: string | null;
  onRun: (type: string, id: string) => void;
}) {
  const changed = useChanged((t) => t === channel.conversations);
  const [kept, failed] = useRead(
    () => (channel.conversations ? recordsOf(node, channel.conversations) : Promise.resolve([] as RecordInfo[])),
    changed, node);
  const [name, setName] = useState(fresh);
  const [writing, setWriting] = useState<ReadonlyMap<string, Writing>>(() => new Map());
  const active = useRef(writing);
  const { draft, taking } = writing.get(name) ?? { draft: "", taking: null };
  const update = useCallback((conversation: string, change: Partial<Writing>, expected?: NonNullable<Writing["taking"]>) => {
    const { next, release } = revise(active.current, conversation, change, expected);
    if (release) void forgetRequest(node, release);
    if (next === active.current) return;
    active.current = next;
    setWriting(next);
  }, [node]);
  useEffect(() => () => {
    for (const { taking } of active.current.values()) {
      if (taking?.ticket) void forgetRequest(node, taking.ticket);
    }
    active.current = new Map();
  }, [node]);
  const transcript = useRef<HTMLDivElement>(null);
  const following = useRef(true);
  // What was typed before dictating: what's heard goes after it.
  const before = useRef("");
  const dictating = useRef<Dictating | null>(null);
  const box = useRef<HTMLTextAreaElement>(null);

  const conversations = (failed ? [] : kept ?? [])
    .filter((c) => !channel.by || value(c, channel.by) === id)
    .sort((a, b) => Number(value(b, "time") ?? 0) - Number(value(a, "time") ?? 0));
  const open = conversations.find((c) => c.id === name) ?? null;
  const local = unsaved(name, writing, conversations);
  const turns = open ? turnsOf(open) : [];
  const { answer, unavailable } = useReport(node, taking?.ticket ?? null);
  const phase = answer ? value(answer, "phase") : undefined;
  const problem = taking?.refused ?? unavailable ?? undefined;
  const busy = taking !== null && !taking.refused && (!answer || phase === RUNNING);
  // Only suppress a duplicate display. Conversation growth alone says
  // nothing about this submission, nor does a missing answer.
  const reply = answer && value(answer, REPLY);
  const landed = !!taking && !!reply && !busy && turns.slice(taking.before)
    .some((turn) => turn.person === taking.text && turn.said === reply);
  const ended = landed && phase !== FAILED && !taking?.ticket?.awaiting_publication;

  useEffect(() => {
    if (ended && taking) update(name, { taking: null }, taking);
  }, [ended, name, taking, update]);
  useEffect(() => {
    if (!visible && dictating.current?.going) dictating.current.stop();
  }, [visible]);
  // Only move the transcript. A reader examining an earlier turn or the
  // record beside it should stay in place as new evidence arrives.
  const follow = useCallback(() => {
    const pane = transcript.current;
    if (visible && pane && following.current) pane.scrollTop = pane.scrollHeight;
  }, [visible]);
  useLayoutEffect(follow, [follow, name, turns.length, answer, taking]);
  useEffect(() => {
    // A new assessment or review can change the room left for the chat.
    if (!visible || !transcript.current) return;
    const observer = new ResizeObserver(follow);
    observer.observe(transcript.current);
    return () => observer.disconnect();
  }, [visible, follow]);

  const pick = (conversation: string) => {
    if (conversation === name) return;
    if (dictating.current?.going) { dictating.current.stop(); return; }
    following.current = true;
    setName(conversation);
    box.current?.focus({ preventScroll: true });
  };

  const send = () => {
    const text = draft.trim();
    if (!visible || schemaError || !text || busy || (active.current.get(name)?.taking ?? null) !== taking) return;
    if (dictating.current?.going) { dictating.current.stop(); return; }
    following.current = true;
    const turn = { text, ticket: null, before: turns.length };
    update(name, { draft: "", taking: turn });
    intend(node, channel.kind, [[channel.field, id], [SAID, text], [IN, name]])
      .then((ticket) => update(name, { taking: { ...turn, ticket } }, turn))
      .catch((err) => update(name, { taking: { ...turn, refused: why(err) } }, turn));
  };

  const calls = [
    ...(channel.conversations ? [recordsOf(node, channel.conversations)] : []),
    ...(taking?.ticket ? [report(node, taking.ticket)] : []),
  ];
  return (
    <Section className="chat" compact label={`Chat with ${id}`} from={calls}>
      <div className="chat-head">
        <select aria-label="Conversation" value={name} onChange={(e) => pick(e.target.value)}>
          {local.map((key) => {
            const entry = writing.get(key);
            return <option key={key} value={key}>
              {entry?.taking?.text ?? (entry?.draft ? `Draft · ${entry.draft}` : "New conversation")}
            </option>;
          })}
          {conversations.map((c) => (
            <option key={c.id} value={c.id}>
              {writing.get(c.id)?.draft && "Draft · "}{opening(c)}
              {value(c, "time") && ` · ${ago(Number(value(c, "time")))}`}
              {value(c, "requester") && ` · ${value(c, "requester")}`}
            </option>
          ))}
        </select>
        {channel.conversations && <TypeInfo type={channel.conversations} />}
        <button type="button" className="btn small" onClick={() => pick(fresh())}>New chat</button>
      </div>
      {open && channel.conversations && (
        <span className="count">{value(open, "requester")}<FieldInfo type={channel.conversations} field="requester" /></span>
      )}
      {(schemaError || failed) && <span className="error">{schemaError || failed}</span>}
      <div className="turns" ref={transcript} onScroll={({ currentTarget: pane }) => {
        if (pane.clientHeight) following.current = pane.scrollHeight - pane.clientHeight - pane.scrollTop <= 2;
      }}>
        {turns.map((t, i) => <Kept key={i} turn={t} onRun={onRun} />)}
        {taking && !landed && <div className="turn you">{taking.text}</div>}
        {taking?.ticket?.awaiting_publication && <p className="count">{pendingHistory}</p>}
        {busy && !answer && !problem && <div className="turn agent"><span className="count dots">{taking?.ticket ? "checking the answer" : "sending"}</span></div>}
        {taking && (problem || answer) && !(landed && phase !== FAILED) && (
          <Answering answer={answer} records={channel.records} refused={problem} landed={landed} onRun={onRun} />
        )}
      </div>
      <form className="say" onSubmit={(e) => { e.preventDefault(); send(); }}>
        <textarea ref={box} value={draft} rows={2} placeholder={busy ? `${id} is answering…` : `Say something to ${id}…`} aria-label="Your message"
          onChange={(e) => update(name, { draft: e.target.value })}
          onKeyDown={(e) => {
            if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing) return;
            e.preventDefault();
            // Enter while dictating ends it and waits for the last words.
            if (dictating.current?.going) dictating.current.stop();
            else send();
          }} />
        <Dictate control={dictating}
          onStart={() => {
            before.current = draft.trim() ? `${draft.trimEnd()} ` : "";
            box.current?.focus({ preventScroll: true });
          }}
          onHeard={(text) => update(name, { draft: before.current + text })} />
        <button className="btn primary" disabled={!!schemaError || !draft.trim() || busy}>Send</button>
      </form>
      {taking?.ticket && <span className="count">The app checks the receipt. The command reads the current address.</span>}
    </Section>
  );
}

/** A turn the conversation keeps: the person's words, the node's status then, the question a run was asked and its
 *  record, and what was said. */
function Kept({ turn, onRun }: { turn: Record<string, string>; onRun: (type: string, id: string) => void }) {
  return (
    <>
      {turn.person?.trim() && <div className="turn you">{turn.person}</div>}
      <div className="turn agent">
        {turn.status && <p className="count" style={{ margin: 0 }}>{turn.status}</p>}
        {turn.question && (
          <p style={{ margin: 0 }}>
            <span className="lbl" style={{ fontSize: 11 }}>investigated</span> {turn.question}
            {turn.episode && <> <Ran address={turn.episode} onRun={onRun} /></>}
          </p>
        )}
        {turn.said?.trim() && <p style={{ margin: 0, whiteSpace: "pre-wrap" }}>{turn.said}</p>}
      </div>
    </>
  );
}

/** A run's record, by its address, as a button that opens it. */
function Ran({ address, onRun }: { address: string; onRun: (type: string, id: string) => void }) {
  const record = recordParts(address);
  if (!record) return <span>{address}</span>;
  const { type, id } = record;
  return <button type="button" className="btn small" onClick={() => onRun(type, id)}>{named(type)}{id !== "default" && ` ${id.slice(0, 8)}`}</button>;
}

/** The turn being answered, from its answer: each step as it ends, then the reply; or why it failed, with the
 *  record of the run it kept, where its answer names one. Once the conversation keeps the turn, only a failure is
 *  shown here. */
function Answering({ answer, records, refused, landed, onRun }: {
  answer: RecordInfo | null; records: string[]; refused?: string; landed: boolean; onRun: (type: string, id: string) => void;
}) {
  const steps = answer ? items(answer, "steps") : [];
  const phase = answer ? value(answer, "phase") : undefined;
  // A failed answer that names a record, as its schema marks, names the run the turn kept before it failed.
  const kept = answer ? records.flatMap((field) => value(answer, field) ?? []) : [];
  const reply = answer ? value(answer, REPLY) : undefined;
  return (
    <div className="turn agent">
      {!landed && steps.length > 0 && (
        <details className="steps" open={phase === RUNNING}>
          <summary className="count">{`${steps.length} ${steps.length === 1 ? "step" : "steps"}`}</summary>
          {steps.map((s, i) => (
            <p key={i} className="step mono" style={{ margin: 0 }} title={s.answer ?? ""}>{oneLine(s.call ?? "")}</p>
          ))}
        </details>
      )}
      {answer && phase === RUNNING && <>
        <span className="count asking">
          <span className="spin" aria-hidden="true" />
          <span>{value(answer, "activity") ?? "Activity not reported"}<Prompt of={answer} /></span>
        </span>
        <Context of={answer} running />
      </>}
      {!landed && phase !== RUNNING && phase !== FAILED && reply && <p style={{ margin: 0, whiteSpace: "pre-wrap" }}>{reply}</p>}
      {refused && <p className="error" style={{ margin: 0 }}>{refused}</p>}
      {phase === FAILED && (
        <p className="error" style={{ margin: 0 }}>
          {answer && value(answer, REASON)}
          {kept.map((address) => <span key={address}> <Ran address={address} onRun={onRun} /></span>)}
        </p>
      )}
    </div>
  );
}
