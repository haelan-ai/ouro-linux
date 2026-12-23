// SPDX-License-Identifier: MPL-2.0

// The tabs a node's schemas ask for. A config kind whose schema says
// `tab: <name>` gets a screen of that name, for its documents, what the
// node reports on them, and the other state its owner puts on the tab.
import { useEffect, useMemo } from "react";
import type { Described } from "./api";
import { typeParts, words } from "./fields";
import { useSchemas } from "./Info";

export interface Tab {
  name: string;
  /** The config kinds whose documents it lists. */
  kinds: Described[];
  /** The types that report on those documents. */
  reports: Described[];
  /** Every other state type on the tab. */
  beside: Described[];
}

/** What one record of a type is called: as its schema labels it, or its kind in words. */
export const called = (type: Described) => type.label || words(typeParts(type.type).kind);

/** The tabs the schemas in `known` ask for, by name. */
export function tabsOf(known: Map<string, Described>): Tab[] {
  const all = [...known.values()].filter((d) => d.tab);
  // An intent kept a while is a request, not a document.
  const kinds = all.filter((d) => d.class === "intent");
  const reports = [...new Set(kinds.flatMap((k) => known.get(k.observed_by) ?? []))];
  return [...new Set(kinds.map((k) => k.tab))].sort().map((name) => {
    const here = kinds.filter((k) => k.tab === name);
    return {
      name,
      kinds: here,
      reports: reports.filter((r) => here.some((k) => k.observed_by === r.type)),
      beside: all.filter((d) => d.tab === name && d.class === "state" && !reports.includes(d)),
    };
  });
}

/** The tabs the node asks for, by name; null until its schemas are read. */
export function useTabs(): Tab[] | null {
  const { known } = useSchemas();
  return useMemo(() => known && tabsOf(known), [known]);
}

/** The names of `node`'s tabs: until its schemas are read, as this computer last read them. */
export function useTabNames(node: string): string[] {
  const names = useTabs()?.map((t) => t.name);
  const kept = `tabs.${node}`;
  const now = names?.join("\n");
  useEffect(() => { if (now !== undefined) localStorage.setItem(kept, now); }, [kept, now]);
  return names ?? (localStorage.getItem(kept) ?? "").split("\n").filter(Boolean);
}
