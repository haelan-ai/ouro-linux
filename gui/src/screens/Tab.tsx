// SPDX-License-Identifier: MPL-2.0

import { useEffect, useState } from "react";
import {
  records as listRecords, shown as listShown, text as readText,
  type Described, type Field as FieldShape, type Lined, type Shown, type Target,
} from "../api";
import { useChanged } from "../Changes";
import { heading, named, recordAddress, several, typeParts, words } from "../fields";
import { FieldInfo, TypeInfo, useSchemas } from "../Info";
import { useOpen, type Open } from "../open";
import { useRead } from "../read";
import { Section } from "../Section";
import { Field, Standing, yes } from "../Shown";
import { called, useTabs, type Tab } from "../tabs";

/** A tab the node's schemas ask for: its documents, what the node reports on each, and the other state on it.
 *  What it shows and what it is called come from the schemas alone. */
export function TabScreen({ node, name, open }: { node: string; name: string; open?: Open }) {
  const { failed } = useSchemas();
  const tabs = useTabs();
  const tab = tabs?.find((t) => t.name === name);
  return (
    <>
      <div className="screen-head">
        <h1>{name}</h1>
      </div>
      {tab ? <Documents key={[...tab.kinds, ...tab.reports].map((t) => t.type).join()} node={node} tab={tab} open={open} />
        : tabs ? <span className="empty">No kind on this node asks for this tab.</span>
        : failed ? <p className="error">{failed}</p>
        : <span className="count">asking…</span>}
    </>
  );
}

function Documents({ node, tab, open }: { node: string; tab: Tab; open?: Open }) {
  const types = [...tab.kinds, ...tab.reports].map((t) => t.type);
  const [held, failed] = useRead(async () => {
    const [documents, reports] = await Promise.all([
      Promise.all(tab.kinds.map((k) => listRecords(node, k.namespace, k.type))),
      Promise.all(tab.reports.map((r) => listShown(node, r.namespace, r.type))),
    ]);
    return { documents: documents.flat().map((d) => d.point), reports };
  }, useChanged((t) => types.includes(t)), node);
  const [picked, setPicked] = useState<string | null>(null);

  // A report can outlive its document: it is listed under the address it names.
  const listed = held && [...new Map(
    [...held.documents, ...held.reports.flat().map((r) => r.source)].map((of) => [of.address, of]),
  ).values()].sort((a, b) => a.address.localeCompare(b.address));
  const reported = (of: Target) => (held?.reports ?? []).map((rows) => rows.filter((r) => r.source.address === of.address));
  const kindOf = (of: Target) => tab.kinds.find((k) => k.type === of.type_name);

  const first = listed?.[0]?.address;
  useEffect(() => { if (first) setPicked((kept) => kept ?? first); }, [first]);
  useOpen(open, ({ id }) => {
    const found = listed?.some((of) => of.address === id) ?? false;
    if (found) setPicked(id);
    return found;
  });
  const of = listed?.find((one) => one.address === picked);
  const reports = tab.reports.map((r) => listShown(node, r.namespace, r.type));

  return (
    <>
      {failed && <p className="error">{failed}</p>}
      {tab.beside.map((type) => <Beside key={type.type} node={node} type={type} />)}
      <div className="panes">
        <Section as="nav" className="list pane" label={tab.name} style={{ width: 320 }}
          from={reports.length ? reports : tab.kinds.map((k) => listRecords(node, k.namespace, k.type))}>
          {listed === null && !failed && <span className="count">asking…</span>}
          {listed?.length === 0 && <span className="empty">No {tab.kinds.map((k) => several(called(k))).join(" or ")} are set.</span>}
          {listed?.map((one) => {
            const count = reported(one).flat().length;
            return (
              <button key={one.address} className={one.address === picked ? "on" : undefined} onClick={() => setPicked(one.address)}
                title={one.address}>
                <span className="name">{named(one.address)}</span>
                {(count > 0 || kindOf(one)?.observed_by) && <span className="count">{count}</span>}
              </button>
            );
          })}
        </Section>
        {of && (
          <Section as="article" className="pane" style={{ flex: 1, minWidth: 0, padding: "18px 20px", display: "flex", flexDirection: "column", gap: 14 }}
            from={of.type_name && of.id ? readText(node, of.namespace, of.type_name, of.id) : reports}>
            <h2 className="mono" style={{ fontSize: 15, fontWeight: 500, overflowWrap: "anywhere" }}>{of.address}<TypeInfo type={of.type_name ?? undefined} /></h2>
            {reported(of).map((rows, i) => {
              const type = tab.reports[i];
              return (rows.length > 0 || kindOf(of)?.observed_by === type.type) && <Reports key={type.type} type={type} rows={rows} />;
            })}
            <span className="lbl">Its configuration</span>
            {held?.documents.some((d) => d.address === of.address)
              ? <Text key={of.address} node={node} of={of} />
              : <span className="count">No document holds it now.</span>}
          </Section>
        )}
      </div>
    </>
  );
}

