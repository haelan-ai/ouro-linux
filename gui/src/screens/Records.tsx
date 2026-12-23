// SPDX-License-Identifier: MPL-2.0

import { useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { navigate, records as listRecords, types as listTypes, useNavigation, type Operation, type RecordInfo, type Relation, type Target, type TypeInfo } from "../api";
import { FieldInfo, TypeInfo as AboutType, useSchema } from "../Info";
import { useOpen, type Open } from "../open";
import { useChanged } from "../Changes";
import { ago, local, recordAddress, typeParts } from "../fields";
import { Section } from "../Section";

/** One kind and its facets: `network.Link.v1.configuration` with `network.Link.v1.state`,
 *  `.schema`, `.telemetry` and so on, each as the node names it. A facet is
 *  what follows the version, as `ouro get` writes it in `api.facet`. */
interface Family {
  namespace: string;
  /** The versioned subject, such as `network.Link.v1`. */
  name: string;
  /** As a person reads it, `ouro get`'s short form without the namespace: `Link` where v1 is the latest. */
  label: string;
  /** Its members: the type itself first, then each suffixed type. */
  members: TypeInfo[];
  /** Its records, its schemas left out: a schema describes a type, it isn't one of its records. */
  records: number;
}

/** A type's own name: its full namespace, kind and version. */
export const own = (type: string) => typeParts(type).family;

/** A kind's branches: each of its types that isn't a schema, the kind itself first; a schema whose type the node
 *  doesn't hold is a branch of its own. */
const branches = (family: Family) =>
  family.members.filter((m) => !m.type.endsWith(".schema") || !family.members.some((d) => `${d.type}.schema` === m.type));

/** Whether `family` has every word of `filter` somewhere in its members' names, case aside. */
const matches = (family: Family, filter: string) => {
  const names = family.members.map((m) => m.type).join(" ").toLowerCase();
  return filter.toLowerCase().split(/\s+/).filter(Boolean).every((word) => names.includes(word));
};

function families(types: TypeInfo[]): Family[] {
  const byName = new Map<string, Family>();
  for (const t of types) {
    const name = own(t.type);
    const family = byName.get(name) ?? { namespace: t.namespace, name, label: t.kind.slice(t.namespace.length + 1), members: [], records: 0 };
    family.members.push(t);
    if (!t.type.endsWith(".schema")) family.records += t.records;
    byName.set(name, family);
  }
  for (const family of byName.values()) family.members.sort((a, b) => a.type.length - b.type.length || a.type.localeCompare(b.type));
  return [...byName.values()];
}

/** One branch of a kind, as a box: what follows the kind's name (`state`, `action`), or for the kind itself the
 *  class its schema gives; how many records it holds; and inside, the schema that describes it, when the node
 *  publishes one. */
function Branch({ family, type, schema, on, schemaOn, onPick, onSchema }: {
  family: Family; type: TypeInfo; schema: TypeInfo | undefined; on: boolean; schemaOn: boolean;
  onPick: () => void; onSchema: () => void;
}) {
  const described = useSchema(type.type);
  const facet = type.type.slice(family.name.length + 1);
  const title = facet || described?.class || type.short.slice(type.namespace.length + 1);
  const records = type.type.endsWith(".schema") ? null : type.records;
  return (
    <div className={`box${on ? " on" : ""}`}>
      <button type="button" className="head" onClick={onPick} aria-pressed={on} title={type.type}>
        <span className="name">{title}</span>
        <span className="count">
          {records !== null && `${records} ${records === 1 ? "record" : "records"}`}
          {described?.class && described.class !== title ? ` · ${described.class}` : ""}
        </span>
      </button>
      {schema && (
        <div className={`schema${schemaOn ? " on" : ""}`}>
          <button type="button" className="open" onClick={onSchema} aria-pressed={schemaOn} title={schema.type}>schema</button>
          <AboutType type={type.type} />
        </div>
      )}
    </div>
  );
}

/** Back remembers a question and a page position. Returning asks for a fresh answer. */
interface Visit {
  point: Target;
  operation: Operation;
  after: string[];
  /** When opening a type, select a specific ID or its sole record, if any. */
  select?: string | null;
}

function start(point: Target): Visit {
  const operation = point.kind === "condition" ? "why" : point.kind === "every" ? "describe" : "get";
  return { point, operation, after: [] };
}

/** Everything the node lets this client read: by type, by ID, or by a link. */
export function Records({ node, open }: { node: string; open?: Open }) {
  const [types, setTypes] = useState<TypeInfo[] | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [trail, setTrail] = useState<Visit[]>([]);
  const visit = trail[trail.length - 1];
  const allFamilies = useMemo(() => families(types ?? []), [types]);
  const family = allFamilies.find((f) => f.members.some((m) => m.type === visit?.point.type_name));
  const member = family?.members.find((m) => m.type === visit.point.type_name);
  const [listed, setListed] = useState<{ type: string; rows: RecordInfo[]; error?: string } | null>(null);
  const records = listed && listed.type === member?.type ? listed.rows : null;
  const record = records?.find((r) => r.id === visit?.point.id);
  const select = (m: TypeInfo, id: string | null = null) => setTrail([{ ...start(m.point), select: id }]);
  const follow = (point: Target) => setTrail((before) =>
    point.address === visit?.point.address ? [...before.slice(0, -1), start(point)] : [...before, start(point)]);
  const replace = (next: Visit) => setTrail((before) => [...before.slice(0, -1), next]);
  // Narrows the types listed by name; what's picked stays picked.
  const [filter, setFilter] = useState("");
  const filterBox = useRef<HTMLInputElement>(null);
  // Live: the counts move with any change; the records shown, with their type's.
  const anyChange = useChanged(undefined, 2_000);
  // The column the graph opened last: brought into view once it's drawn, as a wide graph scrolls.
  const opened = useRef<HTMLDivElement>(null);
  // Once for each branch opened: a live re-read of the same records leaves the scroll where the person put it.
  const shownFor = useRef<string | null>(null);
  useEffect(() => {
    const now = member ? `${member.namespace} ${member.type}` : null;
    if (!records?.length || shownFor.current === now) return;
    shownFor.current = now;
    const still = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    requestAnimationFrame(() => opened.current?.scrollIntoView({ behavior: still ? "auto" : "smooth", block: "nearest", inline: "nearest" }));
  }, [records, member?.namespace, member?.type]);

  // The picked record's twins: the record of the same ID in each other branch of its kind, such as the state of an
  // intent. Drawn beside their branches and joined to it, so what was asked and what is stand side by side.
  const [paired, setPaired] = useState<{ address: string; rows: Map<string, RecordInfo> } | null>(null);
  const twins = paired && paired.address === record?.point.address ? paired.rows : new Map<string, RecordInfo>();
  useEffect(() => {
    if (!family || !member || !record?.named) { setPaired(null); return; }
    const others = branches(family).filter((b) => b.type !== member.type && !b.type.endsWith(".schema") && b.records > 0);
    let live = true;
    // A visual comparison by ID asks only for that ID in each other facet.
    Promise.all(others.map((b) => navigate(node, "get", recordAddress(b.type, record.id))
      .then((answer) => answer.kind === "value" ? answer.record : null)
      .catch(() => null)))
      .then((found) => {
        const rows = new Map<string, RecordInfo>();
        for (const r of found) if (r?.point.type_name) rows.set(r.point.type_name, r);
        if (live) setPaired({ address: record.point.address, rows });
      });
    return () => { live = false; };
  }, [node, family?.name, member?.type, record?.id, anyChange]);

  // The dashed line joining the picked record and its twins, measured from the boxes once they're drawn.
  const tree = useRef<HTMLDivElement>(null);
  const [join, setJoin] = useState<{ x: number; ends: { y: number; from: number }[] } | null>(null);
  useLayoutEffect(() => {
    const at = tree.current;
    const boxes = at ? [...at.querySelectorAll<HTMLElement>("[data-twin]")] : [];
    if (!at || boxes.length < 2) { setJoin(null); return; }
    const base = at.getBoundingClientRect();
    const ends = boxes.map((b) => { const r = b.getBoundingClientRect(); return { y: r.top + r.height / 2 - base.top, from: r.right - base.left }; });
    // Spaced as the solid lines are: each arm leaves its box's edge, and the spine stands one stem (18px) out.
    setJoin({ x: Math.max(...ends.map((e) => e.from)) + 18, ends });
  }, [twins, records, record?.id, member?.type]);

  // ⌘F reaches the filter from anywhere on the screen.
  useEffect(() => {
    const find = (e: globalThis.KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key === "f") { e.preventDefault(); filterBox.current?.focus(); filterBox.current?.select(); }
    };
    window.addEventListener("keydown", find);
    return () => window.removeEventListener("keydown", find);
  }, []);

  const memberChanged = useChanged((t) => t === member?.type);

  useEffect(() => {
    let live = true;
    listTypes(node)
      .then((found) => { if (live) { setTypes(found); setFailed(null); } })
      .catch((err) => { if (live) { setTypes(null); setFailed(String(err)); } });
    return () => { live = false; };
  }, [node, anyChange]);

  // The tree shows the selected type. Its response can arrive after the
  // reader has followed a link into another namespace.
  useEffect(() => {
    if (!member) { setListed(null); return; }
    let live = true;
    listRecords(node, member.namespace, member.type)
      .then((rows) => { if (live) setListed({ type: member.type, rows }); })
      .catch((err) => { if (live) setListed({ type: member.type, rows: [], error: String(err) }); });
    return () => { live = false; };
  }, [node, member?.namespace, member?.type, memberChanged]);

  useEffect(() => {
    if (!records || visit?.select === undefined) return;
    const found = visit.select === null ? (records.length === 1 ? records[0] : null) : records.find((r) => r.id === visit.select);
    if (found) setTrail([start(found.point)]);
  }, [visit, records]);

  const grouped = useMemo(() => {
    const byNamespace = new Map<string, Family[]>();
    for (const f of allFamilies) byNamespace.set(f.namespace, [...(byNamespace.get(f.namespace) ?? []), f]);
    return [...byNamespace];
  }, [allFamilies]);

  const shown = useMemo(
    () => grouped.map(([namespace, inside]) => [namespace, inside.filter((f) => matches(f, filter))] as const).filter(([, inside]) => inside.length > 0),
    [grouped, filter],
  );

  const pick = (f: Family) => {
    const all = branches(f);
    select(all.find((m) => m.records > 0) ?? all[0] ?? f.members[0]);
  };

  useOpen(open, ({ id, of, point }) => {
    if (point) { setTrail([start(point)]); return true; }
    if (of) {
      const known = types?.find((m) => m.type === of);
      if (known) select(known, id);
      return !!known;
    }
    const found = allFamilies.find((f) => f.name === id);
    if (found) pick(found);
    return !!found;
  });

  // Enter picks the first type left; Escape empties the filter.
  const keys = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter" && shown.length > 0) pick(shown[0][1][0]);
    if (e.key === "Escape") setFilter("");
  };

  return (
    <>
      <div className="screen-head">
        <h1>Records</h1>
      </div>
      {failed && <p className="error">{failed}</p>}
      {listed?.type === member?.type && listed?.error && <p className="error">{listed.error}</p>}
      <div className="panes">
        <Section as="nav" className="list pane filtering" label="Types" style={{ width: 260 }} from={listTypes(node)}>
          <input ref={filterBox} className="filter" type="search" value={filter} placeholder="Filter types"
            aria-label="Filter types" spellCheck={false} autoCorrect="off" autoCapitalize="off"
            onChange={(e) => setFilter(e.target.value)} onKeyDown={keys} />
          {types === null && !failed && <span className="count">asking…</span>}
          {types !== null && shown.length === 0 && <span className="empty">none</span>}
          {shown.map(([namespace, inside]) => (
            <div key={namespace} style={{ display: "contents" }}>
              <span className="ns">{namespace}<AboutType type={namespace} /></span>
              {inside.map((f) => (
                <button key={f.name} className={f.name === family?.name ? "on" : undefined} onClick={() => pick(f)}
                  title={f.name}>
                  <span className="name">{f.label}</span>
                  <span className="count">{f.records}</span>
                </button>
              ))}
            </div>
          ))}
        </Section>
        {family && member && (
          <Section className="pane graph" from={listRecords(node, member.namespace, member.type)}>
            <div className="tree" ref={tree} style={join ? { minWidth: join.x + 40 } : undefined}>
              <div className="box root">
                <span className="name">{family.label}<AboutType type={family.name} /></span>
                <span className="count">{family.namespace}</span>
              </div>
              <span className="stem" />
              <div className="fork">
                {branches(family).map((b) => {
                  const schema = family.members.find((m) => m.type === `${b.type}.schema`);
                  const picked = member.type === b.type;
                  const shown = picked ? records?.filter((r) => r.named !== null || visit.point.kind === "every") ?? [] : [];
                  return (
                    <div key={b.type} className="twig">
                      <Branch family={family} type={b} schema={schema} on={picked} schemaOn={member.type === schema?.type}
                        onPick={() => select(b)} onSchema={() => schema && select(schema)} />
                      {picked && records === null && <span className="count" style={{ paddingLeft: 12 }}>asking…</span>}
                      {!picked && twins.has(b.type) && (() => {
                        const twin = twins.get(b.type)!;
                        return (
                          <>
                            <span className="stem" />
                            <div className="fork">
                              <div className="twig">
                                <button type="button" className="box record twin" data-twin="" onClick={() => follow(twin.point)} title={twin.address}>
                                  <span className="name">{twin.id}</span><span className="count">v{twin.version}</span>
                                </button>
                              </div>
                            </div>
                          </>
                        );
                      })()}
                      {shown.length > 0 && (
                        <>
                          <span className="stem" />
                          <div className="fork" ref={opened}>
                            {shown.map((r) => (
                              <div key={r.id} className="twig">
                                <button type="button" className={`box record${r.id === record?.id ? " on" : ""}`} onClick={() => follow(r.point)}
                                  data-twin={r.id === record?.id && twins.size > 0 ? "" : undefined}>
                                  <span className="name">{r.id}</span><span className="count">v{r.version}</span>
                                </button>
                              </div>
                            ))}
                          </div>
                        </>
                      )}
                    </div>
                  );
                })}
              </div>
              {join && (
                <div className="join" aria-hidden="true">
                  {join.ends.map((e, i) => <span key={i} className="arm" style={{ top: e.y - 0.5, left: e.from, width: join.x - e.from }} />)}
                  <span className="spine" style={{ left: join.x, top: Math.min(...join.ends.map((e) => e.y)), height: Math.max(...join.ends.map((e) => e.y)) - Math.min(...join.ends.map((e) => e.y)) }} />
                </div>
              )}
            </div>
          </Section>
        )}
        {visit && <Navigation node={node} visit={visit} replace={replace} follow={follow}
          back={trail.length > 1 ? () => setTrail((before) => before.slice(0, -1)) : undefined} />}
      </div>
    </>
  );
}

