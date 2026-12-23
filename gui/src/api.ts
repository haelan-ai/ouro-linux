// SPDX-License-Identifier: MPL-2.0

// The backend's commands, typed as src-tauri/src/read.rs answers them. The
// screens hold no logic about nodes: they ask here and draw the answer.
//
// Each call to a node is a `Call`: the backend command and the `ouro`
// command that asks the node the same, defined together here and nowhere
// else. A Section shows the command of the call its data came from, so the
// command under a section can't drift from what the section shows.
import { invoke, type InvokeArgs } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useMemo, useState } from "react";
import { useChanged, useLiveness } from "./Changes";
import { INVESTIGATIONS } from "./investigation";

/** The command-line client, as it's installed. */
export const CLI = "ouro";

/** One call to a node, and the `ouro` command that makes the same call.
 *  Awaiting it runs it; each await asks again. */
export interface Call<T> extends Promise<T> {
  /** Its words after `ouro`, such as `["get", "network.Link.v1.configuration"]`. */
  command: string[];
  /** The node it asks; none for what is read on this computer. */
  node?: string;
  run(): Promise<T>;
}

/** The `ouro` command line of `call`, as typed. */
export const line = (call: Call<unknown>) => [CLI, ...call.command, ...(call.node ? ["--node", call.node] : [])].join(" ");

/** Reads that only look: the same one asked again while it runs shares its answer, so a screen drawing many boxes
 *  of one type asks the node once. */
const LOOKS = new Set(["conditions", "in_force", "layers", "lines", "records", "series", "shown", "text", "types"]);
const running = new Map<string, Promise<unknown>>();

/** Reads whose answer is kept until the node's live watch says the store changed: every screen and the sidebar share
 *  one count of each type per change, instead of each asking again. */
const KEPT = new Set(["types"]);
const kept = new Map<string, Promise<unknown>>();
// Any change, or a watch opened again (when anything may have changed unseen), forgets them.
void listen("store-changed", () => kept.clear());
void listen("store-live", () => kept.clear());

function call<T>(command: string[], node: string | undefined, backend: string, args?: InvokeArgs): Call<T> {
  const run = (): Promise<T> => {
    if (!LOOKS.has(backend)) return invoke<T>(backend, args);
    const key = `${backend} ${JSON.stringify(args ?? null)}`;
    const now = kept.get(key) ?? running.get(key);
    if (now) return now as Promise<T>;
    const asked = invoke<T>(backend, args).finally(() => running.delete(key));
    running.set(key, asked);
    if (KEPT.has(backend)) {
      kept.set(key, asked);
      // A failed read isn't kept: the next one asks again.
      asked.catch(() => { if (kept.get(key) === asked) kept.delete(key); });
    }
    return asked;
  };
  return {
    command, node, run,
    then: (ok, failed) => run().then(ok, failed),
    catch: (failed) => run().catch(failed),
    finally: (done) => run().finally(done),
    [Symbol.toStringTag]: "Call",
  };
}

export interface NodeInfo {
  /** Its full name, such as `haelan/rosey`: what every other call takes. */
  name: string;
  organization: string;
  serial: string;
  address: string | null;
  release: string | null;
}

export interface Condition {
  point: Target;
  namespace: string;
  name: string;
  status: boolean;
  reason: string;
  since: string;
  /** What its verdict was judged from, each as a link. */
  source: Target[];
}

/** What a link points to, as the store's one address reader reads it: a record (and maybe one of its fields), every
 *  record of a type, or a condition; `text` for a value that is no address, such as `kernel`. */
export interface Target {
  address: string;
  kind: "record" | "every" | "condition" | "text";
  namespace: string;
  type_name: string | null;
  id: string | null;
  field: string | null;
  name: string | null;
}

/** The publisher's statement keeps its direction even on a reverse lookup. */
export interface Relation {
  source: Target;
  field: string;
  role: "reference" | "cause" | "change" | "member";
  target: Target;
}

export type Operation = "get" | "describe" | "links" | "references" | "members" | "history" | "why";
type Reading = { kind: "value"; record: RecordInfo | null } | { kind: "page"; rows: Relation[]; next: string | null };

