// SPDX-License-Identifier: MPL-2.0

// Every part of a screen is a Section: a card that ends with the `ouro`
// command asking the node what the section shows, so the app teaches the
// command line as it's used. A section takes the Call its data came from
// (src/api.ts), never a command written here: the command and the call are
// defined together, once.
import type { CSSProperties, ReactNode } from "react";
import { line, type Call } from "./api";

/** One call's command line, as typed: `$ ouro <words> --node <node>`. */
export function Cmd({ of }: { of: Call<unknown> }) {
  return <p className="cmd">{line(of)}</p>;
}

/** A card of a screen, ending with the command of each call it shows. */
export function Section({ as: Tag = "section", className, style, from, children, label, compact, summary }: {
  as?: "section" | "article" | "aside" | "nav";
  className?: string;
  style?: CSSProperties;
  /** The calls its data came from; null only where each part below shows its own. */
  from: Call<unknown> | Call<unknown>[] | null;
  /** Its name to a screen reader, for a list. */
  label?: string;
  /** Keep commands accessible when the space is shared with a transcript. */
  compact?: boolean;
  /** Fold the entire section behind a short reading of the same records. */
  summary?: ReactNode;
  children: ReactNode;
}) {
  const calls = from === null ? [] : Array.isArray(from) ? from : [from];
  const commands = calls.map((c) => <Cmd key={line(c)} of={c} />);
  return (
    <Tag className={`card${className ? ` ${className}` : ""}`} style={style} aria-label={label}>
      {summary ? <details><summary>{summary}</summary>{children}{commands}</details> : <>
        {children}
        {compact && calls.length ? <details className="commands"><summary>Commands</summary>{commands}</details> : commands}
      </>}
    </Tag>
  );
}
