// SPDX-License-Identifier: MPL-2.0

import { useEffect, useMemo, useRef, useState } from "react";
import { approveRevert, cancelRevert, records as listRecords, revert, text as readText, type RecordInfo } from "../api";
import { Chip } from "../Chip";
import { ago, local, named, value } from "../fields";
import { FieldInfo, TypeInfo } from "../Info";
import { useChanged } from "../Changes";
import { useOpen, type Open } from "../open";
import { Section } from "../Section";

export const HISTORY = "history";
export const CHANGE = "history.Change.v1.state";
const TREE = "history.Tree.v1.state";
const BLOB = "history.Blob.v1.state";

/** One change, from its record's own fields. */
export interface Change {
  number: number;
  time: number;
  requester: string;
  intent?: string;
  tree?: string;
  /** Present on a known-good mark: the node's state then. */
  observed?: string;
  /** Each document it touched, with what happened to it. */
  touched: { what: string; address: string }[];
}

export function change(record: RecordInfo): Change {
  return {
    number: Number(record.id),
    time: Number(value(record, "time") ?? 0),
    requester: value(record, "requester") ?? "",
    intent: value(record, "intent"),
    tree: value(record, "tree"),
    observed: value(record, "observed"),
    touched: record.fields
      .filter(([n]) => n === "added" || n === "removed" || n === "changed")
      .map(([what, address]) => ({ what, address })),
  };
}

/** A known-good mark: taken by the history itself, holding what the node observed. */
export const marks = (c: Change) => c.requester === HISTORY && c.observed !== undefined;

/** The spec of `address` in the config after a change, read from its tree. */
async function documentIn(node: string, tree: string | undefined, address: string): Promise<string | null> {
  if (!tree) return null;
  const lines = await readText(node, HISTORY, TREE, tree);
  const blob = lines?.split("\n").find((line) => line.startsWith(`${address}=`))?.slice(address.length + 1);
  return blob ? readText(node, HISTORY, BLOB, blob) : null;
}

/** A document before and after, side by side; a line found on only one side is marked. */
function Compare({ before, after }: { before: string | null; after: string | null }) {
  const was = new Set((before ?? "").split("\n"));
  const is = new Set((after ?? "").split("\n"));
  const side = (label: string, text: string | null, other: Set<string>, tone: string) => (
    <div style={{ flex: 1, minWidth: 0 }}>
      <span className="lbl">{label}</span>
      {text === null
        ? <p className="count">none</p>
        : <pre className="doc">{text.split("\n").map((line, i) => (
          <span key={i} className={other.has(line) ? undefined : tone}>{line}{"\n"}</span>
        ))}</pre>}
    </div>
  );
  return (
    <div style={{ display: "flex", gap: 14 }}>
      {side("Before", before, is, "gone")}
      {side("After", after, was, "new")}
    </div>
  );
}

