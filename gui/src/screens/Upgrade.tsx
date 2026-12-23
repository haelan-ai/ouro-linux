// SPDX-License-Identifier: MPL-2.0

import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  layers as readLayers, records as listRecords, stamped as listStamped, upgrade,
  type Layers, type Program, type RecordInfo, type Signer, type Stamped, type UpgradeDone, type UpgradeStep, type UpgradeStepped,
} from "../api";
import { Chip } from "../Chip";
import { useChanged } from "../Changes";
import { local, value } from "../fields";
import { FieldInfo, TypeInfo } from "../Info";
import { Section } from "../Section";

const BOOT = "boot";
/** The release this boot runs, as its stamp names it. */
const RELEASE = "boot.Release.v1.state";
/** The node's boot slots: which it booted, which is committed. */
const SLOT = "boot.Slot.v1.state";
/** The node's answer to an upgrade, by the ask's ID. */
const ANSWER = "boot.Upgrade.v1.result";
/** Each slot's last try. */
const TRY = "boot.Try.v1.state";

const mib = (bytes: number) => `${(bytes / (1 << 20)).toFixed(0)} MiB`;
/** A hash or key, cut to what tells it apart on screen. */
const cut = (hash: string) => (hash.length > 23 ? `${hash.slice(0, 23)}…` : hash);

/** An upgrade under way: each step so far, the upload's progress kept as one, and how it ended. */
interface Going {
  release: string;
  steps: UpgradeStep[];
  done: UpgradeDone | null;
}

/** A step folded in: a new percent of the upload, or the node's answer or a slot's try that changed, replaces the one before it. */
function fold(steps: UpgradeStep[], step: UpgradeStep): UpgradeStep[] {
  const last = steps[steps.length - 1];
  const same = last && last.kind === step.kind && (
    step.kind === "uploading"
    || (step.kind === "upgrade" && last.kind === "upgrade" && last.id === step.id && last.phase === step.phase)
    || (step.kind === "try" && last.kind === "try" && last.slot === step.slot && last.phase === step.phase));
  return same ? [...steps.slice(0, -1), step] : [...steps, step];
}

/** One step as a row: what it is, then what it says. Field names are the node's records' own. */
function StepRow({ step }: { step: UpgradeStep }) {
  switch (step.kind) {
    case "extension":
      return <tr><td className="name">extension</td><td>{step.name} · {mib(step.size)}</td></tr>;
    case "uploading":
      return (
        <tr><td className="name">uploading</td><td>
          {mib(step.sent)} of {mib(step.size)} ({step.size ? Math.floor((step.sent * 100) / step.size) : 0} %)
          <progress value={step.sent} max={step.size || 1} style={{ display: "block", width: "100%", marginTop: 6 }} />
        </td></tr>
      );
    case "staged":
      return <tr><td className="name">staged</td><td>{step.image}</td></tr>;
    case "asked":
      return <tr><td className="name">asked<TypeInfo type={ANSWER} /></td><td>{ANSWER}/{step.id}</td></tr>;
    case "upgrade":
      return (
        <tr><td className="name">phase<FieldInfo type={ANSWER} field="phase" /></td><td>
          {step.phase}
          {step.step && <> · step<FieldInfo type={ANSWER} field="step" /> {step.step}</>}
          {step.slot && <> · slot<FieldInfo type={ANSWER} field="slot" /> {step.slot}</>}
          {step.reason && <> · reason<FieldInfo type={ANSWER} field="reason" /> {step.reason}</>}
        </td></tr>
      );
    case "try":
      return (
        <tr><td className="name">try {step.slot}<TypeInfo type={TRY} /></td><td className={step.why.length > 1 ? "block" : undefined}>
          {step.phase}
          {step.why.map((why, i) => <div key={i}>why<FieldInfo type={TRY} field="why" /> {why}</div>)}
        </td></tr>
      );
  }
}

function SignerCell({ signer }: { signer: Signer }) {
  return <td>{signer.by ?? "known by no project or organization here"}{signer.key && <span className="count"> · {cut(signer.key)}</span>}</td>;
}

function Programs({ programs }: { programs: Program[] | null }) {
  if (programs === null) return <tr><td className="name">programs</td><td className="count">not read</td></tr>;
  return (
    <tr><td className="name">programs</td><td className="block">
      {programs.length === 0 ? "none" : programs.map((p) => <div key={p.name}>{p.name}{p.grants.length > 0 && <span className="count"> · {p.grants.join(", ")}</span>}</div>)}
    </td></tr>
  );
}

