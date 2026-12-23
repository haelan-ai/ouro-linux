// SPDX-License-Identifier: MPL-2.0

// The drill guide: while a drill is under way on the node, from its start
// until it's stopped (this computer keeps its note), a panel at the bottom of
// the window walks the person along the node's own links: what fails, what
// it was judged from, what changed, then one signed fix. With no drill under
// way, it isn't there: a failure shows on Conditions as on any node. Once
// every condition holds again, a graded drill still needs the result of
// its own investigation. Ending puts the config back as it started. It
// keeps nothing but what this window has shown since it opened. Giving up,
// or ending, shows what putting the config back would change before it
// applies.
import { useEffect, useRef, useState, type PointerEvent, type ReactNode } from "react";
import { approveDrillStop, cancelDrillStop, conditions, practice as readPractice, stopDrill, stopWaiting, why, type Given, type Target } from "./api";
import { AskAbout } from "./Ask";
import { useChanged } from "./Changes";
import { named } from "./fields";
import type { Open } from "./open";
import { useRead } from "./read";
import { Said, useSaid, useStarting } from "./screens/Practice";

type Goes = "overview" | "history" | "config" | "records" | "practice" | "agents";

// Requests survive closing the guide in this window. Returning to a node
// mounts a fresh guide, so its first drill must also get a fresh scope.
let nextDrill = 0;