export interface TypeInfo {
  point: Target;
  namespace: string;
  type: string;
  records: number;
  /** The type as `ouro get` writes it: its version left out where it is the latest. */
  short: string;
  /** The same of its kind: namespace, kind and version. */
  kind: string;
}

/** A value as a record writes it: text, a list, or named values. */
export type Written = string | Written[] | { [name: string]: Written };

export interface RecordInfo {
  point: Target;
  id: string;
  /** Its address as `ouro get` writes it: no version where it's the latest, no ID where the type allows one record. */
  address: string;
  /** The ID as that address writes it; null where it names none, as a schema's. */
  named: string | null;
  version: number;
  /** Its fields in the order written, a list's items each a row. */
  fields: [string, string][];
  /** The whole record, nested as written; null for a type that holds text. */
  value: Written | null;
}

export const nodes = () => call<NodeInfo[]>(["node", "list"], undefined, "nodes");
export const locked = () => invoke<string | null>("locked");
/** Every condition the node holds. `ouro` prints them only inside the console. */
export const conditions = (node: string) => call<Condition[]>(["console"], node, "conditions", { node });
export const types = (node: string) => call<TypeInfo[]>(["get"], node, "types", { node });
/** The recent past of one record's measurements, as the node keeps it: `window`, and each field's points. */
export const series = (node: string, namespace: string, typeName: string, id: string) =>
  call<Written | null>(["get", `${typeName}.series/${id}`], node, "series", { node, namespace, typeName, id });

/** A collection ends in a literal star. Protect it and any punctuation
 *  in a record ID from expansion when the command is pasted into a shell. */
const argument = (s: string) => /^[a-zA-Z0-9_@%+=:,./-]+$/.test(s) ? s : `'${s.replace(/'/g, `'"'"'`)}'`;

export function navigate(node: string, operation: Operation, address: string, after: string | null = null, size = 16) {
  const limit = operation === "get" || operation === "describe" ? null : size;
  const command = ["navigate", operation, argument(address)];
  if (limit !== null) command.push("--limit", String(limit));
  if (after !== null) command.push("--after", argument(after));
  return call<Reading>(command, node, "navigate", { node, operation, address, after, limit });
}

/** A selection includes its node, operation and continuation. Discard
 *  superseded replies. A failed continuation replaces the old page with
 *  the refusal so a person can start again without mixing two readings. */
export function useNavigation(node: string, operation: Operation, point: Target | null, after: string | null = null, size = 16) {
  const address = point?.address;
  const query = useMemo(() => address ? navigate(node, operation, address, after, size) : null,
    [node, operation, address, after, size]);
  const changed = useChanged((type) => operation === "get" ? type === point?.type_name
    : operation === "describe" ? type.endsWith(".schema") : true, 2_000);
  const { live } = useLiveness();
  const [seen, setSeen] = useState<{ query: Call<Reading>; answer: Reading | null; error: string | null } | null>(null);
  useEffect(() => {
    if (!query || live === false) { setSeen(null); return; }
    let current = true;
    query.then((answer) => { if (current) setSeen({ query, answer, error: null }); })
      .catch((err) => { if (current) setSeen({ query, answer: null, error: why(err) }); });
    return () => { current = false; };
  }, [query, changed, live]);
  const visible = live !== false && seen?.query === query ? seen : null;
  const answer = visible?.answer;
  return {
    query,
    error: query && live === false ? "Disconnected. Waiting for the node." : visible?.error,
    pending: query && live !== false && !visible,
    record: answer?.kind === "value" ? answer.record : undefined,
    page: answer?.kind === "page" ? answer : undefined,
  };
}

export const records = (node: string, namespace: string, typeName: string) =>
  call<RecordInfo[]>(["get", typeName], node, "records", { node, namespace, typeName });
/** One record's whole text, sections and all; null if the node holds none. */
export const text = (node: string, namespace: string, typeName: string, id: string) =>
  call<string | null>(["get", `${typeName}/${id}`], node, "text", { node, namespace, typeName, id });

/** One thing a node's trust rests on, as `ouro verify` judges it. */
export interface Check {
  what: string;
  /** What the check is, in the cli's own words. */
  description: string;
  /** null when it couldn't be judged, such as a history the node doesn't certify. */
  holds: boolean | null;
  detail: string;
}

