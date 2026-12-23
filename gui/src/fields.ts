// SPDX-License-Identifier: MPL-2.0

// Reading a record's fields as the screens show them. No knowledge of any
// one type lives here: a field is found by the name the node wrote.
import type { RecordInfo } from "./api";

/** The first value written under `name`, if any. */
export const value = (record: RecordInfo, name: string) => record.fields.find(([n]) => n === name)?.[1];

/** Every value written under `name`, in order. */
export const values = (record: RecordInfo, name: string) => record.fields.filter(([n]) => n === name).map(([, v]) => v);

/** The items of the list written under `name`, each its named texts: none where it holds no list. */
export function items(record: RecordInfo, name: string): Record<string, string>[] {
  const all = record.value && typeof record.value === "object" && !Array.isArray(record.value) ? record.value[name] : undefined;
  if (!Array.isArray(all)) return [];
  return all.map((item) => item && typeof item === "object" && !Array.isArray(item)
    ? Object.fromEntries(Object.entries(item).filter((entry): entry is [string, string] => typeof entry[1] === "string"))
    : {});
}

/** How long since a time in seconds since 1970, in its largest unit: `3 h`. */
export function since(seconds: number): string {
  const s = Math.max(0, Math.floor(Date.now() / 1000 - seconds));
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min`;
  if (s < 86400) return `${Math.floor(s / 3600)} h`;
  return `${Math.floor(s / 86400)} d`;
}

/** A time the node wrote in seconds since 1970, as how long ago. */
export const ago = (seconds: number) => `${since(seconds)} ago`;

/** A time in seconds since 1970, in this computer's time zone. */
export const local = (seconds: number) =>
  new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });

/** A namespace may have several words. The kind starts with an uppercase letter. */
export function typeParts(type: string) {
  const words = type.split(".");
  const at = words.findIndex((word) => /^[A-Z]/.test(word));
  if (at < 1) return { namespace: type.replace(/\.schema$/, ""), kind: type, family: type };
  return { namespace: words.slice(0, at).join("."), kind: words[at], family: words.slice(0, at + 2).join(".") };
}

/** One typed instance. The storage ID of an unnamed record is implicit. */
export const recordAddress = (type: string, id: string) => id === "default" ? type : type + "/" + id;

/** The first slash starts the ID. A prefix length may include another. */
export function recordParts(address: string) {
  const match = /^(([a-z][a-zA-Z0-9]*(?:\.[a-z][a-zA-Z0-9]*)*)\.[A-Z][a-zA-Z0-9]*\.v[1-9][0-9]*(?:\.[a-z][a-zA-Z0-9]*)?)(?:\/([^#\s]+))?$/.exec(address);
  if (!match || match[3] === "*" || match[3] === "default") return;
  return { namespace: match[2], type: match[1], id: match[3] ?? "default" };
}

/** A name the node writes, as words: `StaticRoute` is `static route`, `last-seen` is `last seen`. */
export const words = (name: string) => name.replace(/([a-z0-9])([A-Z])/g, "$1 $2").replace(/-/g, " ").toLowerCase();

/** `one` as English writes more than one of it. */
export const several = (one: string) =>
  /(s|x|z|ch|sh)$/.test(one) ? `${one}es` : /[^aeiou]y$/.test(one) ? `${one.slice(0, -1)}ies` : `${one}s`;

/** A count of `one`: `1 record`, `2 records`. */
export const plural = (n: number, one: string) => `${n.toLocaleString()} ${n === 1 ? one : several(one)}`;

/** Words at the head of a column or a part. */
export const heading = (said: string) => said.charAt(0).toUpperCase() + said.slice(1);

/** An address's kind and name as a person reads it: `network.Link.v1.configuration/eth0` is `Link eth0`. */
export function named(address: string): string {
  const cut = address.indexOf("/");
  const type = cut < 0 ? address : address.slice(0, cut);
  const { kind } = typeParts(type);
  return cut < 0 ? kind : `${kind} ${address.slice(cut + 1)}`;
}