const questions: Record<Operation, string> = {
  get: "Record", describe: "Schema", links: "Links", references: "References",
  members: "Members", history: "History", why: "Why",
};

function Navigation({ node, visit, replace, follow, back }: {
  node: string; visit: Visit; replace: (next: Visit) => void; follow: (point: Target) => void; back?: () => void;
}) {
  const { point, operation, after } = visit;
  const { query, pending, error, record, page } = useNavigation(node, operation, point, after[after.length - 1] ?? null);
  const links = useNavigation(node, "links", record?.point ?? null);
  const choices: Operation[] = point.kind === "condition" ? ["why", "links", "references"]
    : point.kind === "every" ? ["describe", "references"]
    : ["get", "describe", "links", "references", "members", "history", "why"];
  const ask = (op: Operation, pages: string[] = []) => replace({ point, operation: op, after: pages });
  const next = page?.next;
  // After following an address or moving to another page, put the
  // keyboard at the new heading instead of leaving focus on a removed row.
  const heading = useRef<HTMLHeadingElement>(null);
  useLayoutEffect(() => {
    if (heading.current?.offsetParent) heading.current.focus();
  }, [point.address, after.length]);
  return (
    <Section as="article" className="pane navigation" from={query && links.query ? [query, links.query] : query}>
      {back && <button type="button" className="link" onClick={back}>‹ Back to previous address</button>}
      <h2 className="mono" ref={heading} tabIndex={-1}>{point.address}{point.field && ` #${point.field}`}<AboutType type={point.type_name ?? undefined} /></h2>
      <div className="chips" role="group" aria-label="Inspect">
        {choices.map((op) => (
          <button type="button" key={op} className={`chip pick${operation === op ? " on" : ""}`} aria-pressed={operation === op}
            onClick={() => ask(op)}>{questions[op]}</button>
        ))}
      </div>
      {pending && <p className="count">Asking…</p>}
      {error && <p className="error" role="alert">{error}</p>}
      {record === null && <p className="count">No visible {operation === "get" ? "record" : "schema"}.</p>}
      {record && (
        <>
          <p className="count">
            {operation === "describe" && <button type="button" className="link" onClick={() => follow(record.point)}>{record.point.address}</button>}
            {" "}Revision {record.version}
          </p>
          <Fields record={record} links={links.page?.rows} onFollow={follow} />
        </>
      )}
      {page && (
        <div className="relations">
          {page.rows.length === 0 && <p className="count">No visible {operation === "why" ? "citations" : operation === "history" ? "changes" : questions[operation].toLowerCase()}.</p>}
          {page.rows.map((edge, i) => (
            <div key={i}>
              <Endpoint point={edge.source} root={point} follow={follow} />
              <span className="count">{edge.field} · {edge.role} →</span>
              <Endpoint point={edge.target} root={point} follow={follow} />
            </div>
          ))}
        </div>
      )}
      {(next || after.length > 0) && (
        <div className="row">
          {after.length > 0 && <button type="button" className="btn small" onClick={() => ask(operation)}>First page</button>}
          {page && after.length > 1 && <button type="button" className="btn small" onClick={() => ask(operation, after.slice(0, -1))}>Previous</button>}
          {next && <button type="button" className="btn small" onClick={() => ask(operation, [...after, next])}>Next page</button>}
        </div>
      )}
    </Section>
  );
}

