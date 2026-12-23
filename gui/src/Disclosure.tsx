// SPDX-License-Identifier: MPL-2.0

import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

/** A disclosure that shows its words on hover, focus or click. */
export function Disclosure({ label, children, icon, kind }: { label: string; children: ReactNode; icon: ReactNode; kind: "info" | "context-ring" }) {
  const [at, setAt] = useState<{ x: number; y: number } | null>(null);
  const [held, setHeld] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const bubble = useRef<HTMLDivElement>(null);
  const show = () => {
    const r = button.current?.getBoundingClientRect();
    if (r) setAt({ x: Math.min(r.left, window.innerWidth - 340), y: r.bottom + 6 });
  };
  // Kept inside the window: above the button when there's no room below it.
  useLayoutEffect(() => {
    const r = button.current?.getBoundingClientRect();
    const h = bubble.current?.offsetHeight;
    if (!at || !r || !h) return;
    const below = r.bottom + 6;
    const y = below + h <= window.innerHeight - 8 ? below : Math.max(8, r.top - 6 - h);
    if (y !== at.y) setAt({ ...at, y });
  }, [at]);
  const hide = () => { if (!held) setAt(null); };
  useEffect(() => {
    if (!held) return;
    const away = (e: MouseEvent) => { if (!button.current?.contains(e.target as Node)) { setHeld(false); setAt(null); } };
    const esc = (e: KeyboardEvent) => { if (e.key === "Escape") { setHeld(false); setAt(null); } };
    window.addEventListener("mousedown", away);
    window.addEventListener("keydown", esc);
    return () => { window.removeEventListener("mousedown", away); window.removeEventListener("keydown", esc); };
  }, [held]);
  return (
    <>
      <button ref={button} type="button" className={kind} aria-label={label} aria-expanded={at !== null}
        onMouseEnter={show} onMouseLeave={hide} onFocus={show} onBlur={hide}
        onClick={(e) => { e.stopPropagation(); setHeld(!held); if (held) setAt(null); else show(); }}>{icon}</button>
      {/* On the page itself, so no pane's scrolling or sticky header can clip it. */}
      {at && createPortal(<div ref={bubble} className="bubble" role="tooltip" style={{ left: Math.max(8, at.x), top: at.y }}>{children}</div>, document.body)}
    </>
  );
}
