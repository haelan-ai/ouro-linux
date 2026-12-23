// SPDX-License-Identifier: MPL-2.0

import { useEffect, useMemo, useRef, useState } from "react";
import { apply, inForce, kinds as listKinds, pendingHistory, text as readText, types as listTypes, type Applied, type Kind } from "../api";
import { Chip } from "../Chip";
import { Editor } from "../Editor";
import { TypeInfo } from "../Info";
import { useOpen, type Open } from "../open";
import { useChanged } from "../Changes";
import { Cmd, Section } from "../Section";

/** A kind's own name within its namespace: `network.Link.v1.configuration` is `Link.v1.configuration`. */
const within = (kind: Kind) => kind.type.slice(kind.namespace.length + 1);

/** A new document of `kind`, every field its schema names left as an empty key, which leaves it unset. */
function starter(kind: Kind): string {
  const { namespace } = kind;
  const [name, version, facet] = within(kind).split(".");
  const api = [`  namespace: ${namespace}`, `  kind: ${name}`, `  version: ${version}`, ...(facet ? [`  facet: ${facet}`] : [])];
  return ["api:", ...api, "spec:", ...kind.fields.map((f) => `  ${f.name}:`)].join("\n") + "\n";
}

/** One kind: its name and how many fields it takes, and a way to start a
 *  document of it; open, its description and every field. */
