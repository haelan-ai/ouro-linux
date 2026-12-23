// SPDX-License-Identifier: MPL-2.0

import { useEffect, useState } from "react";
import { CLI, conditions as listConditions, nodes as listNodes, sealed as listSealed, unlock, type Condition, type NodeInfo, type Sealed } from "../api";
import { Chip } from "../Chip";
import { useChanged } from "../Changes";
import { Cmd, Section } from "../Section";

/** One node: what its organization knows, and the conditions it holds now. */
function NodeCard({ node }: { node: NodeInfo }) {
  const [conditions, setConditions] = useState<Condition[] | null>(null);
  const [failed, setFailed] = useState<string | null>(null);

  // Live for the node in view, whose store is watched.
  const changed = useChanged((t) => t === "condition");
  useEffect(() => {
    listConditions(node.name).then(setConditions).catch((err) => setFailed(String(err)));
  }, [node.name, changed]);

  const ready = conditions?.find((c) => c.namespace === "node" && c.name === "ready");

  return (
    <Section className="node" from={listConditions(node.name)}>
      <header>
        <h2 className="mono">{node.name.slice(node.organization.length + 1) || node.name}</h2>
        <span className="count">{node.address ?? "no address on file"}</span>
        <Chip met={failed ? false : ready?.status}>node/ready</Chip>
      </header>
      <div className="chips">
        <Chip>serial {node.serial.slice(0, 8)}</Chip>
        {node.release && <Chip>release {node.release}</Chip>}
      </div>
      <span className="lbl">Conditions</span>
      <div className="chips">
        {failed && <span className="error">{failed}</span>}
        {!failed && conditions === null && <span className="count">asking…</span>}
        {conditions?.map((c) => (
          <Chip key={`${c.namespace}/${c.name}`} met={c.status} title={c.reason || undefined}>
            {c.namespace}/{c.name}
          </Chip>
        ))}
      </div>
    </Section>
  );
}

/** Opens one sealed organization: by its YubiKey's PIN and a touch, or its passphrase. */
function Unlock({ organization, onOpen }: { organization: Sealed; onOpen: () => void }) {
  const [secret, setSecret] = useState("");
  const [opening, setOpening] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const byCard = organization.yubikey !== null;

  const open = () => {
    setOpening(true);
    setFailed(null);
    unlock(organization.name, secret)
      .then(() => { setSecret(""); onOpen(); })
      .catch((err) => setFailed(String(err)))
      .finally(() => setOpening(false));
  };

  return (
    <form className="unlock" onSubmit={(e) => { e.preventDefault(); open(); }}>
      <span className="mono" style={{ minWidth: 90 }}>{organization.name}</span>
      <input type="password" value={secret} onChange={(e) => setSecret(e.target.value)} autoComplete="off"
        aria-label={byCard ? `PIN for YubiKey ${organization.yubikey}` : "Passphrase or recovery key"}
        placeholder={byCard ? `PIN for YubiKey ${organization.yubikey}` : "Passphrase or recovery key"} disabled={opening} />
      <button className="btn primary" disabled={!secret || opening}>{opening ? "Opening…" : "Unlock"}</button>
      {opening && byCard && <span className="count">Touch the YubiKey if it blinks.</span>}
      {failed && <span className="error">{failed}</span>}
    </form>
  );
}

/** Every node one organization in ~/.ouro has filed. */
export function Nodes({ organization, nodes, locked, onRefresh }: { organization: string; nodes: NodeInfo[]; locked: string | null; onRefresh: () => void }) {
  const [sealed, setSealed] = useState<Sealed[]>([]);
  useEffect(() => {
    if (locked) listSealed().then(setSealed).catch(() => setSealed([]));
    else setSealed([]);
  }, [locked]);

  return (
    <>
      <div className="screen-head" style={{ display: "flex", alignItems: "flex-end", gap: 16 }}>
        <div>
          <h1>Nodes</h1>
          <Cmd of={listNodes()} />
        </div>
        <button className="btn" style={{ marginLeft: "auto" }} onClick={onRefresh}>Refresh</button>
      </div>
      {locked && (
        <div className="card notice">
          <p><strong>Locked</strong></p>
          <Cmd of={unlock(organization, "")} />
          {sealed.filter((o) => o.name === organization).map((o) => <Unlock key={o.name} organization={o} onOpen={onRefresh} />)}
          {sealed.length === 0 && locked.split("\n").filter((line) => line.includes(organization)).map((line) => <p key={line} className="count">{line}</p>)}
        </div>
      )}
      {nodes.length === 0
        ? <p className="empty">No nodes are filed yet. Add one with <span className="mono">{CLI} node add ADDRESS</span>.</p>
        : <div className="grid">{nodes.map((n) => <NodeCard key={n.name} node={n} />)}</div>}
    </>
  );
}
