// SPDX-License-Identifier: MPL-2.0

import { useEffect, useState } from "react";
import { records as listRecords, verify, type Check, type RecordInfo } from "../api";
import type { Verified } from "../App";
import { Chip } from "../Chip";
import { FieldInfo, SaidInfo, TypeInfo } from "../Info";
import { useChanged } from "../Changes";
import { Section } from "../Section";

/** What the node itself publishes about how it booted and what it keeps. */
const PUBLISHED = [
  { namespace: "boot", type: "boot.Slot.v1.state", label: "Boot slots" },
  { namespace: "history", type: "history.Anchor.v1.state", label: "History anchor" },
  { namespace: "trust", type: "trust.Recovery.v1.state", label: "Recovery" },
];

function Mark({ check }: { check: Check }) {
  if (check.holds === null) return <span className="chip">not judged</span>;
  return <Chip met={check.holds}>{check.holds ? "holds" : "fails"}</Chip>;
}

/** Records of one type, each as a small table of its fields. */
function Published({ node, namespace, type, label }: { node: string; namespace: string; type: string; label: string }) {
  const [records, setRecords] = useState<RecordInfo[] | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const changed = useChanged((t) => t === type);
  useEffect(() => {
    listRecords(node, namespace, type).then(setRecords).catch((err) => setFailed(String(err)));
  }, [node, namespace, type, changed]);
  return (
    <Section style={{ padding: "16px 20px", display: "flex", flexDirection: "column", gap: 10, minWidth: 0 }} from={listRecords(node, namespace, type)}>
      <span className="lbl">{label}<TypeInfo type={type} /></span>
      {failed && <span className="error">{failed}</span>}
      {!failed && records === null && <span className="count">asking…</span>}
      {records?.length === 0 && <span className="count">none published</span>}
      {records?.map((r) => (
        <table key={r.id} className="t">
          <thead><tr><th scope="col" colSpan={2} className="mono">{r.id}</th></tr></thead>
          <tbody>
            {r.fields.filter(([n]) => n !== "source").map(([n, v], i) => <tr key={i}><td style={{ width: "34%" }}>{n}<FieldInfo type={type} field={n} /></td><td>{v}</td></tr>)}
          </tbody>
        </table>
      ))}
    </Section>
  );
}

/** Whether to trust what the node says it runs: its quote, checked on this computer, and what it publishes. */
export function Trust({ node, verified, onVerify }: { node: string; verified: Verified; onVerify: () => void }) {
  const { checks, failure, asking } = verified;
  const ask = onVerify;
  const trusted = checks !== null && checks.length > 0 && failure === null && checks.every((c) => c.holds !== false);

  return (
    <>
      <div className="screen-head" style={{ display: "flex", alignItems: "flex-end", gap: 16 }}>
        <div>
          <h1>Attestation</h1>
        </div>
        <button className="btn" style={{ marginLeft: "auto" }} onClick={ask} disabled={asking}>
          {asking ? "Verifying…" : "Verify again"}
        </button>
      </div>
      <Section style={{ padding: "18px 20px", display: "flex", flexDirection: "column", gap: 12 }} from={verify(node)}>
        <div style={{ display: "flex", alignItems: "baseline", gap: 12 }}>
          <h2>Attestation</h2>
          {checks !== null && !asking && <Chip met={trusted}>{trusted ? "trusted" : "not trusted"}</Chip>}
        </div>
        {checks === null && asking && <span className="count">asking the node to attest…</span>}
        {checks !== null && checks.length > 0 && (
          <table className="t">
            <thead><tr><th scope="col" style={{ width: "22%" }}>Check</th><th scope="col" style={{ width: 120 }}>Result</th><th scope="col">What was found</th></tr></thead>
            <tbody>
              {checks.map((c) => <tr key={c.what}><td className="name">{c.what}<SaidInfo what={c.what} said={c.description} /></td><td><Mark check={c} /></td><td>{c.detail}</td></tr>)}
            </tbody>
          </table>
        )}
        {failure && <p className="error" style={{ margin: 0 }}>{failure}</p>}
      </Section>
      <div className="grid">
        {PUBLISHED.map((p) => <Published key={p.type} node={node} {...p} />)}
      </div>
    </>
  );
}
