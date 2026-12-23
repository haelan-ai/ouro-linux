// SPDX-License-Identifier: MPL-2.0

import { useEffect, useState } from "react";
import { useAgents, visit } from "./agents";
import { records } from "./api";
import { ASKED, OPERATOR, runningRequests } from "./investigation";
import { useOpen, type Open } from "./open";
import { useAnswers } from "./reports";
import { Section } from "./Section";
import { ActiveRequest } from "./Steps";
import { AgentPicker } from "./screens/Agents";
import { Assessments } from "./screens/Assessments";
import { Chat } from "./screens/Chat";
import { AGENT, isInvestigations } from "./screens/Operator";

type Destination = (screen: "agents" | "records", target: Omit<Open, "at">) => void;

function Activity({ node, agent, onOpen }: { node: string; agent: string; onOpen: Destination }) {
  const { answers, unavailable } = useAnswers(agent);
  const running = runningRequests(answers);
  if (!running.length && !unavailable) return null;
  return <Section className="dock-activity" label="Operator activity" compact from={records(node, OPERATOR, ASKED)}>
    {unavailable && <span className="error" role="status">{unavailable}</span>}
    {running.map((row) => <ActiveRequest key={row.id} of={row}
      onOpen={() => onOpen("agents", { of: agent, id: "", published: row.id })} />)}
  </Section>;
}

/** The dock belongs to one node, outside the navigation history. Keep a
 *  visited agent mounted so that its draft and request receipt stay with it. */
export function OperatorDock({ node, visible, open, onOpen }: {
  node: string; visible: boolean; open?: Open; onOpen: Destination;
}) {
  const [visited, setVisited] = useState<string[]>([]);
  const choice = useAgents(visited[0], true);
  const selected = visible || visited.length ? choice.selected?.name : undefined;
  const chats = visible && selected ? visit(visited, selected) : visited;
  // Remember the default for later switches. The visible chat and its
  // picker already agree before this effect runs.
  useEffect(() => {
    if (chats !== visited) setVisited((current) => current === visited ? chats : current);
  }, [chats, visited]);
  const pick = (name: string) => setVisited((previous) => visit(previous, name));
  useOpen(open, ({ id }) => {
    if (!choice.agents?.some((agent) => agent.name === id)) return false;
    pick(id);
    return true;
  });

  return (
    <aside id="operator-dock" className="operator-dock" aria-label="Operator" hidden={!visible}>
      <AgentPicker node={node} choice={choice} select={pick}>
        {selected && <button type="button" className="btn small"
          onClick={() => onOpen("agents", { of: selected, id: "" })}>Investigations</button>}
      </AgentPicker>
      {selected && <Activity key={selected} node={node} agent={selected} onOpen={onOpen} />}
      {selected && <div className="dock-assessments">
        <Assessments node={node} agent={selected} onOpen={(target) => onOpen("agents", target)}
          onRecord={(target) => onOpen("records", target)} />
      </div>}
      {chats.map((name) => choice.agents?.some((a) => a.name === name) && (
        <div key={name} className="dock-conversation" hidden={name !== selected}>
          <Chat node={node} type={AGENT} id={name} visible={visible && name === selected}
            onRun={(type, id) => isInvestigations(type)
              ? onOpen("agents", { of: name, id })
              : onOpen("records", { of: type, id })} />
        </div>
      ))}
    </aside>
  );
}
