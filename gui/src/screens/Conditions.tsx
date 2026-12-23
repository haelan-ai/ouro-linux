// SPDX-License-Identifier: MPL-2.0

// The node's conditions on the Overview: one tile a namespace, holding when
// every condition in it holds; a tile opens that namespace as a branch graph.
// Nothing about any one namespace or condition is known here.
import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { AskAbout, type OpenAgent } from "../Ask";
import { kinds as listKinds, useNavigation, records as listRecords, type Condition, type Target, type Written } from "../api";
import { useChanged } from "../Changes";
import { ago, named, since, value } from "../fields";
import { FieldInfo, SaidInfo, TypeInfo } from "../Info";
import { useRead } from "../read";
import { Fields } from "./Records";
import { CHANGE, type Change } from "./History";
import { Cmd } from "../Section";

/** A namespace's conditions, rolled up: it holds when each of them holds. */
interface Space { namespace: string; conditions: Condition[]; failing: number }

const held = (c: Condition) => since(Date.parse(c.since) / 1000);

function spaces(conditions: Condition[]): Space[] {
  const by = new Map<string, Condition[]>();
  for (const c of conditions) by.set(c.namespace, [...(by.get(c.namespace) ?? []), c]);
  return [...by]
    .map(([namespace, all]) => ({ namespace, conditions: all.sort((a, b) => a.name.localeCompare(b.name)), failing: all.filter((c) => !c.status).length }))
    // A namespace that fails comes first.
    .sort((a, b) => Number(b.failing > 0) - Number(a.failing > 0) || a.namespace.localeCompare(b.namespace));
}

/** What a namespace's schema says of each condition in it, by name. */
function declared(value: Written | null | undefined): Map<string, string> {
  if (!value || typeof value !== "object" || Array.isArray(value)) return new Map();
  const list = value.conditions;
  if (!Array.isArray(list)) return new Map();
  return new Map(list.flatMap((c) => (c && typeof c === "object" && !Array.isArray(c) && typeof c.name === "string" && typeof c.description === "string" ? [[c.name, c.description]] : [])));
}

/** The box picked in the graph, by its key, and picking one: its details show beside the graph. */
const Pick = createContext<{ on: string | null; pick: (t: Target) => void }>({ on: null, pick: () => {} });

/** A published history relationship identifies the exact record. Only
 *  an entry on this node's History screen can open there by number. */
function useLastChange(node: string, target: Target | null) {
  const { changes } = useContext(Changes);
  const edge = useNavigation(node, "history", target, null, 1).page?.rows[0];
  if (!edge || edge.source.type_name !== CHANGE) return;
  const change = changes.find((c) => String(c.number) === edge.source.id);
  return change && { change, what: edge.field };
}

/** The node's changes, newest first, and opening one in History. */
const Changes = createContext<{ changes: Change[]; open: (n: number) => void }>({ changes: [], open: () => {} });
const Inspect = createContext<(point: Target) => void>(() => {});

const keyOf = (t: Target) => t.address;

/** A box's own props when it can be picked: a click anywhere on it picks it, and it shows when it's the one. */
function usePicked(t: Target, base: string) {
  const { on, pick } = useContext(Pick);
  return { className: `${base}${on === keyOf(t) ? " on" : ""}`, onClick: () => pick(t), "data-pick": keyOf(t) };
}

/** A box in the graph, and forked from it whatever is under it. */
function Twig({ box, children }: { box: ReactNode; children?: ReactNode[] }) {
  const under = (children ?? []).filter(Boolean);
  return (
    <div className="twig">
      {box}
      {under.length > 0 && (
        <>
          <span className="stem" />
          <div className="fork">{under}</div>
        </>
      )}
    </div>
  );
}

/** What a namespace's schema says of each of its conditions: read once a namespace is shown. */
function useDeclared(node: string, ns: string) {
  const [schema] = useRead(() => listRecords(node, ns, `${ns}.schema`), useChanged((t) => t === `${ns}.schema`), `${node} ${ns}`);
  return declared(schema?.[0]?.value);
}

/** Opening a branch asks for one page of evidence. Descend only when
 *  asked, even when a condition cites an entire collection or another
 *  condition. The path prevents a cycle from opening itself forever. */
