// SPDX-License-Identifier: MPL-2.0

import { useRef } from "react";
import { conditions as listConditions, lines as listLines, records as listRecords, shown as listShown, type Described, type Lined, type Lines, type RecordInfo } from "../api";
import { EVERY, useRead } from "../read";
import { useChanged } from "../Changes";
import { ago, named, plural, typeParts, value, words } from "../fields";
import { TypeInfo } from "../Info";
import type { Open } from "../open";
import { Section } from "../Section";
import { Field, Standing } from "../Shown";
import { useReports } from "../reports";
import { called, useTabs } from "../tabs";
import { Assessments } from "./Assessments";
import { Conditions } from "./Conditions";
import { own } from "./Records";
import { CHANGE, HISTORY, change, marks } from "./History";
import { OPERATOR, INVESTIGATIONS, about, waiting } from "./Operator";

/** How many of the latest changes and investigations are shown. */
const LATEST = 5;

/** The screens the overview opens. */
export type Opens = "history" | "agents" | "records" | "config" | `tab:${string}`;

/** The node at a glance: its conditions, the lines its systems ask for, and what changed, ran and reacted last. */
export function Overview({ node, name, onOpen }: { node: string; name: string; onOpen: (screen: Opens, open?: Omit<Open, "at">) => void }) {
  // The page's types are the ones the node marks, so they are known once read.
  const marked = useRef<Set<string>>(new Set());

  const [conditions, conditionsFailed] = useRead(() => listConditions(node), useChanged((t) => t === "condition"), node);
  const [page, pageFailed] = useRead(
    () => listLines(node).then((all) => { marked.current = new Set(all.map((l) => l.type)); return all; }),
    useChanged((t) => marked.current.has(t) || t.endsWith(".schema"), EVERY),
    node,
  );
  const [changes, changesFailed] = useRead(() => listRecords(node, HISTORY, CHANGE), useChanged((t) => t === CHANGE), node);
  const { investigations: kept, assessments } = useReports();
  const investigations = kept?.rows;
  const investigationType = INVESTIGATIONS[0];
  const tabs = useTabs();

  const allChanges = (changes ?? []).map(change).filter((c) => !marks(c)).sort((a, b) => b.number - a.number);
  const latestChanges = allChanges.slice(0, LATEST);
  const time = (r: RecordInfo) => Number(value(r, "time") ?? 0);
  const latestInvestigations = [...(investigations ?? [])].sort((a, b) => time(b) - time(a)).slice(0, LATEST);

  return (
    <>
      <div className="screen-head">
        <h1 className="mono">{name}</h1>
      </div>
      <div className="overview">
        <Assessments node={node} onOpen={(target) => onOpen("agents", target)} onRecord={(target) => onOpen("records", target)} />
        <Section className="page wide" from={listConditions(node)}>
          <span className="lbl">Conditions</span>
          {conditionsFailed && <p className="error">{conditionsFailed}</p>}
          {!conditionsFailed && conditions === null && <span className="count">asking…</span>}
          {conditions && <Conditions node={node} conditions={conditions} onRecord={(type, id) => onOpen("records", id ? { id, of: type } : { id: own(type) })}
            onInspect={(point) => onOpen("records", { id: point.address, point })}
            onConfig={(namespace, type) => onOpen("config", { id: namespace, of: type })}
            changes={allChanges} onChange={(n) => onOpen("history", { id: String(n) })}
            onAgent={(agent, investigation, ticket, published) => onOpen("agents", { id: investigation ?? "", of: agent, ticket, published })} />}
        </Section>

        <Section className="page wide" from={listLines(node)}>
          {pageFailed && <p className="error">{pageFailed}</p>}
          {!pageFailed && page === null && <span className="count">asking…</span>}
          {page?.length === 0 && <span className="empty">No type on this node marks a line for its page.</span>}
          {page && page.length > 0 && (
            <table className="t lines">
              <tbody>
                {page.flatMap((l: Lines) => l.records.map((r, at) => (
                  <tr key={`${l.type}/${r.id}`} className={at === 0 ? "first" : undefined}>
                    <th scope="row">{at === 0 && <>{l.label}<TypeInfo type={l.type} /></>}</th>
                    <td className="id">{r.id}</td>
                    <td>
                      <div className="chips">
                        {r.shown.map((s) => <Field key={s.field} shown={s} />)}
                        {r.progress && <span className="count">{r.progress}</span>}
                      </div>
                    </td>
                  </tr>
                )))}
              </tbody>
            </table>
          )}
        </Section>


        <Section className="page" from={listRecords(node, HISTORY, CHANGE)}>
          <span className="lbl">Changes<TypeInfo type={CHANGE} /></span>
          {changesFailed && <p className="error">{changesFailed}</p>}
          {changes?.length === 0 && <span className="count">No change yet.</span>}
          <div className="list">
            {latestChanges.map((c) => (
              <button key={c.number} onClick={() => onOpen("history", { id: String(c.number) })}>
                <span className="name">{c.number} · {c.touched.map((t) => named(t.address)).join(", ") || c.intent || c.requester}</span>
                <span className="count">{c.requester} · {ago(c.time)}</span>
              </button>
            ))}
          </div>
        </Section>

        <Section className="page" from={listRecords(node, OPERATOR, investigationType)}>
          <span className="lbl">Investigations<TypeInfo type={investigationType} /></span>
          {kept?.error && <p className="error">{kept.error}</p>}
          {!kept?.error && investigations?.length === 0 && <span className="count">No investigation yet.</span>}
          <div className="list">
            {latestInvestigations.map((r) => (
              <button key={r.id} onClick={() => onOpen("agents", { id: r.id, of: value(r, "agent") })}>
                <span className="name">{value(r, "agent") ?? "—"} · {about(r)}</span>
                {waiting(r, assessments?.rows)
                  ? <span className="chip wait">{value(r, "outcome")}</span>
                  : <span className="count">{ago(time(r))}</span>}
              </button>
            ))}
          </div>
        </Section>

        {tabs?.flatMap((tab) => tab.reports.map((type) => (
          <Reported key={type.type} node={node} tab={tab.name} type={type} onOpen={(open) => onOpen(`tab:${tab.name}`, open)} />
        )))}
      </div>
    </>
  );
}

