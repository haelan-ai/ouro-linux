// SPDX-License-Identifier: MPL-2.0

// Every measurement the node's schemas mark, with its recent past as the
// node keeps it (the type's address plus `.series`). This app records
// nothing: it draws what the API returns. Nothing about any one type is
// known here.
import { Fragment, useLayoutEffect, useRef, useState, type MouseEvent } from "react";
import { records as listRecords, schemas as listSchemas, series as listSeries, types as listTypes, type Described, type Field as FieldShape, type RecordInfo, type Target, type TypeInfo as Held, type Written } from "../api";
import { useChanged } from "../Changes";
import { ago, plural, value } from "../fields";
import { FieldInfo, TypeInfo } from "../Info";
import { Section } from "../Section";
import { EVERY, useRead } from "../read";

/** A type the node holds records of, and the fields its schema marks a measurement that hold a number. */
interface Measured { point: Target; namespace: string; type: string; short: string; fields: FieldShape[] }

/** Every type with records whose schema marks a number a measurement: a reading that moves on its own while the
 *  node is healthy. The schemas say which fields, and their units. */
function measured(schemas: Described[], held: Held[]): Measured[] {
  const holding = new Map(held.filter((t) => t.records > 0).map((t) => [t.type, t]));
  return schemas.flatMap((d) => {
    const t = holding.get(d.type);
    const fields = d.fields.filter((f) => f.value === "measurement" && f.shape === "integer");
    return t && fields.length > 0 ? [{ point: t.point, namespace: d.namespace, type: d.type, short: t.short, fields }] : [];
  });
}

/** A measurement as a person reads it: a time in seconds since 1970 as how long ago, else the number and its unit. */
function amount(written: string | number | undefined, unit: string): string {
  if (written === undefined || written === "") return "—";
  const n = Number(written);
  if (!Number.isFinite(n)) return String(written);
  if (unit === "unix-seconds") return ago(n);
  return unit ? `${n.toLocaleString()} ${unit}` : n.toLocaleString();
}

/** Records a graph draws lines for; a type with more shows the rest in the table only. */
const LINES = 8;
/** The categorical order, a color a record by its place among the type's records (checked for contrast and color
 *  blindness on the card's ground). */
const COLORS = ["#338ced", "#e76624", "#00a888", "#d28e05", "#e24d8b", "#0aac23", "#9887ef", "#eb6263"];

/** One field's points as the node gives them: Unix seconds, and the value from then on (none where it was unset). */
type Points = [number, number | null][];

/** A series record's points for each field, by field name. */
function points(written: Written | null | undefined): Map<string, Points> {
  const out = new Map<string, Points>();
  if (!written || typeof written !== "object" || Array.isArray(written)) return out;
  const fields = written.fields;
  if (!fields || typeof fields !== "object" || Array.isArray(fields)) return out;
  for (const [name, list] of Object.entries(fields)) {
    if (!Array.isArray(list)) continue;
    out.set(name, list.flatMap((p) => {
      if (!p || typeof p !== "object" || Array.isArray(p)) return [];
      const at = Number(p.at);
      const v = typeof p.value === "string" ? Number(p.value) : null;
      return Number.isFinite(at) ? [[at, v !== null && Number.isFinite(v) ? v : null] as [number, number | null]] : [];
    }));
  }
  return out;
}

/** A number on an axis, short. */
const tick = (n: number) => new Intl.NumberFormat(undefined, { notation: "compact", maximumFractionDigits: 1 }).format(n);
/** A time on an axis, as this computer's clock shows it. */
const clock = (seconds: number) => new Date(seconds * 1000).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit", second: "2-digit" });

/** The value of `series` at `t`: the last point at or before it. */
function at(series: Points, t: number): number | null | undefined {
  let found: number | null | undefined;
  for (const [when, v] of series) { if (when > t) break; found = v; }
  return found;
}