function ConditionTwig({ node, c, all, path, home }: { node: string; c: Condition; all: Condition[]; path: string[]; home: string }) {
  const said = useDeclared(node, c.namespace);
  const here = c.point.address;
  const [open, setOpen] = useState(false);
  const evidence = useNavigation(node, "why", open ? c.point : null);
  const picked = usePicked(c.point, `box condition ${c.status ? "met" : "unmet"}`);
  const sources = [...(evidence.page?.rows.map((edge) => edge.target) ?? []), ...c.source.filter((t) => t.kind === "text")];
  const box = (
    <div {...picked}>
      <span className="name"><button type="button" className="go">{c.namespace === home ? c.name : here}</button><SaidInfo what={here} said={said.get(c.name)} /></span>
      <span className="count">{c.status ? "holds" : "fails"} for {held(c)}</span>
      {c.reason && <span className="reason">{c.reason}</span>}
      <button type="button" className="open" aria-expanded={open} onClick={(e) => { e.stopPropagation(); setOpen((o) => !o); }}>
        {open ? "Hide evidence" : "Show evidence"}
      </button>
      {evidence.pending && <span className="count">Asking…</span>}
      {evidence.error && <span className="reason">{evidence.error}</span>}
      {evidence.page && !sources.length && <span className="count">No visible citations.</span>}
      {evidence.page?.next && <span className="count">More citations in Records</span>}
    </div>
  );
  return <Twig box={box}>{open ? sources.map((t, i) => <Source key={`${i} ${t.address}`} node={node} target={t} all={all} path={[...path, here]} home={home} />) : []}</Twig>;
}

/** A record a verdict was judged from: its address, the field's value now when one field decided, and on request
 *  what the record itself links to. */