/** A release in its layers: the project's base, what the organization added, and its stamp. */
function LayersOf({ layers }: { layers: Layers }) {
  const { base, added, stamped } = layers;
  return (
    <table className="t">
      <tbody>
        <tr><th scope="rowgroup" colSpan={2} className="mono">base · {base.release}</th></tr>
        <tr><td className="name" style={{ width: "24%" }}>signed by</td><SignerCell signer={base.signer} /></tr>
        {base.images.map((i) => <tr key={i.name}><td className="name">image</td><td>{i.name} <span className="count">{cut(i.hash)}</span></td></tr>)}
        {base.pinned.map((i) => <tr key={i.name}><td className="name">pins</td><td>{i.name} <span className="count">{cut(i.hash)}</span></td></tr>)}
        <Programs programs={base.programs} />
        <tr><td className="name">files</td><td>{base.files.length}</td></tr>
        <tr><th scope="rowgroup" colSpan={2} className="mono">added</th></tr>
        {added.length === 0 && <tr><td colSpan={2} className="count">none</td></tr>}
        {added.map((a) => (
          <tr key={a.name}><td className="name">image</td><td className="block">
            {a.name} <span className="count">{cut(a.root)}</span>
            {a.programs?.map((p) => <div key={p.name}>{p.name}{p.grants.length > 0 && <span className="count"> · {p.grants.join(", ")}</span>}</div>)}
            <div className="count">{a.files.length} files</div>
          </td></tr>
        ))}
        <tr><th scope="rowgroup" colSpan={2} className="mono">stamped</th></tr>
        {stamped
          ? <>
            <tr><td className="name">signed by</td><SignerCell signer={stamped.signer} /></tr>
            <tr><td className="name">authenticode</td><td>{cut(stamped.authenticode)}</td></tr>
          </>
          : <tr><td colSpan={2} className="count">not stamped</td></tr>}
      </tbody>
    </table>
  );
}

/** Reads and shows the layers `call` returns, again whenever `again` changes: what it showed stays until the new
 *  reading comes, and goes only for another organization, node or release. */
function ReadLayers({ organization, node, release, again }: { organization: string; node: string; release: string | null; again?: unknown }) {
  const [found, setFound] = useState<Layers | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  useEffect(() => {
    setFound(null);
    setFailed(null);
  }, [organization, node, release]);
  useEffect(() => {
    let current = true;
    readLayers(organization, node, release)
      .then((layers) => { if (current) { setFound(layers); setFailed(null); } })
      .catch((err) => { if (current) setFailed(String(err)); });
    return () => { current = false; };
  }, [organization, node, release, again]);
  return (
    <Section style={{ padding: "16px 20px", display: "flex", flexDirection: "column", gap: 10 }} from={readLayers(organization, node, release)}>
      <span className="lbl">Layers · {release ?? "running"}</span>
      {failed && <span className="error">{failed}</span>}
      {!failed && found === null && <span className="count">reading…</span>}
      {found && <LayersOf layers={found} />}
    </Section>
  );
}