/** One field's recent past, a line a record, held level between points (the node keeps a point when a value moves). */
function Graph({ field, unit, lines, from, now }: {
  field: string; unit: string; lines: { name: string; color: string; points: Points }[]; from: number; now: number;
}) {
  const box = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  const [hover, setHover] = useState<number | null>(null);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const seen = new ResizeObserver(([e]) => setWidth(e.contentRect.width));
    seen.observe(el);
    return () => seen.disconnect();
  }, []);
  const height = 120;
  const span = Math.max(now - from, 1);
  const all = lines.flatMap((l) => l.points.flatMap(([, v]) => (v === null ? [] : [v])));
  let low = Math.min(0, ...all);
  let high = Math.max(0, ...all);
  if (high === low) high = low + 1;
  high += (high - low) * 0.08;
  const x = (t: number) => ((Math.max(t, from) - from) / span) * width;
  const y = (v: number) => height - 4 - ((v - low) / (high - low)) * (height - 8);
  const path = (s: Points) => {
    let d = "";
    let open = false;
    s.forEach(([t, v], i) => {
      const end = i + 1 < s.length ? s[i + 1][0] : now;
      if (v === null) { open = false; return; }
      d += open ? `V${y(v)}` : `M${x(t)},${y(v)}`;
      d += `H${x(end)}`;
      open = true;
    });
    return d;
  };
  const move = (e: MouseEvent<HTMLDivElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    setHover(Math.min(now, Math.max(from, from + ((e.clientX - r.left) / Math.max(width, 1)) * span)));
  };
  return (
    <div className="graph-field">
      <div className="axis"><span>{tick(high)}</span><span>{tick(low)}</span></div>
      <div ref={box} className="plot" onMouseMove={move} onMouseLeave={() => setHover(null)}>
        {width > 0 && (
          <svg width={width} height={height} role="img" aria-label={`${field} over the node's window`}>
            {[0.25, 0.5, 0.75].map((f) => <line key={f} className="grid" x1={0} x2={width} y1={4 + f * (height - 8)} y2={4 + f * (height - 8)} />)}
            {lines.map((l) => <path key={l.name} d={path(l.points)} stroke={l.color} />)}
            {hover !== null && <line className="cross" x1={x(hover)} x2={x(hover)} y1={0} y2={height} />}
            {hover !== null && lines.map((l) => {
              const v = at(l.points, hover);
              return v === null || v === undefined ? null : <circle key={l.name} cx={x(hover)} cy={y(v)} r={4} fill={l.color} />;
            })}
          </svg>
        )}
        {hover !== null && (
          <div className="tip" style={{ left: Math.min(x(hover) + 12, Math.max(width - 200, 0)) }}>
            <span className="when">{clock(hover)}</span>
            {lines.map((l) => (
              <span key={l.name} className="row">
                <i style={{ background: l.color }} />
                {lines.length > 1 && <span className="who">{l.name}</span>}
                <span className="v">{amount(at(l.points, hover) ?? undefined, unit)}</span>
              </span>
            ))}
          </div>
        )}
      </div>
      <div className="times"><span>{clock(from)}</span><span>now</span></div>
    </div>
  );
}

/** What one read of a type gave: its records, those with a measurement set first, the first of them's series, and
 *  when it was read. */
interface Read { records: RecordInfo[]; series: Map<string, Map<string, Points>>; now: number }

/** Opens a type's records on their own screen. */
type OpenRecords = (to: "records", open: { id: string; point: Target }) => void;

/** Why a type has nothing to draw: which measurements its records leave unset, and the way to those records. */
function Unset({ of, records, onOpen }: { of: Measured; records: number; onOpen: OpenRecords }) {
  if (records === 0) return <span className="empty">No records.</span>;
  return (
    <div className="empty unset">
      <span>
        {records === 1 ? "The one record has no" : `None of the ${plural(records, "record")} has a`} value for{" "}
        {of.fields.map((f, i) => <Fragment key={f.name}>{i > 0 && " or "}<span className="mono">{f.name}</span><FieldInfo type={of.type} field={f.name} /></Fragment>)}
      </span>
      <button type="button" className="btn small" onClick={() => onOpen("records", { id: of.type, point: of.point })}>View records</button>
    </div>
  );
}

/** One type: a graph a field from the node's series, a line a record, and the values now in a table. A field no
 *  record holds is left out; where that is every field, the card names them. */
