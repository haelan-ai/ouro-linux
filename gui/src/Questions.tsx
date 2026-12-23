// SPDX-License-Identifier: MPL-2.0

import { useEffect, useRef, useState } from "react";
import { cancelClarification, forgetRequest, records, resumeClarification, why, type RecordInfo, type Ticket } from "./api";
import { useChanged, useLiveness } from "./Changes";
import { value } from "./fields";
import { CLARIFICATION, investigationOf, linkedQuestions, questionId } from "./investigation";
import { Reply } from "./Reply";
import { Cmd } from "./Section";

export const listQuestions = (node: string) => records(node, "operator", CLARIFICATION);

/** Persisted questions outlive their original results. A disconnect, node
 *  change or failed read must never leave stale controls enabled. */
export function useQuestions(node: string, enabled = true) {
  const changed = useChanged((type) => type === CLARIFICATION);
  const { live } = useLiveness();
  const [seen, setSeen] = useState<{ node: string; rows: RecordInfo[]; error?: string }>();
  useEffect(() => {
    if (!enabled || live !== true) { setSeen(undefined); return; }
    let current = true;
    listQuestions(node).then((rows) => { if (current) setSeen({ node, rows }); })
      .catch((err) => { if (current) setSeen({ node, rows: [], error: why(err) }); });
    return () => { current = false; };
  }, [node, enabled, live, changed]);
  return enabled && live === true && seen?.node === node ? seen : undefined;
}

interface Props {
  node: string;
  record: RecordInfo;
  onResume: (ticket: Ticket) => void;
  onOpen: (id: string) => void;
}

/** Practice follows a particular admission, including after a restart. */
export function AnswerQuestion(props: Props) {
  const id = questionId(props.record);
  const seen = useQuestions(props.node, !!id);
  if (!id) return null;
  if (!seen) return <span className="count">Waiting for the question…</span>;
  const [question] = linkedQuestions(seen.rows, props.record, true);
  return question
    ? <Question {...props} record={question} investigation={investigationOf(props.record)!} />
    : <span className="error">{seen.error ?? "Question unavailable"}</span>;
}

/** Only an explicit click submits. Watch updates can only read. Reset the
 *  draft when the node, full request, parent or question changes. */
export function Question(props: Props & { investigation: string }) {
  const { node, record, investigation } = props;
  const key = JSON.stringify([node, record.id, investigation, value(record, "agent"),
    value(record, "requester"), value(record, "question")]);
  return <Selected key={key} {...props} />;
}

function Selected({ node, record, investigation, onResume, onOpen }: Props & { investigation: string }) {
  const active = useRef(true);
  useEffect(() => {
    active.current = true;
    return () => { active.current = false; };
  }, []);
  const target = {
    request: record.id, investigation, agent: value(record, "agent")!,
    requester: value(record, "requester")!, question: value(record, "question")!,
  };
  const cancel = cancelClarification(node, target);
  return <Reply record={record} open={onOpen}
    send={async (reply) => {
      const ticket = await resumeClarification(node, target, reply).run().catch((e) => { throw why(e); });
      if (active.current) onResume(ticket);
      else void forgetRequest(node, ticket);
    }}
    close={async () => { await cancel.run().catch((e) => { throw why(e); }); }}
    commands={<details>
      <summary>Commands</summary>
      <Cmd of={listQuestions(node)} />
      <Cmd of={resumeClarification(node, target, "")} />
      <Cmd of={cancel} />
    </details>}
  />;
}
