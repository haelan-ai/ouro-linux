// SPDX-License-Identifier: MPL-2.0

import type { Ticket } from "./api";

/** A conversation may have a draft and a submission before the node
 *  publishes its first turn. Even identical submissions are distinct. */
interface Submission { text: string; ticket: Ticket | null; before: number; refused?: string }
export interface Writing { draft: string; taking: Submission | null }

/** Update the conversation that initiated the change. A receipt can
 *  arrive after a switch, a new draft, or the view being torn down. */
export function revise(writing: ReadonlyMap<string, Writing>, name: string,
  change: Partial<Writing>, expected?: Submission) {
  const current = writing.get(name);
  if (expected && current?.taking !== expected) {
    return { next: writing, release: change.taking?.ticket };
  }
  const entry = { draft: "", taking: null, ...current, ...change };
  const next = new Map(writing);
  if (entry.draft || entry.taking) next.set(name, entry);
  else next.delete(name);
  const previous = current?.taking?.ticket;
  return { next, release: previous !== entry.taking?.ticket ? previous : undefined };
}

/** A newly saved conversation moves into history without appearing twice. */
export function unsaved(name: string, writing: ReadonlyMap<string, Writing>, saved: { id: string }[]) {
  const local = new Set([name, ...writing.keys()]);
  for (const record of saved) local.delete(record.id);
  return [...local];
}