/** Every check `ouro verify` makes, or why the node couldn't be attested. */
export const verify = (node: string) => call<[Check[], string | null]>(["verify"], node, "verify", { node });

/** One namespace's config in force, as YAML documents. */
export const inForce = (node: string, namespace: string) => call<string>(["get", namespace, "-o", "yaml"], node, "in_force", { node, namespace });

export interface Field {
  name: string;
  shape: string;
  required: boolean;
  description: string;
  choices: string[];
  /** What its number counts, such as `bytes`; empty where the schema doesn't say. */
  unit: string;
  /** `fact` or `measurement`; empty where the schema doesn't say. */
  value: string;
  /** What its value names, where the schema marks it: a type, `record` or `condition`; empty where it names nothing. */
  link: string;
  /** The words to show in place of its name; empty where the schema gives none. */
  label: string;
  /** Whether a table of the type's records has a column for it. */
  shown: boolean;
  /** Its good values and its bad ones: commas between, `*` for any value; empty where the schema marks none. */
  good: string;
  bad: string;
}

/** A kind that takes config, from the schema its owner publishes. */
export interface Kind {
  namespace: string;
  type: string;
  description: string;
  fields: Field[];
}

export const kinds = (node: string) => invoke<Kind[]>("kinds", { node });

export interface Applied {
  applied: boolean;
  awaiting_publication: boolean;
  /** Each refusal: the document it names (empty for the whole apply), and why. */
  refusals: [string, string][];
}

/** Signs `text`, the whole of `namespace`'s config as edited from `base`, and applies it. */
export const apply = (node: string, namespace: string, base: string, text: string) =>
  call<Applied>(["apply", "--replace", "FILE"], node, "apply", { node, namespace, base, text });

/** A sealed, locked organization, and whether an enrolled YubiKey is plugged in. */
export interface Sealed {
  name: string;
  yubikey: number | null;
}

export const sealed = () => invoke<Sealed[]>("sealed");
/** Opens an organization with a YubiKey's PIN, or else its passphrase or recovery key. */
export const unlock = (name: string, secret: string) => call<void>(["unlock", "--organization", name], undefined, "unlock", { name, secret });

/** The plan stays in Rust. A null handle means the node is already at this configuration. */
export const revert = (node: string, change: number) =>
  call<{ text: string; handle: string | null }>(["config", "revert", String(change)], node, "prepare_revert", { node, change });
export const approveRevert = (node: string, change: number, handle: string) =>
  call<string>(["config", "revert", String(change), "--yes"], node, "approve_revert", { node, change, handle });
export const cancelRevert = (node: string, change: number, handle: string) =>
  invoke<void>("cancel_revert", { node, change, handle });

/** What approving an investigation's proposed fix would change on `node`, read against the config as it is now. */
export interface Review {
  action: string;
  edit: string;
  parent: string;
  changes: string[];
  anything: boolean;
  declined: boolean;
  handle: string | null;
}

/** The backend reviews any proposal by its record's address. */
const proposal = (investigation: string) => `${INVESTIGATIONS[0]}/${investigation}`;

export const review = (node: string, investigation: string) =>
  call<Review>(["operator", "agent", "apply", investigation.slice(0, 8)], node, "review", { node, address: proposal(investigation) });

/** Signs and applies exactly the fix `review` read: the ID of the document it set or removed. */
export const approve = (node: string, investigation: string, handle: string) =>
  call<string>(["operator", "agent", "apply", "--yes", investigation.slice(0, 8)], node, "approve", { node, address: proposal(investigation), handle });

/** The node acknowledges a stop on the active request. Its original answer reports completion. */
export const cancelInvestigation = (node: string, request: string) =>
  call<string>(["operator", "agent", "cancel", request], node, "cancel_investigation", { node, request });

/** The command reads the reply from stdin so the screen never echoes a draft. */
export interface QuestionTarget {
  request: string; investigation: string; agent: string; requester: string; question: string;
}

export const resumeClarification = (node: string, target: QuestionTarget, reply: string) =>
  call<Ticket>(["operator", "agent", "resume", target.request, "-"], node, "resume_clarification", { node, target, reply });