function Type({ node, of, onOpen }: { node: string; of: Measured; onOpen: OpenRecords }) {
  const [read, failed] = useRead<Read>(
    async () => {
      const all = await listRecords(node, of.namespace, of.type);
      const holds = (r: RecordInfo) => of.fields.some((f) => value(r, f.name) !== undefined);
      const records = [...all.filter(holds), ...all.filter((r) => !holds(r))];
      const kept = await Promise.all(records.slice(0, LINES).map((r) => listSeries(node, of.namespace, of.type, r.id).then((v) => [r.id, points(v)] as const, () => [r.id, new Map<string, Points>()] as const)));
      return { records, series: new Map(kept), now: Date.now() / 1000 };
    },
    useChanged((t) => t === of.type, EVERY),
    `${node} ${of.type}`,
  );
  const records = read?.records ?? null;
  const fields = of.fields.filter((f) => records?.some((r) => value(r, f.name) !== undefined));
  // A record with nothing set, now or in the node's window, has no line to draw.
  const drawn = (records ?? []).slice(0, LINES).filter((r) => fields.some((f) =>
    value(r, f.name) !== undefined || read?.series.get(r.id)?.get(f.name)?.length));
  const name = (r: RecordInfo) => r.named ?? of.short;
  return (
    <Section className="pane measures-of" from={listRecords(node, of.namespace, of.type)}>
      <span className="lbl">{of.short}<TypeInfo type={of.type} /></span>
      {failed && <p className="error">{failed}</p>}
      {!failed && records === null && <span className="count">asking…</span>}
      {records && fields.length === 0 && <Unset of={of} records={records.length} onOpen={onOpen} />}
      {read && fields.length > 0 && (
        <>
          {read.records.length > 1 && (
            <div className="legend">
              {drawn.map((r, i) => <span key={r.id}><i style={{ background: COLORS[i] }} />{name(r)}</span>)}
              {read.records.length > drawn.length && <span className="count">{drawn.length} of {read.records.length} records drawn; the rest are in the table</span>}
            </div>
          )}
          <div className="fields">
            {fields.map((f) => {
              const lines = drawn.map((r, i) => ({ name: name(r), color: COLORS[i], points: read.series.get(r.id)?.get(f.name) ?? [] }));
              const from = Math.min(...lines.flatMap((l) => l.points.map(([t]) => t)), read.now);
              return (
                <div key={f.name} className="field">
                  <div className="title">
                    <span className="name">{f.name}<FieldInfo type={of.type} field={f.name} /></span>
                    {drawn.length === 1 && <span className="now">{amount(value(drawn[0], f.name), f.unit)}</span>}
                  </div>
                  {f.unit === "unix-seconds"
                    ? <span className="count">a time: not drawn</span>
                    : lines.some((l) => l.points.length > 0)
                      ? <Graph field={f.name} unit={f.unit} lines={lines} from={from} now={read.now} />
                      : <span className="count">The node keeps no points for this field.</span>}
                </div>
              );
            })}
          </div>
          {records!.length > 1 && (
            <div style={{ overflowX: "auto" }}>
              <table className="t measures">
                <thead>
                  <tr>
                    <th scope="col" />
                    {records!.map((r) => <th key={r.id} scope="col" className="id">{r.named ?? ""}</th>)}
                  </tr>
                </thead>
                <tbody>
                  {fields.map((f) => (
                    <tr key={f.name}>
                      <th scope="row">{f.name}</th>
                      {records!.map((r) => <td key={r.id} className="num">{amount(value(r, f.name), f.unit)}</td>)}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}
    </Section>
  );
}

/** Every type with measurements in a list by namespace; the one picked, as the node holds it now. */
export function Measurements({ node, onOpen }: { node: string; onOpen: OpenRecords }) {
  const [measures, failed] = useRead(
    () => Promise.all([listSchemas(node), listTypes(node)]).then(([schemas, held]) => measured(schemas, held)),
    useChanged((t) => t.endsWith(".schema"), EVERY),
    node,
  );
  const [picked, setPicked] = useState<string | null>(null);
  const byNamespace = [...(measures ?? []).reduce((by, m) => by.set(m.namespace, [...(by.get(m.namespace) ?? []), m]), new Map<string, Measured[]>())]
    .sort(([a], [b]) => a.localeCompare(b));
  const open = measures?.find((m) => m.type === picked) ?? byNamespace[0]?.[1][0];

  return (
    <>
      <div className="screen-head">
        <h1>Measurements</h1>
      </div>
      {failed && <p className="error">{failed}</p>}
      {!failed && measures === null && <span className="count">asking…</span>}
      {measures?.length === 0 && <span className="empty">No schema on this node marks a number a measurement.</span>}
      {byNamespace.length > 0 && (
        <div className="panes">
          <Section as="nav" className="list pane" label="Types" style={{ width: 260 }} from={listTypes(node)}>
            {byNamespace.map(([namespace, inside]) => (
              <div key={namespace} style={{ display: "contents" }}>
                <span className="ns">{namespace}<TypeInfo type={namespace} /></span>
                {inside.map((m) => (
                  <button key={m.type} className={m.type === open?.type ? "on" : undefined} onClick={() => setPicked(m.type)} title={m.type}>
                    <span className="name">{m.short.slice(namespace.length + 1)}</span>
                  </button>
                ))}
              </div>
            ))}
          </Section>
          {open && <Type key={open.type} node={node} of={open} onOpen={onOpen} />}
        </div>
      )}
    </>
  );
}
