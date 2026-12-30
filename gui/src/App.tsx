// SPDX-License-Identifier: MPL-2.0

import { Fragment, useEffect, useRef, useState, type ReactNode } from "react";
import "./App.css";
import { ChangesOf, useLiveness } from "./Changes";
import { How, LiveOf, type Line } from "./live";
import { nodes as listNodes, sealed as listSealed, verify, type Check, type NodeInfo, type Sealed } from "./api";
import { Agents, AgentsOf } from "./screens/Agents";
import { OperatorDock } from "./OperatorDock";
import { Config } from "./screens/Config";
import { History } from "./screens/History";
import { Nodes } from "./screens/Nodes";
import { Overview } from "./screens/Overview";
import { Practice } from "./screens/Practice";
import { Guide } from "./Guide";
import { CoachOf } from "./Coach";
import { Measurements } from "./screens/Measurements";
import { Records } from "./screens/Records";
import { TabScreen } from "./screens/Tab";
import { Trust } from "./screens/Trust";
import { Upgrade } from "./screens/Upgrade";
import { SchemasOf } from "./Info";
import { Mark } from "./Mark";
import type { Open } from "./open";
import { useTabNames } from "./tabs";

/** The node's screens, grouped by the system's own terms: what proves the
 *  node, what it keeps, the intents that change it, and the agents that
 *  reason over it. A tab the node's config kinds ask for follows the
 *  configuration. Each has a live line read from the node. */
const GROUPS = [
  { name: "Trust", screens: [{ id: "trust", label: "Attestation" }] },
  { name: "Store", screens: [{ id: "records", label: "Records" }, { id: "measurements", label: "Measurements" }, { id: "history", label: "History" }] },
  { name: "Intent", screens: [{ id: "config", label: "Configuration" }, { id: "upgrade", label: "Upgrade" }] },
  { name: "Reasoning", screens: [{ id: "agents", label: "Investigations" }] },
] as const;

type Own = "nodes" | "overview" | "practice" | (typeof GROUPS)[number]["screens"][number]["id"];
type Screen = Own | `tab:${string}`;

/** Where a person is: a screen, and the thing it was opened on, if any. */
interface Place {
  screen: Screen;
  /** A link followed on one node must never be sent to another. */
  node?: string;
  open?: Open;
}

/** Every screen's name, and the group it's in. */
const SCREENS: Record<Own, { label: string; group?: string }> = {
  overview: { label: "Overview" },
  nodes: { label: "Nodes" },
  practice: { label: "Practice" },
  ...Object.fromEntries(GROUPS.flatMap((g) => g.screens.map((s) => [s.id, { label: s.label, group: g.name }]))),
} as Record<Own, { label: string; group?: string }>;

/** The tab a screen shows, if it is one the node asks for. */
const tabOf = (screen: Screen) => (screen.startsWith("tab:") ? screen.slice("tab:".length) : undefined);
const about = (screen: Screen) => {
  const tab = tabOf(screen);
  return tab === undefined ? SCREENS[screen as Own] : { label: tab, group: "Intent" };
};

/** What `ouro verify` found of the node in view: asked once per node, and again from Trust. */
export interface Verified {
  checks: Check[] | null;
  failure: string | null;
  asking: boolean;
}

/** Every organization to choose from. A locked one hides its nodes, so it is listed by its own name. */
export const organizationsOf = (nodes: NodeInfo[], sealed: Sealed[]) =>
  [...new Set([...nodes.map((n) => n.organization), ...sealed.map((s) => s.name)])];

/** The organization in view, and its node in view: none while it's locked. */
interface View {
  organization: string;
  node: string;
}

/** What was in view, where it's still there, or else the first there is. */
export const inView = (nodes: NodeInfo[], sealed: Sealed[], kept: View): View => {
  const all = organizationsOf(nodes, sealed);
  const organization = all.includes(kept.organization) ? kept.organization : all[0] ?? "";
  const members = nodes.filter((n) => n.organization === organization);
  return { organization, node: members.some((n) => n.name === kept.node) ? kept.node : members[0]?.name ?? "" };
};