/** What the node reports on a tab's documents: each that isn't good, then how many are. */
function Reported({ node, tab, type, onOpen }: { node: string; tab: string; type: Described; onOpen: (open?: Omit<Open, "at">) => void }) {
  const from = listShown(node, type.namespace, type.type);
  const [reports, failed] = useRead(() => from, useChanged((t) => t === type.type), node);
  // The first field with a good value says how a record stands.
  const field = type.fields.find((f) => f.shown && f.good);
  const standing = (r: Lined) => r.shown.find((s) => s.field === field?.name);
  const good = (reports ?? []).filter((r) => !field || standing(r)?.judged);
  return (
    <Section className="page" from={from}>
      <span className="lbl">{tab}<TypeInfo type={type.type} /></span>
      {failed && <p className="error">{failed}</p>}
      {reports?.length === 0 && <span className="count">No {words(typeParts(type.type).kind)} yet.</span>}
      <div className="list">
        {reports?.filter((r) => !good.includes(r)).map((r) => (
          <button key={r.id} onClick={() => onOpen({ id: r.source.address })}>
            <span className="name">{r.source.id ?? r.id}</span>
            {field && <Standing field={field} shown={standing(r)} />}
          </button>
        ))}
        {[...new Set(good.map((r) => standing(r)?.value))].map((value) => {
          const alike = good.filter((r) => standing(r)?.value === value);
          return (
            <button key={value ?? ""} onClick={() => onOpen()}>
              <span className="name count">{plural(alike.length, called(type))}</span>
              {field && <Standing field={field} shown={standing(alike[0])} />}
            </button>
          );
        })}
      </div>
    </Section>
  );
}
