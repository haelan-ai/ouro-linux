// SPDX-License-Identifier: MPL-2.0

import { useEffect, useState, type ReactNode } from "react";
import { Directory, useAgents } from "../agents";
import { records, type RecordInfo } from "../api";
import { value, values } from "../fields";
import { AGENT, ASKED, OPERATOR, Investigations, waiting } from "./Operator";
import { TypeInfo } from "../Info";
import { useChanged } from "../Changes";
import { useOpen, type Open } from "../open";
import { Section } from "../Section";
import { Answers, useCurrent, useReports } from "../reports";

/** Share one reading between the dock and the investigation browser. The
 *  two selections are independent. Inspecting another agent's work must
 *  never redirect a message already being written. */
export function AgentsOf({ node, enabled, children }: { node: string; enabled: boolean; children: ReactNode }) {
  const [rows, setRows] = useState<RecordInfo[] | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const changed = useChanged((t) => t === AGENT);
  const { investigations, assessments } = useReports();
  const answers = useCurrent(node, ASKED, enabled && !!rows?.length);
  useEffect(() => {
    if (!enabled || !node) return;
    let current = true;
    records(node, OPERATOR, AGENT)
      .then((kept) => {
        if (!current) return;
        setFailed(null);
        setRows(kept);
      })
      .catch((err) => { if (current) setFailed(String(err)); });
    return () => { current = false; };
  }, [node, enabled, changed]);
  const agents = rows?.map((record) => {
    const when = values(record, "when");
    return {
      name: record.id,
      chat: when.includes("chat"),
      automatic: when.includes("unready"),
      fixes: investigations?.rows.filter((r) => value(r, "agent") === record.id && waiting(r, assessments?.rows)).length ?? 0,
    };
  }) ?? null;
  return <Directory.Provider value={{ agents, failed }}>
    <Answers.Provider value={answers}>{children}</Answers.Provider>
  </Directory.Provider>;
}

export function AgentPicker({ node, choice, select, children }: {
  node: string; choice: ReturnType<typeof useAgents>; select: (name: string) => void; children?: ReactNode;
}) {
  const { agents, selected, chat, failed } = choice;
  return (
    <Section className="agent-picker" compact={chat} from={records(node, OPERATOR, AGENT)}>
      <div className="agent-choice">
        <span className="lbl">Agent<TypeInfo type={AGENT} /></span>
        {agents === null && !failed && <span className="count">Reading agents…</span>}
        {agents?.length === 0 && <span className="empty">{chat ? "No agent accepts chat." : "No agents."}</span>}
        {selected && agents && (agents.length === 1 ? <strong className="mono">{selected.name}</strong>
          : <select aria-label={chat ? "Chat agent" : "Investigations by agent"}
          value={selected.name} onChange={(e) => select(e.currentTarget.value)}>
          {agents.map((a) => <option key={a.name} value={a.name}>{a.name}</option>)}
        </select>)}
        {children}
      </div>
      {!!selected?.fixes && <span className="count proposed">{selected.fixes} proposed</span>}
      {failed && <span className="error">{failed}</span>}
    </Section>
  );
}

/** The main view is for following a request and reviewing its evidence.
 *  Opening a chat never replaces that selection. */
export function Agents({ node, open, onOpen, onChat }: {
  node: string; open?: Open; onOpen: (screen: "records", open?: Omit<Open, "at">) => void;
  onChat: (name: string) => void;
}) {
  const [name, select] = useState<string>();
  const [opened, setOpened] = useState<Open>();
  const choice = useAgents(name);
  const { agents, selected: agent } = choice;
  useEffect(() => {
    if (agent && name !== agent.name) select((current) => current === name ? agent.name : current);
  }, [agent?.name, name]);
  useOpen(open, (target) => {
    if (!target.of || !agents?.some((a) => a.name === target.of)) return false;
    select(target.of);
    setOpened(target);
    return true;
  });

  return <>
    <div className="screen-head agents-head">
      <h1>Investigations</h1>
      <AgentPicker node={node} choice={choice} select={(next) => { select(next); setOpened(undefined); }}>
        {agent?.chat && <button type="button" className="btn small" onClick={() => onChat(agent.name)}>Open chat</button>}
      </AgentPicker>
    </div>
    {agent && <Investigations key={agent.name} node={node} agent={agent.name}
      open={opened?.of === agent.name ? opened : undefined}
      onRecord={(type, id) => onOpen("records", { id, of: type })} />}
  </>;
}