export const cancelClarification = (node: string, target: QuestionTarget) =>
  call<string>(["operator", "agent", "cancel", target.request, "--waiting"], node, "cancel_clarification", { node, target });

/** Decline a recorded proposal so the node refuses later approval. */
export const decline = (node: string, investigation: string, handle: string) =>
  call<string>(["operator", "agent", "decline", investigation.slice(0, 8)], node, "decline", { node, address: proposal(investigation), handle });

/** Closing the preview leaves the proposal open on the node. */
export const cancelReview = (node: string, investigation: string, handle: string) =>
  invoke<void>("cancel_review", { node, address: proposal(investigation), handle });

/** The backend holds the admission receipt. The address tells the watch
 *  when to read again. An address alone could identify a later request. */
export interface Ticket {
  readonly handle: string;
  readonly result: string;
  readonly id: string;
  readonly awaiting_publication: boolean;
}

export const pendingHistory = "The node accepted the request. History publication was pending at acceptance. Do not send it again.";

/** Submit once. Only reads use the returned ticket. */
export const intend = (node: string, kind: string, spec: [string, string][]) =>
  call<Ticket>(["apply", "FILE"], node, "intend", { node, kind, spec });

/** The command shows the current record at this address. The app also
 *  verifies that it still belongs to the admission in this window. */
export const report = (node: string, ticket: Ticket) =>
  call<RecordInfo>(["get", `${ticket.result}/${ticket.id}`], node, "report", { node, ticket });

/** Release local tracking. This cannot cancel a request at the node. */
export const forgetRequest = (node: string, ticket: Ticket) =>
  invoke<void>("forget_request", { node, ticket }).catch(() => {});

/** Never carry an answer across a disconnect or let a slow response
 *  overwrite a newer one. Reconnecting only repeats the receipt read. */
export function useReport(node: string, ticket: Ticket | null) {
  const changed = useChanged((type) => type === ticket?.result);
  const { live } = useLiveness();
  const [seen, setSeen] = useState<{
    node: string; ticket: Ticket; answer: RecordInfo | null; unavailable: string | null;
  } | null>(null);
  useEffect(() => {
    if (!ticket || live === false) {
      setSeen(null);
      return;
    }
    let current = true;
    report(node, ticket)
      .then((answer) => { if (current) setSeen({ node, ticket, answer, unavailable: null }); })
      .catch((err) => { if (current) setSeen({ node, ticket, answer: null, unavailable: why(err) }); });
    return () => { current = false; };
  }, [node, ticket, changed, live]);
  if (ticket && live === false) return { answer: null, unavailable: "Disconnected. Waiting to verify the answer." };
  return seen?.node === node && seen.ticket === ticket ? seen : { answer: null, unavailable: null };
}

/** A field a type's schema marks shown, in one record. */
export interface Shown {
  field: string;
  /** What to call it: the label its schema gives it, or its name. */
  called: string;
  value: string;
  /** Its values one by one, where it holds a list. */
  items: string[];
  /** A yes or no value: the field's name alone says it. */
  plain: boolean;
  /** Whether the value is the one the schema marks good, bad, or neither. */
  judged: boolean | null;
  /** What it counts up toward, where its schema marks a total: the total read as the field is, and both as numbers. */
  toward: { value: string; count: number; total: number } | null;
}

/** One record as its type's schema shows it. */
export interface Lined {
  id: string;
  /** What caused it, such as the document it reports on. */
  source: Target;
  shown: Shown[];
  progress: string | null;
}

/** One type a schema marks `line: <label>`: a line on the node's page for each record. */
export interface Lines {
  label: string;
  namespace: string;
  type: string;
  records: Lined[];
}

/** The node's page, as the console's Node tab shows it. `ouro` shows it only inside the console. */
export const lines = (node: string) => call<Lines[]>(["console"], node, "lines", { node });
/** Every record of one type, as the console's table of the type shows it. */
export const shown = (node: string, namespace: string, typeName: string) =>
  call<Lined[]>(["get", typeName], node, "shown", { node, namespace, typeName });