/** What changed on the node: its history, newest first, with who asked. */
export function History({ node, open }: { node: string; open?: Open }) {
  const [changes, setChanges] = useState<Change[] | null>(null);
  const [picked, setPicked] = useState<Change | null>(null);
  const [document, setDocument] = useState<string | null>(null);
  const [shown, setShown] = useState<{ before: string | null; after: string | null } | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [going, setGoing] = useState<{ to: number; plan?: string; handle?: string; done?: string; failed?: string; applying?: boolean } | null>(null);
  const pending = useRef<{ to: number; handle?: string } | null>(null);
  const [read, setRead] = useState(0);
  // Live: a new change joins the list; what's picked stays picked.
  const changed = useChanged((t) => t === CHANGE);
  const readBefore = useRef(-1);

  useEffect(() => {
    listRecords(node, HISTORY, CHANGE)
      .then((found) => {
        const all = found.map(change).filter((c) => !Number.isNaN(c.number)).sort((a, b) => b.number - a.number);
        // After this screen's own revert, the newest change is the one to see.
        const newest = readBefore.current !== read;
        readBefore.current = read;
        setChanges(all);
        setPicked((p) => (!newest && p && all.some((c) => c.number === p.number) ? p : all[0] ?? null));
      })
      .catch((err) => setFailed(String(err)));
  }, [node, read, changed]);

  useOpen(open, ({ id }) => {
    const found = changes?.find((c) => String(c.number) === id);
    if (found) setPicked(found);
    return found !== undefined;
  });

  const close = () => {
    const current = pending.current;
    pending.current = null;
    if (current?.handle) void cancelRevert(node, current.to, current.handle).catch(() => {});
  };
  useEffect(() => {
    setGoing(null);
    return close;
  }, [node, picked]);

  const plan = (to: number) => {
    close();
    const request: { to: number; handle?: string } = { to };
    pending.current = request;
    setGoing({ to });
    revert(node, to)
      .then(({ text, handle }) => {
        // A late reply belongs to the preview that asked, even if the person chose the same change again.
        if (pending.current !== request) {
          if (handle) void cancelRevert(node, to, handle).catch(() => {});
          return;
        }
        request.handle = handle ?? undefined;
        setGoing({ to, plan: text, handle: request.handle });
      })
      .catch((err) => { if (pending.current === request) setGoing({ to, failed: String(err) }); });
  };

  const goBack = () => {
    const request = pending.current;
    if (!request?.handle || going?.handle !== request.handle) return;
    const { to, handle } = request;
    request.handle = undefined;
    setGoing({ to, plan: going.plan, applying: true });
    approveRevert(node, to, handle)
      .then((done) => {
        if (pending.current === request) setGoing({ to, done });
        setRead((n) => n + 1);
      })
      .catch((err) => { if (pending.current === request) setGoing({ to, failed: String(err) }); });
  };

  // The change kept just before the one picked: what "before" means.
  const previous = useMemo(
    () => (picked && changes ? changes.find((c) => c.number < picked.number) : undefined),
    [picked, changes],
  );

  useEffect(() => {
    setDocument(picked?.touched[0]?.address ?? null);
  }, [picked]);

  useEffect(() => {
    setShown(null);
    if (!picked || !document) return;
    Promise.all([documentIn(node, previous?.tree, document), documentIn(node, picked.tree, document)])
      .then(([before, after]) => setShown({ before, after }))
      .catch((err) => setFailed(String(err)));
  }, [node, picked, previous, document]);

  const mark = changes?.find(marks);

  return (
    <>
      <div className="screen-head">
        <h1>History</h1>
      </div>
      {failed && <p className="error">{failed}</p>}
      {mark && (
        <p className="count">
          Newest known-good mark: <span className="mono">#{mark.number}</span>, {ago(mark.time)}.
        </p>
      )}
      <div className="panes">
        <Section as="nav" className="list pane" label="Changes" style={{ width: 380 }} from={listRecords(node, HISTORY, CHANGE)}>
          {changes === null && !failed && <span className="count">asking…</span>}
          {changes?.length === 0 && <span className="empty">The node has no history yet.</span>}
          {changes?.map((c) => (
            <button key={c.number} className={c === picked ? "on" : undefined} onClick={() => setPicked(c)}
              title={c.touched.map((t) => `${t.what} ${t.address}`).join("\n") || undefined}>
              <span className="name">
                #{c.number} {marks(c) ? "known good" : c.touched.map((t) => named(t.address)).join(", ") || c.intent || "—"}
              </span>
              <span className="count" style={{ whiteSpace: "nowrap" }}>{ago(c.time)}</span>
            </button>
          ))}
        </Section>
        {picked && (
          <Section as="article" className="pane" style={{ flex: 1, minWidth: 0, padding: "18px 20px", display: "flex", flexDirection: "column", gap: 14 }} from={[readText(node, HISTORY, CHANGE, String(picked.number)), revert(node, picked.number)]}>
            <header style={{ display: "flex", flexWrap: "wrap", gap: 10, alignItems: "baseline" }}>
              <h2 className="mono">#{picked.number}<TypeInfo type={CHANGE} /></h2>
              <span className="count">{local(picked.time)}</span>
              {marks(picked) && <Chip met>known good</Chip>}
            </header>
            <table className="t">
              <tbody>
                <tr><td style={{ width: "24%" }}>requester<FieldInfo type={CHANGE} field="requester" /></td><td>{picked.requester || "—"}</td></tr>
                {picked.intent && <tr><td>intent<FieldInfo type={CHANGE} field="intent" /></td><td>{picked.intent}</td></tr>}
                {picked.tree && <tr><td>tree<FieldInfo type={CHANGE} field="tree" /></td><td>{picked.tree}</td></tr>}
              </tbody>
            </table>
            {picked.touched.length > 0 && (
              <>
                <span className="lbl">Documents</span>
                <div className="chips" role="group" aria-label="Which document">
                  {picked.touched.map((t) => (
                    <button key={t.address} className={`chip pick${t.address === document ? " on" : ""}`}
                      aria-pressed={t.address === document} onClick={() => setDocument(t.address)}>
                      {t.what} · {named(t.address)}
                    </button>
                  ))}
                </div>
                {shown === null ? <span className="count">asking…</span> : <Compare {...shown} />}
              </>
            )}
            <div style={{ display: "flex", alignItems: "center", gap: 12, flexWrap: "wrap" }}>
              {/* Undo: the config as it was just before this change, the change kept before it. */}
              {picked.touched.length > 0 && previous && (
                <button className="btn" onClick={() => plan(previous.number)} disabled={going?.applying || going?.to === previous.number && !going.done && !going.failed}>
                  Undo #{picked.number}
                </button>
              )}
              <button className="btn" onClick={() => plan(picked.number)} disabled={going?.applying || going?.to === picked.number && !going.done && !going.failed}>
                Revert to #{picked.number}
              </button>
              
            </div>
            {going && (going.to === picked.number || going.to === previous?.number) && (
              <div className="card notice">
                {going.plan === undefined && !going.done && !going.failed && <p className="count">reading what would change…</p>}
                {going.plan !== undefined && !going.done && (
                  <>
                    <pre className="doc" style={{ margin: 0 }}>{going.plan}</pre>
                    <div style={{ display: "flex", gap: 10 }}>
                      {(going.handle || going.applying) && (
                        <button className="btn primary" onClick={goBack} disabled={going.applying}>
                          {going.applying ? "Applying…" : "Sign and apply"}
                        </button>
                      )}
                      <button className="btn" onClick={() => { close(); setGoing(null); }} disabled={going.applying}>
                        {going.handle ? "Cancel" : "Close"}
                      </button>
                    </div>
                  </>
                )}
                {going.done && <p><Chip met>applied</Chip> {going.done}</p>}
                {going.failed && <p className="error">{going.failed}</p>}
              </div>
            )}
          </Section>
        )}
      </div>
    </>
  );
}
