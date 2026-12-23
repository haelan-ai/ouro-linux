// SPDX-License-Identifier: MPL-2.0

import { createContext, useContext } from "react";

export interface Agent {
  name: string;
  chat: boolean;
  automatic: boolean;
  fixes: number;
}

export const Directory = createContext<{ agents: Agent[] | null; failed: string | null }>({ agents: null, failed: null });

/** Resolve the choice against the same list the picker displays, including
 *  the first render after a read or a change in chat eligibility. */
export function agentChoice(all: Agent[] | null, name?: string, chat = false) {
  const agents = chat ? all?.filter((a) => a.chat) ?? null : all;
  const selected = agents?.find((a) => a.name === name)
    ?? (chat ? agents?.find((a) => a.automatic) : undefined)
    ?? agents?.[0];
  return { agents, selected, chat };
}

export function useAgents(name?: string, chat = false) {
  const { agents, failed } = useContext(Directory);
  return { ...agentChoice(agents, name, chat), failed };
}

/** Keep the other conversations mounted with their drafts and receipts. */
export function visit(visited: string[], name: string) {
  return visited[0] === name ? visited : [name, ...visited.filter((other) => other !== name)];
}