/** A type as its owner's schema describes it, of any class. */
export interface Described {
  namespace: string;
  /** The type described, such as `network.Link.v1.state`. */
  type: string;
  class: string;
  description: string;
  fields: Field[];
  /** Whether a person can chat through it: an intent whose schema says `chat`. */
  chat: boolean;
  /** The result type declared by a request. */
  result: string | null;
  /** The tab its records are on; empty where the schema names none. */
  tab: string;
  /** What one of its records is called; empty where the schema doesn't say. */
  label: string;
  /** For a config kind, the type that reports on its documents; empty where none does. */
  observed_by: string;
}
export const schemas = (node: string) => invoke<Described[]>("schemas", { node });

/** A language this Mac's speech recognizer hears without the network. */
export interface Language { id: string; name: string }
/** What one dictation heard so far, all of it; `last` once the recognizer is done. */
export interface Heard { dictation: number; text: string; last: boolean }
export interface DictationFailed { dictation: number; reason: string }

// Dictation runs on this computer, not the node: these are not node calls.
export const dictationLanguages = () => invoke<Language[]>("dictation_languages");
/** Starts a dictation at the microphone's sample rate; its events carry the number returned. */
export const dictationStart = (language: string | null, rate: number) => invoke<number>("dictation_start", { language, rate });
export const dictationHear = (samples: number[]) => invoke<void>("dictation_hear", { samples });
export const dictationStop = () => invoke<void>("dictation_stop");

/** A stamped release the organization keeps, by the name `ouro upgrade` takes. */
export interface Stamped { name: string; bytes: number; written: number }
/** Every stamped release `organization` keeps on this computer, newest first. */
export const stamped = (organization: string) => invoke<Stamped[]>("stamped", { organization });
/** Sends a stamped release; the node reboots into it and keeps it once it commits. Its steps come as `upgrade-step`, its end as `upgrade-done`. */
export const upgrade = (organization: string, node: string, release: string) =>
  call<void>(["upgrade", release], node, "upgrade", { organization, node, release });
/** One upgrade step reported by the shared host library (`host::upgrade::Step`). */
export type UpgradeStep =
  | { kind: "extension"; name: string; size: number }
  | { kind: "uploading"; sent: number; size: number }
  | { kind: "staged"; image: string }
  | { kind: "asked"; id: string }
  | { kind: "upgrade"; id: string; phase: string; step: string | null; slot: string | null; reason: string | null }
  | { kind: "try"; slot: string; phase: string; why: string[] };
export interface UpgradeStepped { node: string; step: UpgradeStep }
/** How it ended: the slot that committed or why not; the image pinned or why not. */
export interface UpgradeDone { node: string; committed: string | null; failed: string | null; pinned: string | null; not_pinned: string | null }

/** A release in its layers, as `ouro release show` reads it. */
export interface Named { name: string; hash: string }
export interface Program { name: string; grants: string[] }
/** A signing key by the sha256 of its certificate, and who here knows it. */
export interface Signer { key: string | null; by: string | null }
export interface Layers {
  base: { release: string; images: Named[]; pinned: Named[]; files: Named[]; programs: Program[] | null; signer: Signer };
  added: { name: string; root: string; programs: Program[] | null; files: Named[] }[];
  stamped: { authenticode: string; signer: Signer } | null;
}
/** The layers of a stamped release kept here, or with none named, of the release the node runs. */
export const layers = (organization: string, node: string, release: string | null) =>
  release === null
    ? call<Layers>(["release", "show"], node, "layers", { organization, node, release })
    : call<Layers>(["release", "show", release], undefined, "layers", { organization, node, release });

// Drills, played by the cli library's drill player (`ouro drill`). A drill
// is a file in the cli's home, `drills/`; the app ships none. The player
// plants ordinary signed changes on a node marked for practice. Neither the
// node nor the app keeps drill state: a drill is under way while the cli
// keeps its note on this computer, from its start until it's stopped. Nothing
// here names what a drill changes: the player never says.

/** A drill, as its file says it: its name, the words a person gives the operator, and its domain; or, for a file
 *  that doesn't read as a drill, why. */
export interface Drill { file: string; name: string; ask: string; domain: string; outside: boolean; refused: string | null }
/** The drills on this computer, and the folder they're kept in, as a person would name it. */
export interface Drills { folder: string; drills: Drill[] }