function RecordTwig({ node, target, all, path, home, short }: { node: string; target: Target; all: Condition[]; path: string[]; home: string; short?: boolean }) {
  // Expanding one record asks for just the first page of its links.
  // The Records screen continues that question a page at a time.
  const [open, setOpen] = useState(false);
  const { record, error } = useNavigation(node, "get", target);
  const links = useNavigation(node, "links", open ? target : null);
  const onward = links.page?.rows ?? [];
  const last = useLastChange(node, open ? target : null);
  const picked = usePicked(target, `box record-source${record === null ? " gone" : ""}`);
  const box = (
    <div {...picked}>
      <span className="name">
        {record ? <button type="button" className="go">{short ? target.id : named(target.address)}</button>
          : short ? target.id : named(target.address)}
        {!short && <TypeInfo type={target.type_name ?? undefined} />}
      </span>
      {target.field && <span className="count">{target.field}{record && ` = ${value(record, target.field) ?? "unset"}`}<FieldInfo type={target.type_name ?? undefined} field={target.field} /></span>}
      {record === null && <span className="count">No visible record.</span>}
      {last && <span className="count changed">{last.what} in #{last.change.number} · {ago(last.change.time)}</span>}
      {(error || links.error) && <span className="reason">{error || links.error}</span>}
      {links.pending && <span className="count asking"><span className="spin" aria-hidden="true" />links</span>}
      {record && (
        <button type="button" className="open" aria-expanded={open} onClick={(e) => { e.stopPropagation(); setOpen((o) => !o); }}>
          {open ? "Hide links" : "Show links"}
        </button>
      )}
      {links.page && !onward.length && <span className="count">No visible links.</span>}
      {links.page?.next && <span className="count">More links in Records</span>}
    </div>
  );
  const under = open ? onward.map((l, i) => <Source key={`${i} ${l.target.address}`} node={node} target={l.target} via={l.field} all={all} path={[...path, target.address]} home={home} />) : [];
  return <Twig box={box}>{under}</Twig>;
}

/** One thing a verdict or a record points to, drawn by what it is: a condition, a record, every record of a type,
 *  or plain words, shown as written. */
function Source({ node, target, via, all, path, home }: { node: string; target: Target; via?: string; all: Condition[]; path: string[]; home: string }) {
  if (path.includes(target.address)) {
    return <Twig box={<div className="box"><span className="name">{target.address}</span><span className="count">shown above</span></div>} />;
  }
  if (target.kind === "condition") {
    const c = all.find((x) => x.namespace === target.namespace && x.name === target.name);
    if (c) return <ConditionTwig node={node} c={c} all={all} path={path} home={home} />;
    return <Twig box={<div className="box"><span className="name">{target.address}</span><span className="count">No visible condition.</span></div>} />;
  }
  if (target.kind === "record") return <RecordTwig node={node} target={target} all={all} path={path} home={home} />;
  if (target.kind === "every") return <EveryTwig node={node} target={target} via={via} all={all} path={path} home={home} />;
  const box = (
    <div className="box">
      {via && <span className="count">{via}</span>}
      <span className="reason">{target.address}</span>
    </div>
  );
  return <Twig box={box} />;
}

/** How many records of a type are drawn under "every"; the rest are counted. */
const EVERY_SHOWN = 8;

/** A whole type as a source: the type, as the Records graph draws one, and forked from it each record held now,
 *  named by its id alone and followable in turn. */
function EveryTwig({ node, target, via, all, path, home }: { node: string; target: Target; via?: string; all: Condition[]; path: string[]; home: string }) {
  const type = target.type_name!;
  const [open, setOpen] = useState(false);
  const [records, failed] = useRead(() => open ? listRecords(node, target.namespace, type) : Promise.resolve(null),
    useChanged((t) => t === type), `${node} ${target.address} ${open}`);
  const picked = usePicked(target, "box");
  const box = (
    <div {...picked}>
      {via && <span className="count">{via}</span>}
      <span className="name"><button type="button" className="go">{named(type)}</button><TypeInfo type={type} /></span>
      <button type="button" className="open" aria-expanded={open} onClick={(e) => { e.stopPropagation(); setOpen((o) => !o); }}>
        {open ? "Hide records" : "Show records"}
      </button>
      {open && failed && <span className="reason">{failed}</span>}
      {open && !failed && (records ? <span className="count">{records.length} {records.length === 1 ? "record" : "records"}</span>
        : <span className="count asking"><span className="spin" aria-hidden="true" />records</span>)}
    </div>
  );
  const shown = (records ?? []).slice(0, EVERY_SHOWN);
  const under = shown.map((r) => (
    <RecordTwig key={r.id} node={node} target={r.point} all={all} path={[...path, target.address]} home={home} short />
  ));
  if (records && records.length > EVERY_SHOWN) under.push(<Twig key="more" box={<div className="box"><span className="count">and {records.length - EVERY_SHOWN} more</span></div>} />);
  return <Twig box={box}>{open && !failed ? under : []}</Twig>;
}

/** What a target is called in a list: its kind and name, every record of a type, or its words as written. */
function called(t: Target): string {
  if (t.kind === "condition") return t.address;
  if (t.kind === "every") return `all ${named(t.type_name ?? "")} records`;
  if (t.kind === "record") return `${named(t.address)}${t.field ? ` · ${t.field}` : ""}`;
  return t.address;
}

/** Leads on: each a link that picks what it names, under what leads there. */
function Onward({ label, to }: { label: string; to: { key: string; via?: string; target: Target }[] }) {
  const { pick } = useContext(Pick);
  if (to.length === 0) return null;
  return (
    <div className="onward">
      <span className="sub">{label}</span>
      {to.map((l) => (
        <button key={l.key} type="button" className="link" disabled={l.target.kind === "text"} onClick={() => pick(l.target)}>
          {l.via && <span className="via">{l.via}</span>}{called(l.target)}
        </button>
      ))}
    </div>
  );
}

/** A condition, picked: its verdict, why, and what it was judged from. */
function PickedCondition({ node, c, onAgent, onRecord }: {
  node: string; c: Condition; onAgent: OpenAgent; onRecord: (type: string, id?: string) => void;
}) {
  const said = useDeclared(node, c.namespace);
  const here = c.point.address;
  const inspect = useContext(Inspect);
  const evidence = useNavigation(node, "why", c.point);
  return (
    <>
      <h3 className="mono">{here}<SaidInfo what={here} said={said.get(c.name)} /></h3>
      <span className={`verdict ${c.status ? "met" : "unmet"}`}>{c.status ? "Holding" : "Failing"} for {held(c)}</span>
      {c.reason && <div className="onward"><span className="sub">Why</span><p className="reason">{c.reason}</p></div>}
      {!c.status && (
        <AskAbout key={here} node={node} about={`${here} is failing${c.reason ? `: ${c.reason}` : ""}`}
          row={(body) => <div className="onward"><span className="sub">Ask</span><div className="ask">{body}</div></div>} onAgent={onAgent} onRecord={onRecord} />
      )}
      {evidence.error && <p className="error">{evidence.error}</p>}
      {evidence.page && <Onward label="Based on" to={evidence.page.rows.map((row, i) => ({ key: String(i), target: row.target }))} />}
      {evidence.query && <Cmd of={evidence.query} />}
      <div className="row"><button type="button" className="btn" onClick={() => inspect(c.point)}>Why in Records</button></div>
    </>
  );
}

/** A record, picked: its fields as the Records screen shows them, where it links, and where to change it when its
 *  kind takes config. */
function PickedRecord({ node, target, config, onConfig }: {
  node: string; target: Target; config: boolean; onConfig: (namespace: string, type: string) => void;
}) {
  const { pick } = useContext(Pick);
  const inspect = useContext(Inspect);
  const type = target.type_name!;
  const { record, error, query } = useNavigation(node, "get", target);
  const links = useNavigation(node, "links", target);
  const history = useContext(Changes);
  const last = useLastChange(node, target);
  return (
    <>
      <h3 className="mono">{named(target.address)}<TypeInfo type={type} /></h3>
      {record === null && <p className="count">No visible record.</p>}
      {error && <p className="error">{error}</p>}
      {last && (
        <p className="changed">
          {last.what[0].toUpperCase() + last.what.slice(1)} in <button type="button" className="link" onClick={() => history.open(last.change.number)}>#{last.change.number}</button>
          {" "}by {last.change.requester}, {ago(last.change.time)}
        </p>
      )}
      {record && <Fields record={record} links={links.page?.rows} onFollow={pick} />}
      {query && <Cmd of={query} />}
      {links.error && <p className="error">{links.error}</p>}
      {links.page && <Onward label="Links to" to={links.page.rows.map((l, i) => ({ key: String(i), via: l.field, target: l.target }))} />}
      {links.page?.next && <span className="count">More links in Records</span>}
      {links.query && <Cmd of={links.query} />}
      <div className="row">
        {config && <button type="button" className="btn primary" onClick={() => onConfig(target.namespace, type)}>Edit in Configuration</button>}
        <button type="button" className="btn" onClick={() => inspect(target)}>Open in Records</button>
      </div>
    </>
  );
}

/** Every record of a type, picked: how many there are now, each one to pick. */
function PickedEvery({ node, target }: { node: string; target: Target }) {
  const inspect = useContext(Inspect);
  const type = target.type_name!;
  const [records] = useRead(() => listRecords(node, target.namespace, type), useChanged((t) => t === type), `${node} ${target.address}`);
  return (
    <>
      <h3 className="mono">all {named(type)} records<TypeInfo type={type} /></h3>
      {records ? <span className="count">{records.length} {records.length === 1 ? "record" : "records"} now</span>
        : <span className="count asking"><span className="spin" aria-hidden="true" />records</span>}
      {records && <Onward label="Records" to={records.map((r) => ({ key: r.id, target: r.point }))} />}
      <div className="row"><button type="button" className="btn" onClick={() => inspect(target)}>Open in Records</button></div>
    </>
  );
}

/** One namespace up close, as a branch graph: the namespace, its conditions, and under each what it was judged
 *  from, as deep as the node's links go. A box picked shows its details beside the graph. */
function Focus({ node, space, all, onClose, onRecord, onConfig, changes, onChange, onAgent }: {
  node: string; space: Space; all: Condition[]; onClose: () => void; onAgent: OpenAgent;
  onRecord: (type: string, id?: string) => void; onConfig: (namespace: string, type: string) => void;
  changes: Change[]; onChange: (n: number) => void;
}) {
  const ns = space.namespace;
  const [picked, setPicked] = useState<Target | null>(null);
  useEffect(() => setPicked(null), [ns]);
  // The kinds that take config, so a picked record of one can be edited.
  const [configured] = useRead(() => listKinds(node), useChanged((t) => t.endsWith(".schema")), node);
  const condition = picked?.kind === "condition" ? all.find((c) => c.namespace === picked.namespace && c.name === picked.name) : undefined;
  const pick = { on: picked ? keyOf(picked) : null, pick: (t: Target) => setPicked((p) => (p && keyOf(p) === keyOf(t) ? null : t)) };

  // The details open under the picked box, inside the graph, so they scroll with it and take none of its width. A
  // pick from the details moves them to that box when the graph draws it, and leaves them where they are if not.
  const tree = useRef<HTMLDivElement>(null);
  const [at, setAt] = useState<{ top: number; left: number } | null>(null);
  const pop = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const here = tree.current;
    if (!here || !picked) { setAt(null); return; }
    const place = () => {
      const box = here.querySelector<HTMLElement>(`[data-pick="${CSS.escape(keyOf(picked))}"]`);
      if (!box) return;
      const base = here.getBoundingClientRect();
      const r = box.getBoundingClientRect();
      setAt({ top: r.bottom - base.top + 8, left: Math.max(0, Math.min(r.left - base.left, base.width - POP_WIDTH)) });
    };
    place();
    // Brought into view once a pick opens it, as a card under a low box would open past the window's edge.
    const still = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    requestAnimationFrame(() => pop.current?.scrollIntoView({ behavior: still ? "auto" : "smooth", block: "nearest" }));
    // The graph moves as its reads come in.
    const watch = new ResizeObserver(place);
    watch.observe(here);
    return () => watch.disconnect();
  }, [picked]);
  useEffect(() => {
    if (!picked) return;
    const close = (e: KeyboardEvent) => { if (e.key === "Escape") setPicked(null); };
    window.addEventListener("keydown", close);
    return () => window.removeEventListener("keydown", close);
  }, [picked]);

  return (
    <Changes.Provider value={{ changes, open: onChange }}>
    <Pick.Provider value={pick}>
      <div className="focus">
        <button type="button" className="close" aria-label="Close" onClick={onClose}>×</button>
        <div className="graph">
          <div className="tree" ref={tree}>
            <div className="box root">
              <span className="name">{ns}<TypeInfo type={ns} /></span>
              <span className="count">namespace</span>
            </div>
            <span className="stem" />
            <div className="fork">
              {space.conditions.map((c) => <ConditionTwig key={c.name} node={node} c={c} all={all} path={[]} home={ns} />)}
            </div>
            {picked && at && (
              <div className="pop" ref={pop} role="dialog" aria-label={called(picked)} style={{ top: at.top, left: at.left, width: POP_WIDTH }}>
                <button type="button" className="shut" aria-label="Close" onClick={() => setPicked(null)}>×</button>
                {condition && <PickedCondition node={node} c={condition} onAgent={onAgent} onRecord={onRecord} />}
                {picked.kind === "condition" && !condition && <p className="count">No visible condition at {picked.address}.</p>}
                {picked.kind === "record" && picked.type_name && picked.id && (
                  <PickedRecord key={picked.address} node={node} target={picked} onConfig={onConfig}
                    config={(configured ?? []).some((k) => k.namespace === picked.namespace && k.type === picked.type_name)} />
                )}
                {picked.kind === "every" && picked.type_name && <PickedEvery key={picked.address} node={node} target={picked} />}
              </div>
            )}
          </div>
        </div>
      </div>
    </Pick.Provider>
    </Changes.Provider>
  );
}

