// SPDX-License-Identifier: MPL-2.0

// The store's changes, as the backend's watch hears them, for the screens to
// read again what they show. A busy node changes many times a second, so the
// changes heard are handed on together, at most twice a second.
import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

const EVERY = 500;

interface Heard {
  /** Bumped each time changes are handed on. */
  seq: number;
  /** The types changed since the last hand-off; `condition` for conditions, `*` for anything. */
  types: Set<string>;
  /** Whether the watch is live now, and why not. */
  live: boolean | null;
  reason: string | null;
}

const Changes = createContext<Heard>({ seq: 0, types: new Set(), live: null, reason: null });

interface Changed { node: string; types: string[] }
interface Live { node: string; live: boolean; reason: string | null }

/** Watches `node`'s store for everything inside. */
export function ChangesOf({ node, children }: { node: string; children: ReactNode }) {
  const [heard, setHeard] = useState<Heard>({ seq: 0, types: new Set(), live: null, reason: null });
  const pending = useRef<Set<string>>(new Set());

  useEffect(() => {
    setHeard({ seq: 0, types: new Set(), live: null, reason: null });
    pending.current = new Set();
    if (!node) return;
    let current = true;
    const changed = listen<Changed>("store-changed", ({ payload }) => {
      if (current && payload.node === node) payload.types.forEach((t) => pending.current.add(t));
    });
    const live = listen<Live>("store-live", ({ payload }) => {
      if (current && payload.node === node) setHeard((h) => ({ ...h, live: payload.live, reason: payload.reason }));
    });
    // Practice waits for the first live snapshot before looking up a
    // published request. Register both listeners before starting it.
    Promise.all([changed, live]).then(() => {
      if (current) return invoke("watch", { node });
    }).catch((err) => {
      if (current) setHeard((h) => ({ ...h, live: false, reason: String(err) }));
    });
    const timer = setInterval(() => {
      if (pending.current.size === 0) return;
      const types = pending.current;
      pending.current = new Set();
      setHeard((h) => ({ ...h, seq: h.seq + 1, types }));
    }, EVERY);
    return () => {
      current = false;
      clearInterval(timer);
      changed.then((stop) => stop(), () => {});
      live.then((stop) => stop(), () => {});
    };
  }, [node]);

  return <Changes.Provider value={heard}>{children}</Changes.Provider>;
}

/** Whether the watch is live now, and why not. */
export function useLiveness() {
  const { live, reason } = useContext(Changes);
  return { live, reason };
}

/** A count that moves each time a type that `matches` changes: put it among
 *  an effect's dependencies to read again what that effect reads. With no
 *  `matches`, any change counts. With `every`, it moves at most once in
 *  that many milliseconds, the last change always counted. */
export function useChanged(matches?: (type: string) => boolean, every = 0): number {
  const { seq, types } = useContext(Changes);
  const [count, setCount] = useState(0);
  const test = useRef(matches);
  test.current = matches;
  const last = useRef(0);
  const later = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => { if (later.current) clearTimeout(later.current); }, []);
  useEffect(() => {
    if (seq === 0) return;
    if (!(types.has("*") || !test.current || [...types].some((t) => test.current!(t)))) return;
    const bump = () => { last.current = Date.now(); later.current = null; setCount((c) => c + 1); };
    const wait = last.current + every - Date.now();
    if (wait <= 0) bump();
    else if (!later.current) later.current = setTimeout(bump, wait);
  }, [seq, types, every]);
  return count;
}

/** The same, for a fixed list of types. */
export const useChangedTypes = (...watched: string[]) => useChanged((t) => watched.includes(t));