/** The one read a drill needs: whether the node holds the practice mark, where the mark goes (its namespace and
 *  kind, as the player names them), each condition that doesn't hold, as `<namespace>/<name>: <reason>`, and
 *  whether a drill is under way on it: this computer keeps the drill's note. */
export interface Practice { marked: boolean; namespace: string; mark: string; unmet: string[]; underWay: boolean; run: string | null; graded: boolean; gradeUnavailable: boolean; name: string | null; ask: string | null }
export type Attempt = { run: string; ticket: Ticket; published?: never }
  | { run: string; published: string; ticket?: never };
interface Mark { status: "pass" | "fail" | "pending" | "unscored"; text: string }
export interface Assessment { id: string; edit: string | null; parent: string | null; investigation: Mark; clarification: Mark | null; proposal: Mark; recovery: Mark; correction: Mark }

/** After a restart the signed admission is no longer in memory. Rust
 *  checks published reports against the local drill's history and question. */
export const resumeDrill = (node: string, run: string, result: string) =>
  call<RecordInfo | null>(["get", result], node, "resume_drill", { node, run });

export const gradeDrill = (node: string, attempt: Attempt) => {
  const { ticket, run } = attempt;
  const id = ticket ? ticket.id : attempt.published;
  const command = ["operator", "agent", "grade", id];
  return ticket
    ? call<Assessment>(command, node, "grade_drill", { node, ticket, run })
    : call<Assessment>(command, node, "grade_resumed", { node, id, run });
};

/** Why the player refused or stopped, in its own words, and which kind of refusal it was. */
export interface Refused {
  refused: "unmarked" | "unmet" | "doesnotfit" | "notstarted" | "refused" | "untaken" | "underway" | "nonote" | "notthisnode" | "failed";
  why: string;
}

/** What the player says as it goes: the way back first, then the drill once its change took, then what it waits
 *  for. Never what it changed. */
export type DrillSaid =
  | { said: "wayback"; command: string }
  | { said: "started"; name: string; ask: string; seed: number }
  | { said: "waiting"; shows: string }
  | { said: "puttingback" }
  | { said: "settling" }
  | { said: "unready" }
  | { said: "run"; command: string }
  | { said: "marking" };

/** What giving up would change (asked before anything is applied), or did. */
export type Given =
  | { stopped: "asking"; lines: [string, string][]; change: number; handle: string }
  | { stopped: "already"; change: number }
  | { stopped: "applied" };

/** A Rust `Result` as the backend sends it. */
type Answer<T> = { Ok: T } | { Err: Refused };
const settled = <T,>(a: Answer<T>): T => { if ("Err" in a) throw a.Err; return a.Ok; };

/** The drill files on this computer. */
export const drills = () => invoke<Drills>("drills");
/** Whether `node` is marked for practice, and what doesn't hold on it: the one read a drill needs. */
export const practice = (node: string) => invoke<Practice>("practice", { node });
/** Plants `file`'s drill, picked by `seed`, signed by the organization's signer, and settles once the trouble shows;
 *  a refusal rejects with a `Refused`. What it says on the way arrives as `drill-said` events. */
export const startDrill = (node: string, file: string, seed: number) =>
  invoke<Answer<null>>("drill_start", { node, file, seed }).then(settled);
/** Read the drill's original change and show the exact plan to restore it. */
export const stopDrill = (node: string) =>
  call<Answer<Given>>(["drill", "stop"], node, "prepare_drill_stop", { node }).then(settled);
export const approveDrillStop = (node: string, change: number, handle: string) =>
  call<Answer<Given>>(["drill", "stop", "--yes"], node, "approve_drill_stop", { node, change, handle }).then(settled);
export const cancelDrillStop = (node: string, change: number, handle: string) =>
  invoke<void>("cancel_drill_stop", { node, change, handle });
/** The words of a refusal or of a failed call, whichever `err` is. */
export const why = (err: unknown) => (typeof err === "object" && err !== null && "why" in err ? String((err as Refused).why) : String(err));
/** Stops the wait of a start or a stop under way: a start puts the config back. */
export const stopWaiting = () => invoke<void>("drill_wait_stop");