/** A document as the node holds it now. */
function Text({ node, of }: { node: string; of: Target }) {
  const [text, failed] = useRead(() => readText(node, of.namespace, of.type_name!, of.id!), useChanged((t) => t === of.type_name), node);
  if (failed) return <p className="error">{failed}</p>;
  return text === null ? <span className="count">asking…</span> : <pre className="doc">{text}</pre>;
}

/** What one type reports on a document: a row for each record, a column for each field its schema shows. */
export function Reports({ type, rows }: { type: Described; rows: Lined[] }) {
  const one = called(type);
  const fields = type.fields.filter((f) => f.shown);
  // Not every field is a column. The one the type is labeled by names the record; a yes or no with words for its
  // yes is said after the name; and one whose every value is bad says what is wrong.
  const name = fields.find((f) => f.name === type.label);
  const said = fields.filter((f) => f.label && f.shape === "bool" && !f.good && !f.bad);
  const wrong = fields.filter((f) => f.bad === "*");
  const columns = fields.filter((f) => f !== name && !said.includes(f) && !wrong.includes(f));
  const at = (row: Lined, field: FieldShape) => row.shown.find((s) => s.field === field.name);
  const wrongs = (row: Lined, list: boolean) =>
    wrong.filter((f) => (f.shape === "list") === list).flatMap((f) => at(row, f)?.items ?? []);
  const marks = (row: Lined) => wrongs(row, true).map((w, i) => <span key={i} className="chip unmet" style={{ marginLeft: 6 }}>{w}</span>);
  return (
    <>
      <span className="lbl">{heading(several(one))}</span>
      {rows.length === 0
        ? <span className="count">No {several(one)} yet.</span>
        : (
          <table className="t">
            <thead>
              <tr>
                <th scope="col">{heading(one)}<FieldInfo type={type.type} field={one} /></th>
                {columns.map((f) => (
                  <th key={f.name} scope="col">{heading(f.label || words(f.name))}<FieldInfo type={type.type} field={f.name} /></th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => (
                <tr key={row.id} title={wrongs(row, false).join("\n") || undefined}>
                  <td>
                    {name ? at(row, name)?.value ?? "—" : row.id}
                    {said.filter((f) => yes(at(row, f))).map((f) => <span key={f.name} className="count"> · {f.label}</span>)}
                    {columns.length === 0 && marks(row)}
                  </td>
                  {columns.map((f, i) => (
                    <td key={f.name}>
                      {f.good || f.bad ? <Standing field={f} shown={at(row, f)} /> : at(row, f)?.value ?? "—"}
                      {i === columns.length - 1 && marks(row)}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        )}
      {rows.flatMap((row) => wrongs(row, false).map((why, i) => <p key={`${row.id} ${i}`} className="error">{why}</p>))}
    </>
  );
}

/** A type on the tab that reports on no one document, a card for each of its records. */
function Beside({ node, type }: { node: string; type: Described }) {
  const from = listShown(node, type.namespace, type.type);
  const [records, failed] = useRead(() => from, useChanged((t) => t === type.type), node);
  return (records?.length ? records : [null]).map((record) => {
    const name = record ? named(recordAddress(type.type, record.id)) : typeParts(type.type).kind;
    return (
      <Section key={record?.id ?? ""} style={{ padding: "16px 20px", display: "flex", flexDirection: "column", gap: 10 }} from={from}>
        <div style={{ display: "flex", alignItems: "baseline", gap: 12 }}>
          <h2>{name}<TypeInfo type={type.type} /></h2>
          {record?.shown.filter((s) => !s.toward).map((s) => <Field key={s.field} shown={s} />)}
        </div>
        {failed && <p className="error">{failed}</p>}
        {!failed && records === null && <span className="count">asking…</span>}
        {records?.length === 0 && <span className="count">The node publishes no {called(type)}.</span>}
        {record?.shown.filter((s) => s.toward).map((s) => <Meter key={s.field} name={name} shown={s} />)}
      </Section>
    );
  });
}

/** A field that counts up toward a total, as a bar and in words: `4 of 5 left`. */
function Meter({ name, shown }: { name: string; shown: Shown }) {
  const { value, count, total } = shown.toward!;
  return (
    <>
      <div className="meter" role="meter" aria-valuemin={0} aria-valuemax={total} aria-valuenow={count} aria-label={name}>
        <span style={{ width: `${total ? Math.min(100, (100 * count) / total) : 0}%` }} />
      </div>
      <span className="count mono">{shown.value} of {value} {shown.called}</span>
    </>
  );
}
