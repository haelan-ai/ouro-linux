// SPDX-License-Identifier: MPL-2.0

// Opening a thing on another screen: the Overview links to a change, a run
// or a document, and the screen behind it shows that one. Each screen keeps
// its own selection; an Open only moves it, once.
import { useEffect, useRef } from "react";
import type { Target, Ticket } from "./api";

/** A thing to show: its id, what it's under (a run is under its agent), and when it was asked for. */
export interface Open {
  id: string;
  of?: string;
  /** Open a specific record, collection or condition with its full identity. */
  point?: Target;
  /** Follow the exact request when an investigation is still in progress. */
  ticket?: Ticket;
  /** A published request after restart, without a sender's receipt. */
  published?: string;
  at: number;
}

/** Calls `show` once for each `open`, after each render until it finds the thing. */
export function useOpen(open: Open | undefined, show: (open: Open) => boolean) {
  const done = useRef<number | null>(null);
  useEffect(() => {
    if (!open || done.current === open.at) return;
    if (show(open)) done.current = open.at;
  });
}
