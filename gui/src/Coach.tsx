// SPDX-License-Identifier: MPL-2.0

// The coach: walks a person through a few steps on the screen, one at a
// time, by ringing the part to use next and saying what to do with it. A
// step names its part by a CSS selector and moves on when that part is
// pressed, or with Next where there is nothing to press. It keeps nothing
// once the last step is done or it is closed.
import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

/** One step: the part to ring, what to do with it, and whether pressing it is the step. */
export interface Step {
  at: string;
  say: string;
  /** Press: pressing the part moves on. Next: the person says when they're done. A check: it moves on once the
   *  check holds, looked at each frame. */
  until: "press" | "next" | (() => boolean);
}

const Starts = createContext<(steps: Step[]) => void>(() => {});

/** Starts a walk through `steps`, replacing any under way. */
export const useCoach = () => useContext(Starts);

/** The first part matching `at` that is on screen now. */
const find = (at: string) =>
  [...document.querySelectorAll<HTMLElement>(at)].find((e) => { const r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0; }) ?? null;

export function CoachOf({ children }: { children: ReactNode }) {
  const [steps, setSteps] = useState<Step[] | null>(null);
  const [at, setAt] = useState(0);
  const [rect, setRect] = useState<DOMRect | null>(null);
  const step = steps?.[at] ?? null;
  const next = () => { if (steps && at + 1 < steps.length) setAt(at + 1); else { setSteps(null); setRect(null); } };

  // Follows the part as the screen draws, scrolls and resizes, a frame at a time while a step is shown.
  useEffect(() => {
    if (!step) return;
    let frame = 0;
    let last = "";
    const follow = () => {
      const part = find(step.at);
      const r = part?.getBoundingClientRect() ?? null;
      const now = r ? `${r.x} ${r.y} ${r.width} ${r.height}` : "";
      if (now !== last) { last = now; setRect(r); }
      if (typeof step.until === "function" && step.until()) { next(); return; }
      frame = requestAnimationFrame(follow);
    };
    follow();
    return () => cancelAnimationFrame(frame);
  }, [step]);

  // A press on the part is the step, wherever the part is drawn now.
  useEffect(() => {
    if (!step || step.until !== "press") return;
    const pressed = (e: MouseEvent) => {
      const part = find(step.at);
      if (part && e.target instanceof Node && part.contains(e.target)) requestAnimationFrame(next);
    };
    document.addEventListener("click", pressed, true);
    return () => document.removeEventListener("click", pressed, true);
  });

  useEffect(() => {
    if (!step) return;
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") { setSteps(null); setRect(null); } };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [step]);

  const start = (walk: Step[]) => { setSteps(walk.length ? walk : null); setAt(0); setRect(null); };
  const pad = 6;
  // The callout sits below the part, or above it near the bottom of the window, inside the window either way.
  const below = rect ? rect.bottom + pad + 120 < window.innerHeight : true;
  const left = rect ? Math.max(12, Math.min(rect.left - pad, window.innerWidth - 332)) : 0;
  return (
    <Starts.Provider value={start}>
      {children}
      {step && rect && createPortal(
        <>
          <div className="coach-ring" aria-hidden="true"
            style={{ left: rect.left - pad, top: rect.top - pad, width: rect.width + pad * 2, height: rect.height + pad * 2 }} />
          <div className="coach-say" role="status"
            style={below ? { left, top: rect.bottom + pad + 10 } : { left, bottom: window.innerHeight - rect.top + pad + 10 }}>
            <span className="count">{at + 1} of {steps!.length}</span>
            <p>{step.say}</p>
            <div className="actions">
              {step.until === "next" && <button className="btn small primary" onClick={next}>{at + 1 < steps!.length ? "Next" : "Done"}</button>}
              <button className="btn small" onClick={() => { setSteps(null); setRect(null); }}>Close</button>
            </div>
          </div>
        </>,
        document.body,
      )}
    </Starts.Provider>
  );
}