export default function App() {
  // The places visited, as a browser keeps them: Back and Forward move along them.
  // A node opens on its overview; with none filed, on Nodes.
  const [trail, setTrail] = useState<{ places: Place[]; at: number }>({ places: [{ screen: "overview" }], at: 0 });
  const place = trail.places[trail.at];
  const screen = place.screen;
  const go = (to: Screen, open?: Omit<Open, "at">) => setTrail(({ places, at }) => {
    if (places[at].screen === to && !open) return { places, at };
    const kept = [...places.slice(0, at + 1), { screen: to, node, open: open && { ...open, at: Date.now() } }];
    return { places: kept, at: kept.length - 1 };
  });
  const back = () => setTrail((t) => (t.at > 0 ? { ...t, at: t.at - 1 } : t));
  const forward = () => setTrail((t) => (t.at < t.places.length - 1 ? { ...t, at: t.at + 1 } : t));
  const behind = trail.at > 0 ? trail.places[trail.at - 1].screen : null;
  const ahead = trail.at < trail.places.length - 1 ? trail.places[trail.at + 1].screen : null;

  // ⌘[ and ⌘], and a mouse's back and forward buttons, as in a browser.
  useEffect(() => {
    const keys = (e: KeyboardEvent) => {
      if (!e.metaKey || e.altKey || e.ctrlKey || e.shiftKey) return;
      if (e.target instanceof Element && e.target.closest(".cm-editor")) return;
      if (e.key === "[") { e.preventDefault(); back(); }
      if (e.key === "]") { e.preventDefault(); forward(); }
    };
    const buttons = (e: MouseEvent) => {
      if (e.button === 3) { e.preventDefault(); back(); }
      if (e.button === 4) { e.preventDefault(); forward(); }
    };
    window.addEventListener("keydown", keys);
    window.addEventListener("mouseup", buttons);
    return () => { window.removeEventListener("keydown", keys); window.removeEventListener("mouseup", buttons); };
  }, []);
  const [nodes, setNodes] = useState<NodeInfo[]>([]);
  const [sealed, setSealed] = useState<Sealed[]>([]);
  // One organization in view at a time: its nodes, its keys; never two blended.
  const [{ organization, node }, setView] = useState<View>({ organization: "", node: "" });
  const organizations = organizationsOf(nodes, sealed);
  const locked = sealed.find((s) => s.name === organization);
  const members = nodes.filter((n) => n.organization === organization);
  // Back and Forward may revisit a screen from another node. Show that
  // screen here without transferring the previous node's addresses.
  const selected = place.node === node ? place.open : undefined;
  // Only the layout preference persists on disk. The conversation and
  // pending receipts belong to this window and the selected node.
  const [docked, setDocked] = useState(() => localStorage.getItem("operator.open") === "yes");
  const [chat, setChat] = useState<Open & { node: string }>();
  const showDock = (visible: boolean) => {
    localStorage.setItem("operator.open", visible ? "yes" : "no");
    setDocked(visible);
  };
  const talk = (id: string) => {
    setChat({ id, node, at: Date.now() });
    showDock(true);
  };
  const showing = !!node && docked;
  // The sidebar folded away, as last left on this machine; while folded, hovering its button brings it out over the
  // page until the pointer goes right of it or leaves the window, so the way down from the button never closes it.
  const [folded, setFolded] = useState(() => localStorage.getItem("sidebar.folded") === "yes");
  const [peek, setPeek] = useState(false);
  const sidebar = useRef<HTMLElement>(null);
  const fold = () => {
    setFolded((was) => {
      localStorage.setItem("sidebar.folded", was ? "no" : "yes");
      return !was;
    });
    setPeek(false);
  };
  useEffect(() => {
    if (!peek) return;
    const page = document.documentElement;
    const move = (e: MouseEvent) => { if (sidebar.current && e.clientX > sidebar.current.offsetWidth) setPeek(false); };
    const leave = () => setPeek(false);
    page.addEventListener("mousemove", move);
    page.addEventListener("mouseleave", leave);
    return () => {
      page.removeEventListener("mousemove", move);
      page.removeEventListener("mouseleave", leave);
    };
  }, [peek]);
  // The drill, offered once on this machine, the first time a node is in view.
  const [offer, setOffer] = useState(() => localStorage.getItem("practice.offered") !== "yes");
  const offered = () => { localStorage.setItem("practice.offered", "yes"); setOffer(false); };
  const [failed, setFailed] = useState<string | null>(null);
  const [verified, setVerified] = useState<Verified>({ checks: null, failure: null, asking: false });

  // Reads the home again: the nodes filed, and which organizations are locked.
  const refresh = () => {
    setFailed(null);
    Promise.all([listNodes(), listSealed()])
      .then(([found, shut]) => {
        setNodes(found);
        setSealed(shut);
        setView((kept) => inView(found, shut, kept));
        if (found.length === 0) setTrail({ places: [{ screen: "nodes" }], at: 0 });
      })
      .catch((err) => setFailed(String(err)));
  };

  useEffect(refresh, []);

  // A node's name within its organization: `haelan/conception` is `conception`.
  const short = (name: string) => name.slice(name.indexOf("/") + 1);
  const pickOrganization = (o: string) => {
    setView(inView(nodes, sealed, { organization: o, node: "" }));
    if (!nodes.some((n) => n.organization === o)) go("nodes");
  };

  // Asks the node in view to attest, and checks it here.
  const attest = () => {
    if (!node) return;
    setVerified((v) => ({ ...v, asking: true }));
    verify(node)
      .then(([checks, failure]) => setVerified({ checks, failure, asking: false }))
      .catch((err) => setVerified({ checks: null, failure: String(err), asking: false }));
  };

  useEffect(() => {
    setVerified({ checks: null, failure: null, asking: false });
    attest();
  }, [node]);

  const trusted = verified.checks !== null && verified.checks.length > 0 && verified.failure === null
    && verified.checks.every((c) => c.holds !== false);
  const badge = verified.asking ? "verifying…" : verified.checks === null && !verified.failure ? "not verified" : trusted ? "trusted" : "not trusted";

  const checks = verified.checks ?? [];
  const failing = checks.filter((c) => c.holds === false).length;
  // The lines App knows itself; the rest are the node's counts.
  const lines: Partial<Record<Screen, Line>> = {
    trust: verified.asking ? { text: "verifying", tone: "wait" }
      : verified.failure ? { text: "failed", tone: "unmet" }
      : checks.length ? { text: failing ? `${failing} of ${checks.length} fail` : `${checks.length}/${checks.length} hold`, tone: failing ? "unmet" : "met" }
      : undefined,
    nodes: { text: `${members.length} node${members.length === 1 ? "" : "s"}${locked ? " · locked" : ""}`, tone: locked ? "unmet" : undefined },
  };

  // Screens stay as they were left: each one opened is kept, and hidden
  // while another is in view, so a chat, a selection or an edit survives.
  const [seen, setSeen] = useState<Set<Screen>>(new Set());
  useEffect(() => setSeen((was) => (was.has(screen) ? was : new Set(was).add(screen))), [screen]);
  const keep = (id: Screen, element: ReactNode) =>
    seen.has(id) || id === screen ? <div key={id} className="keep" hidden={id !== screen}>{element}</div> : null;

  const link = (id: Screen, label: string) => {
    return (
      <a key={id} href={`#${id}`} className={id === screen ? "on" : undefined} aria-current={id === screen ? "page" : undefined}
        onClick={(e) => { e.preventDefault(); go(id); }}>
        <span>{label}</span>
        <How id={id} fixed={lines[id]} />
      </a>
    );
  };

  return (
    <ChangesOf node={node}>
    <SchemasOf node={node}>
    <LiveOf node={node}>
    <CoachOf>
      <header className="bar">
        <button type="button" className={`fold${folded ? "" : " on"}`} aria-label={folded ? "Show sidebar" : "Hide sidebar"} aria-expanded={!folded}
          onClick={fold} onMouseEnter={() => folded && setPeek(true)}>
          <svg width="18" height="18" viewBox="0 0 18 18" aria-hidden="true"><rect x="1.5" y="2.5" width="15" height="13" rx="3" fill="none" stroke="currentColor" strokeWidth="1.5" /><line x1="6.5" y1="3" x2="6.5" y2="15" stroke="currentColor" strokeWidth="1.5" /></svg>
        </button>
        <div className="brand"><Mark />Ouro</div>
        <label className="pick">
          Organization
          <select value={organization} onChange={(e) => pickOrganization(e.target.value)} aria-label="Organization">
            {organizations.map((o) => <option key={o} value={o}>{o}</option>)}
          </select>
        </label>
        <label className="pick">
          Node
          <select value={node} onChange={(e) => setView({ organization, node: e.target.value })} aria-label="Node">
            {members.map((n) => <option key={n.name} value={n.name}>{short(n.name)}</option>)}
          </select>
        </label>
        {node && (
          <button className={`chip badge${verified.asking ? " wait" : trusted ? " met" : " unmet"}`} onClick={() => go("trust")}>
            {badge}
          </button>
        )}
        <Liveness />
        {node && <button type="button" className="btn dock-toggle" aria-controls="operator-dock"
          aria-expanded={showing} onClick={() => showDock(!docked)}>
          <svg width="17" height="17" viewBox="0 0 18 18" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
            <rect x="1.5" y="2.5" width="15" height="13" rx="3" />
            <path d="M10.5 3v12" />
          </svg>
          Operator
        </button>}
      </header>
      <div className={showing ? "body docked" : "body"}>
        <nav ref={sidebar} className={`nav${folded ? " folded" : ""}${peek ? " peek" : ""}`} aria-label="Screens" aria-hidden={folded && !peek}>
          {node && <div className="group top">{link("overview", "Overview")}</div>}
          {GROUPS.map((g) => (
            <div key={g.name} className="group">
              <span className="head">{g.name}</span>
              {g.screens.map((s) => (
                <Fragment key={s.id}>
                  {link(s.id, s.label)}
                  {s.id === "config" && <Tabs node={node} link={(name) => link(`tab:${name}`, name)} />}
                </Fragment>
              ))}
            </div>
          ))}
          <div className="group foot">{node && link("practice", "Practice")}{link("nodes", "Nodes")}</div>
        </nav>
        {/* Nothing of one node outlives the change to another. The key is its own: a part beside it with the same one
            would keep the first node's screens on the page. */}
        <AgentsOf key={`screens ${node}`} node={node} enabled={showing || screen === "agents" || seen.has("agents")}>
        <main>
          <div className="trail">
            <button className="btn small" onClick={back} disabled={!behind} aria-label="Back">
              ‹{behind && <span>{about(behind).label}</span>}
            </button>
            <button className="btn small" onClick={forward} disabled={!ahead} aria-label="Forward">›</button>
            <nav className="crumbs" aria-label="Where">
              {organization && <a href="#nodes" onClick={(e) => { e.preventDefault(); go("nodes"); }}>{organization}</a>}
              {node && screen !== "nodes" && <a href="#overview" onClick={(e) => { e.preventDefault(); go("overview"); }}>{short(node)}</a>}
              {about(screen).group && <span>{about(screen).group}</span>}
              {screen !== "overview" && <span aria-current="page">{about(screen).label}</span>}
            </nav>
          </div>
          {failed && <p className="error">{failed}</p>}
          {keep("nodes", <Nodes key={organization} organization={organization} nodes={members} locked={locked} onRefresh={refresh} />)}
          {node && keep("overview", <Overview key={node} node={node} name={short(node)} onOpen={go} />)}
          {node && keep("trust", <Trust key={node} node={node} verified={verified} onVerify={attest} />)}
          {node && keep("records", <Records key={node} node={node} open={screen === "records" ? selected : undefined} />)}
          {node && keep("measurements", <Measurements key={node} node={node} onOpen={go} />)}
          {node && keep("config", <Config key={node} node={node} open={screen === "config" ? selected : undefined} />)}
          {node && keep("history", <History key={node} node={node} open={screen === "history" ? selected : undefined} />)}
          {node && [...new Set([...seen, screen])].map((id) => {
            const tab = tabOf(id);
            return tab !== undefined && keep(id, <TabScreen key={node} node={node} name={tab} open={id === screen ? selected : undefined} />);
          })}
          {node && keep("upgrade", <Upgrade key={node} node={node} organization={organization} />)}
          {node && keep("practice", <Practice key={node} node={node} onOpen={go} />)}
          {node && keep("agents", <Agents key={node} node={node} open={screen === "agents" ? selected : undefined} onOpen={go} onChat={talk} />)}
        </main>
        {node && <OperatorDock node={node} visible={showing} open={chat?.node === node ? chat : undefined} onOpen={go} />}
        </AgentsOf>
        {node && <Guide key={node} node={node} screen={screen} onOpen={go} />}
      </div>
      {node && offer && (
        <div className="scrim" role="dialog" aria-modal="true" aria-labelledby="offer-title">
          <div className="offer">
            <span className="lbl">First time here</span>
            <h2 id="offer-title">Try a drill?</h2>
            <p>A drill breaks one thing on a node so you can practice finding and fixing it.</p>
            <div className="actions">
              <button className="btn primary" onClick={() => { offered(); go("practice"); }}>Show me</button>
              <button className="btn" onClick={offered}>Not now</button>
            </div>
            <p className="count">Practice is in the sidebar.</p>
          </div>
        </div>
      )}
    </CoachOf>
    </LiveOf>
    </SchemasOf>
    </ChangesOf>
  );
}

/** The sidebar's link to each tab the node asks for. */
function Tabs({ node, link }: { node: string; link: (name: string) => ReactNode }) {
  return useTabNames(node).map(link);
}

/** Shown only while the node's changes aren't being heard: what's on screen may be stale. */
function Liveness() {
  const { live, reason } = useLiveness();
  if (live !== false) return null;
  return <span className="chip unmet" title={reason ?? undefined}>not live · reconnecting</span>;
}
