// SPDX-License-Identifier: MPL-2.0

// Practice: a drill breaks something on a node marked for practice, signed
// as you, and you find it through these screens; then the operator gets the
// same drill. The drills are the files in the cli's home, `drills/`; the
// player is the cli library's, the same `ouro drill` runs; this screen only
// draws what it answers and says. Nothing here keeps drill state: a drill is
// under way while the cli keeps its note on this computer.
import { Fragment, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { conditions, drills as listDrills, practice as readPractice, startDrill, stopWaiting, why, type Drill, type DrillSaid, type Practice as Read } from "../api";
import { useChanged } from "../Changes";
import { useCoach } from "../Coach";
import { useSchema } from "../Info";
import { useRead } from "../read";
import { Section } from "../Section";
import type { Open } from "../open";

/** Drills in sections by the domain each file names, the sections sorted by that word; files that name none come
 *  last, without a heading. Inside a section the drills keep their order, by file name. */
const sections = (drills: Drill[]): [string, Drill[]][] => {
  const by = new Map<string, Drill[]>();
  for (const d of drills) by.set(d.domain, [...(by.get(d.domain) ?? []), d]);
  return [...by].sort(([a], [b]) => (a === "") !== (b === "") ? (a === "" ? 1 : -1) : a.localeCompare(b));
};

/** A seed for the player: one per start, small enough to type back, so the operator's pass can plant the same drill. */
const seed = () => Math.floor(Math.random() * 1_000_000);

// Whether this window is starting a drill: the guide waits until the start has answered, so the moments before
// the trouble shows don't read as a drill solved. Kept in the window only.
let startingNow = false;
const starts = new Set<() => void>();
const startingDrill = (on: boolean) => { startingNow = on; starts.forEach((heard) => heard()); };
/** Whether this window is starting a drill now. */
export function useStarting(): boolean {
  const [on, setOn] = useState(startingNow);
  useEffect(() => {
    const heard = () => setOn(startingNow);
    starts.add(heard);
    return () => { starts.delete(heard); };
  }, []);
  return on;
}

/** What the player says while `on`, newest last; emptied each time it turns on. */
export function useSaid(on: boolean): DrillSaid[] {
  const [said, setSaid] = useState<DrillSaid[]>([]);
  useEffect(() => {
    if (!on) return;
    setSaid([]);
    const stop = listen<DrillSaid>("drill-said", ({ payload }) => setSaid((s) => [...s, payload]));
    return () => { stop.then((u) => u()); };
  }, [on]);
  return said;
}

/** One thing the player said, in the screen's words. */
export function Said({ said, now = true }: { said: DrillSaid; now?: boolean }) {
  // Only what it waits for now turns; what it waited for before stays still.
  const spin = now && <span className="spin" aria-hidden="true" />;
  switch (said.said) {
    case "wayback": return <p>To undo it from a terminal: <code>{said.command}</code></p>;
    case "started": return <p>Started.</p>;
    case "waiting": return <p className="asking">{spin}Waiting for <code>{said.shows}</code> to fail.</p>;
    case "puttingback": return <p className="asking">{spin}Undoing the change.</p>;
    case "settling": return <p className="asking">{spin}Waiting for the node to recover.</p>;
    case "unready": return <p className="asking">{spin}Waiting for the node to miss what this drill needs from this computer. If it doesn't, stop anything already running for this drill.</p>;
    case "run": return <div className="run"><p>Run this on this computer, in place of anything running for this drill:</p><pre className="command">{said.command}</pre></div>;
    case "marking": return <p className="asking">{spin}Waiting for every condition to hold and the node to mark its config good.</p>;
  }
}

export function Practice({ node, onOpen }: { node: string; onOpen: (screen: "config" | "overview", open?: Omit<Open, "at">) => void }) {
  const [listed, drillsFailed] = useRead(() => listDrills(), 0, "drills");
  const drills = listed?.drills ?? null;
  const anything = useChanged(() => true);
  const [read, readFailed] = useRead(() => readPractice(node), anything, node);
  const [picked, setPicked] = useState<Drill | null>(null);
  const [starting, setStarting] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const said = useSaid(starting);
  const coach = useCoach();
  // The mark's switch, as its schema names it: the one yes-or-no field a person sets.
  const flag = useSchema(read?.mark)?.fields.find((f) => f.shape === "bool")?.name;
  // Marking the node: Configuration opens on the mark's kind, and the coach shows each step there.
  const mark = (r: Read) => {
    onOpen("config", { id: r.namespace, of: r.mark });
    coach([
      { at: `[data-coach="add ${r.mark}"]`, say: "Press + to add the practice document.", until: "press" },
      flag
        ? { at: ".editor", say: `Set ${flag} to true.`, until: () => set(flag) }
        : { at: ".editor", say: "Fill in the document.", until: "next" },
      { at: '[data-coach="apply"]', say: "Sign and apply. Then go back to Practice.", until: "press" },
    ]);
  };
  useEffect(() => { if (!picked && drills?.length) setPicked(drills[0]); }, [drills]);

  const start = () => {
    if (!picked) return;
    setStarting(true);
    startingDrill(true);
    setFailed(null);
    startDrill(node, picked.file, seed())
      .then(() => onOpen("overview"))
      .catch((err) => setFailed(why(err)))
      .finally(() => { setStarting(false); startingDrill(false); });
  };

  const missing = drillsFailed ?? readFailed;
  return (
    <>
      <div className="screen-head">
        <h1>Practice</h1>
        <p className="lede">A drill breaks one thing on a node so you can practice finding and fixing it.</p>
      </div>
      {missing && <p className="error">{missing}</p>}
      {!missing && (
        <div className="panes practice">
          <Section as="nav" className="list pane" label="Drills" style={{ width: 300 }} from={null}>
            {drills === null && <span className="count">asking…</span>}
            {drills?.length === 0 && <span className="count">No drills yet. A drill is a file in <code>{listed!.folder}</code>.</span>}
            {drills && sections(drills).map(([domain, these]) => (
              <Fragment key={domain}>
                {domain && <span className="ns">{domain}</span>}
                {these.map((d) => (
                  <button key={d.file} className={d.file === picked?.file ? "on" : undefined} onClick={() => setPicked(d)}>
                    <span className="name">{d.name}</span>
                  </button>
                ))}
              </Fragment>
            ))}
          </Section>
          {picked && (
            <Section className="pane drill" style={{ flex: 1, minWidth: 0 }} from={conditions(node)}>
              <h2>{picked.name}</h2>
              {picked.domain && <p className="domain">{picked.domain}</p>}
              {picked.refused && <p className="error">This file isn't a drill this app can play: {picked.refused}</p>}
              {!picked.refused && <p className="ask">{picked.ask}</p>}
              {!picked.refused && picked.outside && <p>This drill asks you to run commands on this computer. End them yourself when the drill is over.</p>}
              {!picked.refused && !starting && <Gate read={read} mark={mark} />}
              {!picked.refused && (starting || (read?.marked && !read.underWay && read.unmet.length === 0)) && (
                <>
                  <p>Starting a drill changes settings on this node. Investigate what happened. End the drill to review and undo its changes.</p>
                  {starting && said.length === 0 && <p className="asking"><span className="spin" aria-hidden="true" />Reading this node before changing anything.</p>}
                  {starting && said.map((s, i) => <Said key={i} said={s} now={i === said.length - 1} />)}
                  {failed && <p className="error">{failed}</p>}
                  <div className="actions">
                    {!starting && <button className="btn primary" onClick={start}>Start</button>}
                    {starting && <button className="btn" onClick={() => stopWaiting()}>Stop waiting</button>}
                  </div>
                </>
              )}
            </Section>
          )}
        </div>
      )}
    </>
  );
}

/** Whether the editor on screen has a line setting `field` to true. */
const set = (field: string) =>
  [...document.querySelectorAll(".editor .cm-line")].some((line) => new RegExp(`^\\s*${field}:\\s*true\\s*$`).test(line.textContent ?? ""));

/** What stands between the node and a drill: the mark, then a node where everything holds. */
function Gate({ read, mark }: { read: Read | null; mark: (read: Read) => void }) {
  if (!read) return <p className="asking"><span className="spin" aria-hidden="true" />Checking the node.</p>;
  if (!read.marked) {
    return (
      <>
        <p>Drills only run on a node marked for practice. Start walks you through marking this one.</p>
        <div className="actions"><button className="btn primary" onClick={() => mark(read)}>Start</button></div>
      </>
    );
  }
  if (read.underWay) {
    return <p>A drill is under way on this node. End it before starting another.</p>;
  }
  if (read.unmet.length > 0) {
    return (
      <>
        <p>Something on this node is already failing, so a drill can't start.</p>
        <ul className="failing">{read.unmet.map((u) => <li key={u}><code>{u}</code></li>)}</ul>
      </>
    );
  }
  return null;
}