export function Guide({ node, screen, onOpen }: {
  node: string;
  screen: string;
  onOpen: (screen: Goes, open?: Omit<Open, "at">) => void;
}) {
  const anything = useChanged(() => true);
  const [read] = useRead(() => readPractice(node), anything, node);
  const [held] = useRead(() => conditions(node), anything, node);
  const [footer, setFooter] = useState<HTMLDivElement | null>(null);
  const [shut, setShut] = useState(false);
  // Where it was dragged to, by its head: an offset from its corner, kept while the window is open.
  const [moved, setMoved] = useState({ x: 0, y: 0 });
  const grab = useRef<{ id: number; x: number; y: number; from: { x: number; y: number } } | null>(null);
  const release = (e: PointerEvent<HTMLDivElement>) => {
    if (grab.current?.id === e.pointerId) grab.current = null;
  };
  const drag = {
    onPointerDown: (e: PointerEvent<HTMLDivElement>) => {
      if (grab.current || !e.isPrimary || e.button !== 0 || (e.target as HTMLElement).closest("button")) return;
      // Pointer capture keeps movement here, but WebKit can still start a text selection.
      e.preventDefault();
      e.currentTarget.setPointerCapture(e.pointerId);
      grab.current = { id: e.pointerId, x: e.clientX, y: e.clientY, from: moved };
    },
    onPointerMove: (e: PointerEvent<HTMLDivElement>) => {
      const g = grab.current;
      if (g?.id !== e.pointerId) return;
      // Kept inside the window: both the handle and the footer stay in reach.
      const box = e.currentTarget.parentElement!.getBoundingClientRect();
      const x = g.from.x + e.clientX - g.x;
      const y = g.from.y + e.clientY - g.y;
      const dx = x - moved.x, dy = y - moved.y;
      const fits = (n: number, lo: number, hi: number) => Math.min(Math.max(n, lo), hi);
      setMoved({
        x: moved.x + fits(dx, -box.left, window.innerWidth - box.right),
        y: moved.y + fits(dy, -box.top, window.innerHeight - box.bottom),
      });
    },
    onPointerUp: release,
    onPointerCancel: release,
    onLostPointerCapture: release,
  };
  // Leave the header within reach when a result makes the guide taller.
  const place = { transform: `translate(${moved.x}px, ${moved.y}px)`, maxHeight: `calc(100% - ${40 - Math.min(0, moved.y)}px)` };
  // Giving up: what putting the config back would change, then the stop itself.
  const [asked, setAsked] = useState<Given | null>(null);
  const [scope, setScope] = useState<string | null>(null);
  const [stopping, setStopping] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const said = useSaid(stopping);
  // The screens visited while it was open: how much work finding it took.
  const visited = useRef(new Set<string>());
  // A drill is under way while this computer keeps its note; while this window starts one, the guide waits for the
  // start to answer.
  const starting = useStarting();
  const open = !!read?.underWay && !starting;
  const troubled = open && read!.unmet.length > 0;
  // Count screens only if this window saw the trouble.
  const [seen, setSeen] = useState(false);
  const was = useRef(false);

  useEffect(() => { if (troubled) visited.current.add(screen); }, [troubled, screen]);
  // One effect, so opening sets what this window saw from what holds at that moment, and nothing resets it after.
  useEffect(() => {
    if (open && !was.current) {
      visited.current = new Set([screen]);
      setSeen(troubled);
      setShut(false);
      setAsked(null);
      setFailed(null);
      setScope(`drill ${++nextDrill}`);
    } else if (!open) setScope(null);
    else if (troubled) setSeen(true);
    was.current = open;
  }, [open, troubled]);

  // The guide survives node changes. A response for an earlier drill must
  // close its own preview even when this window is already asking again.
  const pending = useRef<{ preview?: Given } | null>(null);
  const close = () => {
    const preview = pending.current?.preview;
    pending.current = null;
    if (preview?.stopped === "asking") void cancelDrillStop(node, preview.change, preview.handle).catch(() => {});
  };
  useEffect(() => {
    setAsked(null);
    setStopping(false);
    return close;
  }, [node, open]);

  const ask = () => {
    if (pending.current) return;
    const request: { preview?: Given } = {};
    pending.current = request;
    setFailed(null);
    stopDrill(node)
      .then((preview) => {
        if (pending.current !== request) {
          if (preview.stopped === "asking") void cancelDrillStop(node, preview.change, preview.handle).catch(() => {});
          return;
        }
        request.preview = preview;
        setAsked(preview);
      })
      .catch((err) => {
        if (pending.current !== request) return;
        pending.current = null;
        setFailed(why(err));
      });
  };
  const stop = () => {
    const request = pending.current;
    if (!request || asked?.stopped !== "asking" || request.preview !== asked) return;
    request.preview = undefined;
    setStopping(true);
    setFailed(null);
    approveDrillStop(node, asked.change, asked.handle)
      .then(() => { if (pending.current === request) visited.current = new Set(); })
      .catch((err) => { if (pending.current === request) setFailed(why(err)); })
      .finally(() => {
        if (pending.current !== request) return;
        pending.current = null;
        setAsked(null);
        setStopping(false);
      });
  };

  // Hidden, it leaves a tab where it was, so it can always come back while the drill is under way.
  if (shut) {
    return open ? <button type="button" className="guide-tab" onClick={() => setShut(false)}>Practice</button> : null;
  }
  // A stop refused as the note went (one that can never lead back): the guide closes with the note, and the words
  // stay until the person closes them.
  if (!open && failed) {
    return (
      <aside className="guide" aria-label="Practice" style={place}>
        <div className="head" {...drag}><span className="lbl">Practice</span><button className="close" aria-label="Close" onClick={() => setFailed(null)}>×</button></div>
        <p className="guide-body error">{failed}</p>
      </aside>
    );
  }
  if (!open || !read) return null;
  // Which drill, as its file says it; a note from before notes kept it says nothing here.
  const which = <>
    {read.name && <p className="which"><b>{read.name}</b>{read.ask && <span className="ask">{read.ask}</span>}</p>}
    {read.gradeUnavailable && <p className="error">Unable to read the expectations for this drill.</p>}
  </>;
  // Putting the config back, asked first: shared by giving up and by ending a drill once nothing fails.
  const panel = (undoes: string, label: string, body: ReactNode) => (
    <aside className="guide" aria-label="Practice" style={place}>
      <div className="head" {...drag}><span className="lbl">Practice</span><button className="close" aria-label="Hide" onClick={() => setShut(true)}>×</button></div>
      <div className="guide-body">
        {which}
        {body}
        {asked?.stopped === "asking" && (
          <div className="revert">
            <p>{undoes}</p>
            <table className="t lines"><tbody>{asked.lines.map(([document, change], i) => <tr key={i}><td>{document}</td><td>{change}</td></tr>)}</tbody></table>
          </div>
        )}
        {asked?.stopped === "already" && <p>The config is already as it was when the drill started.</p>}
        {stopping && said.map((s, i) => <Said key={i} said={s} />)}
      </div>
      <div className="foot">
        <div className="context-slot" ref={setFooter} />
        {failed && <span className="error">{failed}</span>}
        {!asked && <button className="btn small" onClick={ask}>{label}</button>}
        {asked?.stopped === "asking" && !stopping && <>
          <button className="btn small" onClick={() => { close(); setAsked(null); }}>Keep going</button>
          <button className="btn small primary" onClick={stop}>Undo</button>
        </>}
        {asked?.stopped === "already" && <button className="btn small" onClick={() => { close(); setAsked(null); }}>Close</button>}
        {stopping && <button className="btn small" onClick={() => stopWaiting()}>Stop waiting</button>}
      </div>
    </aside>
  );
  const operator = (question: string) => scope && <AskAbout footer={footer} node={node} about={question} scope={read.run ?? scope}
    drillRun={read.run} graded={read.graded} followingOnly={!troubled}
    row={(body) => <li><span className="go">{troubled ? "Or ask" : "Result"}</span><div>{body}</div></li>}
    onAgent={(agent, investigation, ticket, published) => onOpen("agents", { id: investigation ?? "", of: agent, ticket, published })}
    onRecord={(type, id) => onOpen("records", { id, of: type })} />;
  if (!troubled) {
    const screens = visited.current.size;
    return panel("Ending the drill undoes these changes:", "End the drill", <>
        {seen
          ? <p><b>No failures reported.</b> You visited {screens} {screens === 1 ? "screen" : "screens"}. End the drill to put the config back as it was when it started.</p>
          : <p>A drill is under way on this node, and nothing fails now. End it to put the config back as it was when it started.</p>}
        {read.run && <ol>{operator(read.ask ?? "")}</ol>}
    </>);
  }
  const first = held?.find((c) => !c.status);
  const failing = first ? `${first.namespace}/${first.name} is failing${first.reason ? `: ${first.reason}` : ""}` : `${read.unmet[0]} is failing`;
  const sources: Target[] = first?.source.filter((t) => t.kind === "record" || t.kind === "every") ?? [];
  return panel("Ending the drill undoes these changes:", "End the drill", <>
      <p>A drill is under way on this node.</p>
      <ol>
        <li className={screen === "overview" ? "on" : undefined}>
          <button className="go" onClick={() => onOpen("overview")}>Overview</button>
          <span><code>{first ? `${first.namespace}/${first.name}` : read.unmet[0]}</code> is failing{first?.reason && `: ${first.reason}`}.</span>
        </li>
        {sources.length > 0 && (
          <li className={screen === "records" ? "on" : undefined}>
            <span className="go">Records</span>
            <span>It depends on {sources.map((t, i) => (
              <span key={t.address}>{i > 0 && ", "}
                <button className="link" onClick={() => onOpen("records", { id: t.address, point: t })}>
                  {t.kind === "every" ? named(t.type_name!) : named(t.address)}
                </button>
              </span>
            ))}.</span>
          </li>
        )}
        <li className={screen === "history" ? "on" : undefined}>
          <button className="go" onClick={() => onOpen("history")}>History</button>
          <span>See what changed recently.</span>
        </li>
        <li className={screen === "config" ? "on" : undefined}>
          <button className="go" onClick={() => onOpen("config")}>Review</button>
          <span>Check which settings must stay before changing anything.</span>
        </li>
        {operator(read.ask ?? failing)}
      </ol>
  </>);
}
