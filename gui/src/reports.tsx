// SPDX-License-Identifier: MPL-2.0

import { createContext, useContext, useEffect, useRef, useState } from "react";
import { records, why, type RecordInfo } from "./api";
import { useChangedTypes, useLiveness } from "./Changes";
import { ASKED, ASSESSMENT, INVESTIGATIONS, OPERATOR, answersFor } from "./investigation";

/** Invalidate on a watch gap, a changed record or a refused read. The
 *  client shares concurrent reads, so let a superseded read finish before
 *  asking again. A burst of changes requires just one more read. */
export function useCurrent(node: string, type: string, enabled: boolean) {
  const { live } = useLiveness();
  const change = useChangedTypes(type);
  const [seen, setSeen] = useState<{ node: string; change: number; rows: RecordInfo[]; error?: string }>();
  const pending = useRef(Promise.resolve());
  const session = useRef(0);
  useEffect(() => () => { session.current++; }, [node, type, live, enabled]);
  useEffect(() => {
    if (!enabled || live !== true) { setSeen(undefined); return; }
    let current = true;
    // Prompt updates can arrive faster than a read completes. Show
    // each returned sample while the next read waits, never across
    // watch gaps. Assessment and review still require a current read.
    const reading = session.current;
    const publish = () => current || (type === ASKED && reading === session.current);
    pending.current = pending.current.then(async () => {
      if (!current) return;
      try {
        const rows = await records(node, OPERATOR, type);
        if (publish()) setSeen({ node, change, rows });
      } catch (err) {
        if (publish()) setSeen({ node, change, rows: [], error: why(err) });
      }
    });
    return () => { current = false; };
  }, [node, type, live, enabled, change]);
  if (!enabled || live !== true || seen?.node !== node) return;
  return { ...seen, refreshing: seen.change !== change };
}

/** The dock and Investigations browse the same public reports. Only
 *  useReport can verify a receipt held by a conversation or drill. */
export const Answers = createContext<ReturnType<typeof useCurrent>>(undefined);

export function useAnswers(agent: string) {
  const { live, reason } = useLiveness();
  const seen = useContext(Answers);
  return {
    answers: answersFor(seen?.error ? undefined : seen?.rows, agent),
    unavailable: live === false ? `Disconnected. Progress unavailable. ${reason ?? ""}` : seen?.error,
  };
}

/** The sidebar, Overview and every agent see one reading of each type. */
export function usePublished(node: string, supported: boolean) {
  const assessments = useCurrent(node, ASSESSMENT, supported);
  const investigations = useCurrent(node, INVESTIGATIONS[0], !!node);
  // A new investigation must not interrupt a manual review. Keep the
  // history on screen but withdraw automatic links during either read.
  const current = assessments?.refreshing || investigations?.refreshing ? undefined : assessments;
  return { assessments: current, investigations };
}

export const Reports = createContext<ReturnType<typeof usePublished>>({ assessments: undefined, investigations: undefined });
export const useReports = () => useContext(Reports);
