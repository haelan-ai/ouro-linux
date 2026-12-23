// SPDX-License-Identifier: MPL-2.0

// What the sidebar shows of the node in view, read again as the node changes.
// Each line is a count the node publishes; nothing here knows one type's
// meaning beyond where the screen behind it reads.
import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { useChanged } from "./Changes";
import { kinds as listKinds, shown as listShown, types as listTypes, type Kind, type TypeInfo } from "./api";
import { plural } from "./fields";
import { AGENT } from "./screens/Operator";
import { ASSESSMENT, waiting } from "./investigation";
import { Reports, usePublished } from "./reports";
import { called, useTabs } from "./tabs";

/** At most this often: a busy node changes many times a second. */
const EVERY = 3_000;

/** A line under a screen's name: its text, and whether it calls for a look. */
export interface Line {
  text: string;
  tone?: "met" | "unmet" | "wait";
}

export type Live = Partial<Record<"records" | "config" | "history" | "agents" | `tab:${string}`, Line>>;

/** Reads the node's counts now, and again as it changes. A read under way
 *  is never dropped for a newer change: a busy node changes faster than a
 *  read takes, so the change waits for it, and is read once it ends. Each
 *  count shows as soon as it's read. */
function useLive(node: string) {
  const [live, setLive] = useState<Live>({});
  const [supported, setSupported] = useState<string>();
  const changed = useChanged(undefined, EVERY);
  const reading = useRef<string | null>(null);
  const again = useRef(false);
  // Config: a kind's schema says so; the schemas change rarely, so read once a node.
  const config = useRef<{ node: string; kinds: Kind[] } | null>(null);
  const tabs = useTabs();
  const asked = useRef(tabs);
  asked.current = tabs;

  useEffect(() => setLive({}), [node]);

  useEffect(() => {
    if (!node) return;
    if (reading.current === node) { again.current = true; return; }
    const show = (part: Live) => { if (reading.current === node) setLive((was) => ({ ...was, ...part })); };

    const read = async () => {
      reading.current = node;
      again.current = false;
      const found = await listTypes(node).catch(() => null);
      if (found && reading.current === node) {
        const of = (type: string) => found.find((t: TypeInfo) => t.type === type)?.records ?? 0;
        setSupported(of(ASSESSMENT) || of(`${ASSESSMENT}.schema`) ? node : undefined);
        const total = found.reduce((n, t) => n + t.records, 0);
        show({
          records: { text: `${plural(total, "record")} · ${plural(found.length, "type")}` },
          history: { text: plural(of("history.Change.v1.state"), "change") },
          agents: { text: plural(of(AGENT), "agent") },
        });

        if (config.current?.node !== node) {
          const kinds = await listKinds(node).catch(() => null);
          if (kinds) config.current = { node, kinds };
        }
        if (config.current?.node === node) {
          const kinds = config.current.kinds;
          const documents = kinds.reduce((n, k) => n + of(k.type), 0);
          show({ config: { text: `${plural(documents, "document")} · ${plural(kinds.length, "kind")}` } });
        }

        // A tab: how many documents it lists, then how far each record beside them has counted.
        for (const tab of asked.current ?? []) {
          const beside = (await Promise.all(tab.beside.map(async (type) => {
            const records = await listShown(node, type.namespace, type.type).catch(() => []);
            return records.map((r) => ({ name: r.id === "default" ? called(type) : `${called(type)} ${r.id}`, shown: r.shown }));
          }))).flat();
          const line: Line = {
            text: [
              ...tab.kinds.map((k) => plural(of(k.type), called(k))),
              ...beside.flatMap((r) => r.shown.flatMap((s) => s.toward ? [`${r.name} ${s.value}/${s.toward.value}`] : [])),
            ].join(" · "),
            tone: beside.some((r) => r.shown.some((s) => s.judged === false)) ? "unmet" : undefined,
          };
          show({ [`tab:${tab.name}`]: line });
        }
      }
      if (reading.current !== node) return;
      if (again.current) await read();
      else reading.current = null;
    };

    read();
  }, [node, changed, tabs]);

  // A node left behind stops its reads.
  useEffect(() => () => { reading.current = null; }, [node]);

  const reports = usePublished(node, supported === node);
  const proposed = reports.investigations?.rows.filter((r) => waiting(r, reports.assessments?.rows)).length;
  const lines: Live = proposed && live.agents
    ? { ...live, agents: { text: `${live.agents.text} · ${proposed} proposed`, tone: "wait" } }
    : live;
  return { lines, reports };
}

const Lines = createContext<Live>({});

/** Reads the sidebar's lines of `node` for everything inside. */
export function LiveOf({ node, children }: { node: string; children: ReactNode }) {
  const { lines, reports } = useLive(node);
  return <Reports.Provider value={reports}><Lines.Provider value={lines}>{children}</Lines.Provider></Reports.Provider>;
}

/** A screen's line under its name: `fixed` if given, else the node's count. */
export function How({ id, fixed }: { id: string; fixed?: Line }) {
  const counted = useContext(Lines);
  const line = fixed ?? counted[id as keyof Live];
  return <span key={line?.text} className={`how${line?.tone ? ` ${line.tone}` : ""}`}>{line?.text ?? "\u00a0"}</span>;
}
