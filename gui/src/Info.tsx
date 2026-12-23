// SPDX-License-Identifier: MPL-2.0

// The small ⓘ beside a type or a field. Its words are the node's own, from
// the schema the type's owner publishes; where the schema says nothing, no ⓘ.
import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { Disclosure } from "./Disclosure";
import { schemas as listSchemas, type Described, type Field } from "./api";
import { useChanged } from "./Changes";

/** The node's schemas by type, null until they are read; and why the last read failed, if it did. */
interface Published { known: Map<string, Described> | null; failed: string | null }
const UNREAD: Published = { known: null, failed: null };
const Schemas = createContext(UNREAD);

/** Reads every schema `node` publishes, once, for the ⓘ and the tabs inside. A read that fails keeps what is known. */
export function SchemasOf({ node, children }: { node: string; children: ReactNode }) {
  const [read, setRead] = useState({ node, ...UNREAD });
  const changed = useChanged((t) => t.endsWith(".schema"));
  // A late answer from the node left behind is dropped.
  const now = useRef(node);
  now.current = node;
  useEffect(() => {
    if (!node) return;
    listSchemas(node).then(
      (found) => ({ known: new Map(found.map((d) => [d.type, d])), failed: null }),
      (err) => ({ failed: String(err) }),
    ).then((answer) => {
      if (now.current === node) setRead((was) => ({ ...(was.node === node ? was : UNREAD), node, ...answer }));
    });
  }, [node, changed]);
  return <Schemas.Provider value={read.node === node ? read : UNREAD}>{children}</Schemas.Provider>;
}

/** Every schema the node publishes, as read last. */
export const useSchemas = () => useContext(Schemas);

/** What the schema of `type` says, if the node publishes one. */
export const useSchema = (type: string | undefined) => {
  const { known } = useSchemas();
  return type ? known?.get(type) : undefined;
};

function Bubble({ label, children }: { label: string; children: ReactNode }) {
  return <Disclosure kind="info" label={`About ${label}`} icon="i">{children}</Disclosure>;
}

/** What a field's schema says beyond its words: shape, unit, fact or measurement, choices. */
function facts(field: Field): string[] {
  return [
    field.shape,
    field.unit && `in ${field.unit}`,
    field.value,
    field.required ? "required" : "",
    field.choices.length ? `one of ${field.choices.join(", ")}` : "",
  ].filter(Boolean);
}

/** ⓘ for a type: its schema's description and class. */
export function TypeInfo({ type }: { type: string | undefined }) {
  const schema = useSchema(type);
  if (!schema?.description) return null;
  return (
    <Bubble label={type!}>
      <span className="mono what">{type}</span>
      <p>{schema.description}</p>
      {/* A namespace has no class: only a record type, whose name has dots, is intent or state. */}
      {schema.class && type!.includes(".") && <span className="mono facts">{schema.class}</span>}
    </Bubble>
  );
}

/** ⓘ for something that describes itself, such as one of `ouro verify`'s checks: its own words, none if it has none. */
export function SaidInfo({ what, said }: { what: string; said: string | undefined }) {
  if (!said) return null;
  return (
    <Bubble label={what}>
      <span className="mono what">{what}</span>
      <p>{said}</p>
    </Bubble>
  );
}

/** ⓘ for one field of a type, from the type's schema. */
export function FieldInfo({ type, field }: { type: string | undefined; field: string }) {
  const found = useSchema(type)?.fields.find((f) => f.name === field);
  if (!found?.description) return null;
  const said = facts(found);
  return (
    <Bubble label={field}>
      <span className="mono what">{field}</span>
      <p>{found.description}</p>
      {said.length > 0 && <span className="mono facts">{said.join(" · ")}</span>}
    </Bubble>
  );
}