function Schema({ kind, node, open, onToggle, onAdd }: { kind: Kind; node: string; open: boolean; onToggle: () => void; onAdd: () => void }) {
  return (
    <section className={`kind${open ? " open" : ""}`}>
      <div className="head">
        <button className="toggle" onClick={onToggle} aria-expanded={open}>
          <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={open ? "M2 3.5 5 6.5 8 3.5" : "M3.5 2 6.5 5 3.5 8"} /></svg>
          <h2 className="mono">{within(kind)}</h2>
          <span className="count">{kind.fields.length} {kind.fields.length === 1 ? "field" : "fields"}</span>
        </button>
        <button className="btn small icon" onClick={onAdd} data-coach={`add ${kind.type}`}
          aria-label={`Add a ${within(kind)} document`} title={`Add a ${within(kind)} document`}>
          <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" aria-hidden="true"><path d="M7 2v10M2 7h10" /></svg>
        </button>
      </div>
      {open && (
        <>
          {kind.description && <p className="count" style={{ margin: 0 }}>{kind.description}</p>}
          <table className="t">
            <tbody>
              {kind.fields.map((f) => (
                <tr key={f.name}>
                  <td style={{ width: "40%" }}>
                    {f.name}
                    {f.required && <div className="count" style={{ fontFamily: "var(--sans)", fontSize: 12 }}>required</div>}
                  </td>
                  <td>
                    {f.choices.length > 0 ? f.choices.join(" | ") : f.shape}
                    {f.description && <div className="count" style={{ fontFamily: "var(--sans)", fontSize: 12 }}>{f.description}</div>}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          <Cmd of={readText(node, kind.namespace, `${kind.type}.schema`, "default")} />
        </>
      )}
    </section>
  );
}

/** The two diagonal arrows: pointing out to fill the window, in to go back. */
function Expand({ out }: { out: boolean }) {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {out
        ? <><path d="M9.5 2.5h4v4M13.5 2.5 9 7" /><path d="M6.5 13.5h-4v-4M2.5 13.5 7 9" /></>
        : <><path d="M13 7H9V3M9 7l4.5-4.5" /><path d="M3 9h4v4M7 9l-4.5 4.5" /></>}
    </svg>
  );
}

/** One document of a namespace's config: its text, and what it is, as its
 *  own `kind:` and `name:` say. */
interface Document { text: string; label: string; address: string }

/** The documents of `text`, between its `---` lines; joined back with
 *  `join`, they give `text` again, byte for byte. */
function documents(text: string): Document[] {
  const parts: string[][] = [[]];
  for (const line of text.split("\n")) {
    if (line === "---") parts.push([]);
    else parts[parts.length - 1].push(line);
  }
  return parts.map((lines) => {
    const field = (key: string) => lines.find((l) => new RegExp(`^ {2}${key}:`).test(l))?.split(":").slice(1).join(":").trim();
    const [namespace, kind, version, facet, name] = [field("namespace"), field("kind"), field("version"), field("facet"), field("name")];
    // Its address as `ouro get` takes it: `network.Link.v1.configuration/eth4`, or the type alone for a kind without names.
    const type = [namespace, kind, version, facet].filter(Boolean).join(".");
    const address = namespace && kind && version ? `${type}${name ? `/${name}` : ""}` : namespace ?? "";
    return { text: lines.join("\n"), label: [kind, name].filter(Boolean).join(" ") || "document", address };
  });
}

/** The read of one document by its address: `network.Link.v1.configuration/eth4`, or a kind without names alone. */
const document = (node: string, namespace: string, address: string) => {
  const slash = address.indexOf("/");
  return slash < 0
    ? readText(node, namespace, address, "default")
    : readText(node, namespace, address.slice(0, slash), address.slice(slash + 1));
};

const join = (parts: Document[]) => parts.map((d) => d.text).join("\n---\n");

/** The node's config, a namespace at a time: edited here, signed, and applied through the intake. */
export function Config({ node, open }: { node: string; open?: Open }) {
  const [kinds, setKinds] = useState<Kind[] | null>(null);
  const [namespace, setNamespace] = useState<string | null>(null);
  const [base, setBase] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [applying, setApplying] = useState(false);
  const selection = useRef(0);
  const sending = useRef(false);
  const [result, setResult] = useState<Applied | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  // The editor over the whole window, for a long document; Esc puts it back.
  const [full, setFull] = useState(false);
  // One document of the namespace in the editor, or all of them.
  const [focus, setFocus] = useState<number | null>(null);
  useEffect(() => setFocus(null), [namespace]);
  // The kinds shown open beside the text: the one clicked, and the focused document's.
  const [opened, setOpened] = useState<Set<string>>(new Set());
  useEffect(() => setOpened(new Set()), [namespace]);
  const toggle = (type: string) => setOpened((now) => {
    const next = new Set(now);
    if (!next.delete(type)) next.add(type);
    return next;
  });

  useEffect(() => {
    if (!full) return;
    const away = (e: KeyboardEvent) => { if (e.key === "Escape") setFull(false); };
    window.addEventListener("keydown", away);
    return () => window.removeEventListener("keydown", away);
  }, [full]);

  // Live: the kinds move with their schemas; the counts and the text with their documents.
  const schemasChanged = useChanged((t) => t.endsWith(".schema"));
  const configChanged = useChanged((t) => (kinds ?? []).some((k) => k.type === t));
  const shownChanged = useChanged((t) => (kinds ?? []).some((k) => k.type === t && k.namespace === namespace));

  useEffect(() => {
    listKinds(node).then(setKinds).catch((err) => setFailed(String(err)));
  }, [node, schemasChanged]);

  const namespaces = useMemo(() => [...new Set((kinds ?? []).map((k) => k.namespace))].sort(), [kinds]);

  // How many documents each namespace holds: its kinds' records, read again
  // with each read of the config in force, so an apply shows at once.
  const [held, setHeld] = useState<Map<string, number>>(new Map());

  // Reads the namespace's config in force: what an edit starts from and is based on.
  const read = (which: string, applied: Applied | null = null) => {
    const selected = ++selection.current;
    setBase(null);
    setResult(applied);
    setFailed(null);
    inForce(node, which)
      .then((found) => { if (selection.current === selected) { setBase(found); setText(found); } })
      .catch((err) => { if (selection.current === selected) setFailed(String(err)); });
  };

  useEffect(() => {
    if (!kinds) return;
    const config = new Set(kinds.map((k) => k.type));
    listTypes(node)
      .then((found) => {
        const counts = new Map<string, number>();
        for (const t of found) if (config.has(t.type)) counts.set(t.namespace, (counts.get(t.namespace) ?? 0) + t.records);
        setHeld(counts);
      })
      .catch(() => setHeld(new Map()));
  }, [node, kinds, base, configChanged]);

  useEffect(() => {
    if (namespace) read(namespace);
  }, [node, namespace]);

  useEffect(() => {
    if (!namespace && namespaces.length > 0) setNamespace(namespaces[0]);
  }, [namespaces, namespace]);

  // Opened from elsewhere on a namespace, and maybe a kind shown open beside it, such as the practice mark's.
  useOpen(open, ({ id, of }) => {
    if (!namespaces.includes(id)) return false;
    setNamespace(id);
    if (of) setOpened(new Set([of]));
    return true;
  });

  const edited = base !== null && text !== base;
  const parts = useMemo(() => (text.trim() ? documents(text) : []), [text]);
  const focused = focus !== null && focus < parts.length ? focus : null;
  const shown = focused === null ? text : parts[focused].text;
  const edit = (now: string) => {
    if (focused === null) setText(now);
    else setText(join(parts.map((d, i) => (i === focused ? { ...d, text: now } : d))));
  };

  // The namespace changed on the node: unedited, the text follows it; edited,
  // the edit stays, and applying it is refused as based on what's gone.
  const [moved, setMoved] = useState<string | null>(null);
  useEffect(() => setMoved(null), [namespace, base]);
  useEffect(() => {
    if (!namespace || shownChanged === 0 || base === null) return;
    const selected = selection.current;
    inForce(node, namespace)
      .then((found) => {
        if (selection.current !== selected || found === base) return;
        if (edited) setMoved(found);
        else { setBase(found); setText(found); }
      })
      .catch(() => {});
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shownChanged]);

  const send = () => {
    if (!namespace || base === null || sending.current) return;
    sending.current = true;
    const selected = ++selection.current;
    setApplying(true);
    setResult(null);
    setFailed(null);
    apply(node, namespace, base, text)
      .then((applied) => {
        if (selection.current !== selected) return;
        if (applied.applied) read(namespace, applied);
        else setResult(applied);
      })
      .catch((err) => { if (selection.current === selected) setFailed(String(err)); })
      .finally(() => { sending.current = false; setApplying(false); });
  };

  const stale = result?.refusals.some(([, why]) => why.includes("older config"));

  return (
    <>
      <div className="screen-head">
        <h1>Configuration</h1>
      </div>
      {failed && <p className="error">{failed}</p>}
      <div className="panes">
        <Section as="nav" className="list pane" label="Namespaces" style={{ width: 200 }} from={listTypes(node)}>
          {kinds === null && !failed && <span className="count">asking…</span>}
          {kinds?.length === 0 && <span className="empty">Nothing on the node takes config.</span>}
          {namespaces.map((n) => (
            <div key={n} style={{ display: "contents" }}>
              <button className={n === namespace && focused === null ? "on" : undefined}
                onClick={() => { setNamespace(n); setFocus(null); }}>
                <span className="name">{n}</span>
                <span className="count">{held.get(n) ?? 0}</span>
              </button>
              {n === namespace && parts.length > 1 && parts.map((d, i) => (
                <button key={i} className={`sub${i === focused ? " on" : ""}`} onClick={() => setFocus(i)}>
                  <span className="name">{d.label}</span>
                </button>
              ))}
            </div>
          ))}
        </Section>
        {namespace && (
          <Section className={`pane${full ? " full" : ""}`} style={{ flex: 1, minWidth: 0, padding: "16px 18px", display: "flex", flexDirection: "column", gap: 12 }} from={focused === null ? inForce(node, namespace) : document(node, namespace, parts[focused].address)}>
            <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
              <h2 className="mono one-line">{namespace}{focused !== null && <span className="count"> / {parts[focused].label}</span>}</h2>
              {edited && <span className="chip wait">edited</span>}
              <span className="grow" />
              <button className="btn" onClick={() => { if (moved !== null) setBase(moved); setText(moved ?? base ?? ""); }} disabled={!edited || applying}>Undo edits</button>
              <button className="btn primary" onClick={send} disabled={!edited || applying} data-coach="apply">
                {applying ? "Applying…" : "Sign and apply"}
              </button>
              <button className="btn icon" onClick={() => setFull(!full)} aria-pressed={full}
                aria-label={full ? "Exit full window" : "Full window"} title={full ? "Exit full window (Esc)" : "Full window"}>
                <Expand out={!full} />
              </button>
            </div>
            {base === null
              ? <span className="count">asking…</span>
              : (
                <Editor value={shown} onChange={edit} label={`${namespace} config`}
                  kinds={kinds?.filter((k) => k.namespace === namespace) ?? []}
                  empty={`Nothing set. Tab shows what fits.`} />
              )}
            {moved !== null && !result && <p className="count" style={{ margin: 0 }}><Chip met={false}>changed on the node</Chip> since you began this edit; applying it will be refused. Undo edits to see what's in force now.</p>}
            {result?.applied && <p style={{ margin: 0 }}><Chip met>applied</Chip>{" "}
              {result.awaiting_publication ? pendingHistory : "Signed and checked by its owner."}
            </p>}
            {result && !result.applied && (
              <div className="card notice">
                <p><strong>The node refused the change.</strong></p>
                {result.refusals.map(([document, why], i) => (
                  <p key={i} className="mono" style={{ fontSize: 13 }}>{document ? `${document}: ` : ""}{why}</p>
                ))}
                {stale && <p className="count">The config changed since it was read. Copy your edit, then pick the namespace again to start from what's in force.</p>}
              </div>
            )}
          </Section>
        )}
        {namespace && kinds && (
          <Section as="aside" className="pane" style={{ width: 360, padding: "16px 18px", display: "flex", flexDirection: "column", gap: 4 }} from={null /* each kind below shows its own schema's read */}>
            <span className="lbl">What {namespace} takes<TypeInfo type={namespace} /></span>
            {kinds.filter((k) => k.namespace === namespace).map((k, _, all) => (
              <Schema key={k.type} kind={k} node={node}
                open={all.length === 1 || opened.has(k.type) || (focused !== null && parts[focused]?.address.split("/")[0] === k.type)}
                onToggle={() => toggle(k.type)}
                onAdd={() => {
                  setText((now) => (now.trim() ? `${now.replace(/\n*$/, "\n")}---\n` : "") + starter(k));
                  // Adding while one document is open opens the new one.
                  if (focused !== null) setFocus(parts.length);
                }} />
            ))}
          </Section>
        )}
      </div>
    </>
  );
}