/** A reverse lookup can lead both to the writer and to a whole collection.
 *  Each visible endpoint that leads somewhere else gets its own button. */
function Endpoint({ point, root, follow }: { point: Target; root: Target; follow: (point: Target) => void }) {
  const label = point.field ? `${point.address} #${point.field}` : point.address;
  return point.address === root.address ? <span>{label}</span>
    : <button type="button" className="link" onClick={() => follow(point)}>{label}</button>;
}

/** A record's fields: what the schema says each is (a fact, or a measurement that moves on its own) under its name,
 *  a linked value as a link that `onFollow` follows, and a number with its unit. */
export function Fields({ record, links, onFollow }: {
  record: RecordInfo; links?: Relation[]; onFollow: (t: Target) => void;
}) {
  const type = record.point.type_name!;
  // A list can name several destinations through the same field. Offer
  // only unambiguous shortcuts. The Links page shows each row in full.
  const targets = new Map<string, Relation>();
  for (const row of links ?? []) targets.set(row.field, row);
  const names = new Set<string>();
  for (const [name] of record.fields) {
    if (names.has(name)) targets.delete(name);
    names.add(name);
  }
  const schema = useSchema(type);
  const fields = new Map(schema?.fields.map((field) => [field.name, field] as const));
  return (
    <table className="t">
      <thead>
        <tr>
          <th scope="col" style={{ width: "30%" }}>Field</th><th scope="col">Value</th>
        </tr>
      </thead>
      <tbody>
        {record.fields.map(([name, value], i) => {
          const to = targets.get(name);
          const field = fields.get(name);
          return (
            <tr key={i}>
              <td className="name">
                {name}<FieldInfo type={type} field={name} />
                {field?.value && <span className="is">{field.value}</span>}
              </td>
              <td className={value.includes("\n") ? "block" : undefined}>
                {to ? <button type="button" className="link" onClick={() => onFollow(to.target)}>{value}</button> : readable(value, field?.unit ?? "")}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

/** A field's value as a person reads it: a time in seconds since 1970 as the time and how long ago, a number with
 *  its unit, else as written. */
function readable(value: string, unit: string): string {
  const n = Number(value);
  if (!unit || value.trim() === "" || !Number.isFinite(n)) return value;
  if (unit === "unix-seconds") return `${local(n)} (${ago(n)})`;
  return `${n.toLocaleString()} ${unit}`;
}