/** How wide the details under a picked box are. */
const POP_WIDTH = 400;

/** Every condition, a tile a namespace; a tile opens that namespace's focus. A namespace that starts failing opens
 *  by itself when nothing else is open. */
export function Conditions({ node, conditions, onRecord, onConfig, changes, onChange, onAgent, onInspect }: {
  onInspect: (point: Target) => void;
  node: string; conditions: Condition[]; onRecord: (type: string, id?: string) => void; onConfig: (namespace: string, type: string) => void;
  /** Opens an agent's screen, at an investigation when there is one. */
  onAgent: OpenAgent;
  /** The node's changes, newest first: a record's box says which last touched it. */
  changes: Change[]; onChange: (n: number) => void;
}) {
  const all = spaces(conditions);
  const [focus, setFocus] = useState<string | null>(null);
  const failing = all.filter((s) => s.failing > 0).map((s) => s.namespace);
  useEffect(() => { if (failing.length > 0) setFocus((f) => f ?? failing[0]); }, [failing.join(" ")]);
  const open = all.find((s) => s.namespace === focus);
  const latest = conditions.length ? since(Math.max(...conditions.map((c) => Date.parse(c.since))) / 1000) : null;
  return (
    <>
      <span className="count">
        {failing.length > 0 ? `${failing.length} of ${all.length} namespaces fail` : `All ${conditions.length} conditions hold in ${all.length} namespaces`}
        {latest && ` · the latest changed ${latest} ago`}
      </span>
      <div className="spaces">
        {all.map((s) => (
          <button key={s.namespace} type="button" className={`space ${s.failing ? "unmet" : "met"}${s.namespace === focus ? " on" : ""}`}
            aria-pressed={s.namespace === focus} onClick={() => setFocus((f) => (f === s.namespace ? null : s.namespace))}>
            <span className="name">{s.namespace}</span>
            {s.failing > 0 && <span className="fails">{s.failing} {s.failing === 1 ? "fails" : "fail"}</span>}
          </button>
        ))}
      </div>
      <Inspect.Provider value={onInspect}>
        {open && <Focus node={node} space={open} all={conditions} onClose={() => setFocus(null)} onRecord={onRecord} onConfig={onConfig} changes={changes} onChange={onChange} onAgent={onAgent} />}
      </Inspect.Provider>
    </>
  );
}