/** Upgrading the node: what it runs now, the stamped releases kept here, and an upgrade followed as it goes. */
export function Upgrade({ node, organization }: { node: string; organization: string }) {
  const [release, setRelease] = useState<RecordInfo | null>(null);
  const [slots, setSlots] = useState<RecordInfo[] | null>(null);
  const [kept, setKept] = useState<Stamped[] | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const [sure, setSure] = useState(false);
  const [going, setGoing] = useState<Going | null>(null);
  const [failed, setFailed] = useState<string | null>(null);

  const changed = useChanged((t) => t === RELEASE || t === SLOT);
  // A reading that works takes away the error an earlier one left, as when the node was rebooting.
  useEffect(() => {
    Promise.all([listRecords(node, BOOT, RELEASE), listRecords(node, BOOT, SLOT)])
      .then(([found, slots]) => { setRelease(found[0] ?? null); setSlots(slots); setFailed(null); })
      .catch((err) => setFailed(String(err)));
  }, [node, changed]);

  const readKept = () => listStamped(organization).then(setKept).catch(() => setKept([]));
  useEffect(() => { readKept(); }, [organization]);

  // The upgrade's steps, as cli's library says them.
  useEffect(() => {
    const stepped = listen<UpgradeStepped>("upgrade-step", ({ payload }) => {
      if (payload.node !== node) return;
      setGoing((g) => (g ? { ...g, steps: fold(g.steps, payload.step) } : g));
    });
    const done = listen<UpgradeDone>("upgrade-done", ({ payload }) => {
      if (payload.node !== node) return;
      setGoing((g) => (g ? { ...g, done: payload } : g));
    });
    return () => { stepped.then((stop) => stop()); done.then((stop) => stop()); };
  }, [node]);

  const running = release ? value(release, "release") : undefined;
  const booted = slots?.find((s) => value(s, "booted") === "true");
  const busy = going !== null && going.done === null;
  const ended = going?.done;

  const start = () => {
    if (!picked) return;
    setSure(false);
    setGoing({ release: picked, steps: [], done: null });
    upgrade(organization, node, picked).catch((err) => setGoing((g) => (g ? {
      ...g, done: { node, committed: null, failed: String(err), pinned: null, not_pinned: null },
    } : g)));
  };

  return (
    <>
      <div className="screen-head">
        <h1>Upgrade</h1>
      </div>
      {failed && <p className="error">{failed}</p>}

      <Section style={{ padding: "16px 20px", display: "flex", flexDirection: "column", gap: 10 }}
        from={[listRecords(node, BOOT, RELEASE), listRecords(node, BOOT, SLOT)]}>
        <span className="lbl">Running<TypeInfo type={RELEASE} /></span>
        <table className="t">
          <tbody>
            <tr><td style={{ width: "24%" }}>release<FieldInfo type={RELEASE} field="release" /></td><td>{running ?? "—"}</td></tr>
            <tr>
              <td>slot<TypeInfo type={SLOT} /></td>
              <td>
                {booted ? <>{booted.id} <Chip met={value(booted, "committed") === "true"}>{value(booted, "committed") === "true" ? "committed" : "on trial"}</Chip></> : "—"}
              </td>
            </tr>
          </tbody>
        </table>
      </Section>

      <ReadLayers organization={organization} node={node} release={null} again={changed} />

      <Section style={{ padding: "16px 20px", display: "flex", flexDirection: "column", gap: 10 }} from={upgrade(organization, node, picked ?? "RELEASE")}>
        <div style={{ display: "flex", alignItems: "baseline", gap: 12 }}>
          <span className="lbl">Stamped releases</span>
          <button className="btn small" style={{ marginLeft: "auto" }} onClick={readKept}>Look again</button>
        </div>
        {kept === null && <span className="count">reading…</span>}
        {kept?.length === 0 && <span className="empty">This organization keeps no stamped release on this computer.</span>}
        {kept && kept.length > 0 && (
          <div className="list">
            {kept.map((r) => (
              <button key={r.name} className={r.name === picked ? "on" : undefined} disabled={busy}
                onClick={() => { setPicked(r.name); setSure(false); }}>
                <span className="name">{r.name}</span>
                <span className="count">{mib(r.bytes)} · {local(r.written)}</span>
              </button>
            ))}
          </div>
        )}
        {picked && !busy && !sure && (
          <div>
            <button className="btn primary" onClick={() => setSure(true)}>Upgrade…</button>
          </div>
        )}
        {picked && sure && (
          <div className="card notice" style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
            <span>{node.slice(node.indexOf("/") + 1)} reboots into <span className="mono">{picked}</span>. If the new slot doesn't commit, it goes back to the slot it runs now.</span>
            <span style={{ marginLeft: "auto", display: "flex", gap: 8 }}>
              <button className="btn" onClick={() => setSure(false)}>Cancel</button>
              <button className="btn primary" onClick={start}>Upgrade and reboot</button>
            </span>
          </div>
        )}
        {going && (
          <>
            <span className="lbl">{going.release}</span>
            {going.steps.length === 0 && !ended && <span className="count">starting…</span>}
            {going.steps.length > 0 && (
              <table className="t">
                <tbody>{going.steps.map((s, i) => <StepRow key={i} step={s} />)}</tbody>
              </table>
            )}
            {ended && (ended.failed
              ? <p className="error">{ended.failed}</p>
              : <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
                <Chip met>slot {ended.committed} committed</Chip>
                {ended.pinned ? <span className="count">pinned {ended.pinned}</span> : <span className="count">not pinned: {ended.not_pinned}</span>}
              </div>)}
          </>
        )}
      </Section>

      {picked && <ReadLayers organization={organization} node={node} release={picked} />}
    </>
  );
}
