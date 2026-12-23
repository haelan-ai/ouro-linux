// SPDX-License-Identifier: MPL-2.0

import type { RecordInfo, Ticket } from "./api";
import type { Open } from "./open";
import { recordParts, value, values } from "./fields";

export const OPERATOR = "operator";
export const ASKED = "operator.Ask.v1.result";
export const ASSESSMENT = "operator.Assessment.v1.state";
export const FOLLOWUP = "operator.Followup.v1.state";
export const MEASURED_FOLLOWUP = "operator.Followup.v2.state";
export const INVESTIGATIONS = ["operator.Investigation.v1.state"] as const;
export const LOOKING = "running";

/** A missing read is different from a live report with no requests. */
export function answersFor(rows: RecordInfo[] | undefined, agent: string) {
  return rows?.filter((row) => single(row)("agent") === agent) ?? null;
}

/** A request can be running before the assessment names it, or without
 *  any assessment at all. Keep queued requests behind active work. */
export function runningRequests(answers: RecordInfo[] | null) {
  if (!answers) return [];
  const queued = (row: RecordInfo) => Number(value(row, "activity") === "Queued");
  return answers.filter((r) => r.id && single(r)("phase") === LOOKING)
    .sort((a, b) => queued(a) - queued(b));
}

/** The outcomes that change the config, and so wait on a person's signature. */
export const FIXES = ["proposal", "removal"];
export const declined = (investigation: RecordInfo) => value(investigation, "declined") === "yes";

const single = (record: RecordInfo) => (name: string) => {
  const items = values(record, name);
  return items.length === 1 ? items[0] : undefined;
};
const individual = (name: string) => name !== "node/ready" && /^[^/\s]+\/[^/\s]+$/.test(name);
// A record revision can exceed Number.MAX_SAFE_INTEGER. Keep its exact spelling.
const positive = (text?: string): text is string =>
  !!text && /^[1-9][0-9]{0,19}$/.test(text) && BigInt(text) <= 0xffffffffffffffffn;
// A clock adjustment cannot change which signed edit came later.
const changeNumber = (record: RecordInfo) => {
  const source = single(record)("source");
  const change = source && recordParts(source);
  const number = change && change.type === "history.Change.v1.state" ? change.id : undefined;
  return positive(number) ? BigInt(number) : undefined;
};

const startedAt = (record: RecordInfo) => {
  const text = single(record)("started");
  const seconds = Number(text);
  if (seconds > 0 && Number.isSafeInteger(seconds) && String(seconds) === text &&
      Number.isFinite(new Date(seconds * 1000).getTime())) return seconds;
};

/** One exact state field. Record IDs can themselves contain slashes. */
function stateInput(input: string, condition?: string) {
  const [address, field, ...rest] = input.split("#");
  const record = recordParts(address);
  return record?.type.endsWith(".state") && (!condition || condition.split("/")[0] === record.namespace)
    && !!field && /^[a-zA-Z0-9_.-]+$/.test(field) && !rest.length;
}

const configuration = (target: string) => recordParts(target)?.type.endsWith(".configuration");

/** The assessment describes why the operator is waiting or asking again.
 *  A missing link can hide the evidence without hiding the current phase. */
export function repairEvidence(record: RecordInfo) {
  const fields = ["evidence", "target", "input", "revision", "observation"];
  if (!record.fields.some(([name]) => fields.includes(name))) return;
  const one = single(record);
  const evidence = one("evidence");
  const target = one("target");
  const input = one("input");
  const revision = one("revision");
  const observation = one("observation");
  const phase = one("phase");
  if (!target || !configuration(target) || !input || !positive(revision) ||
      (evidence !== "awaiting" && evidence !== "reported" && evidence !== "failure" && evidence !== "missing")) return null;
  if (evidence === "reported" || evidence === "failure") {
    if (!positive(observation)) return null;
  } else if (values(record, "observation").length) return null;
  // A missing second observation can prompt an inquiry on a ready node.
  // Such a request cannot publish an outage proposal.
  if (phase === "ready") {
    if (evidence !== "missing" || one("unmet_count") !== "0" || values(record, "unmet").length ||
        values(record, "investigation").length || recurrence(record) !== undefined || !stateInput(input)) return null;
  } else {
    const condition = one("unmet");
    if (!condition || !individual(condition) || one("unmet_count") !== "1" || !stateInput(input, condition)) return null;
    if (evidence === "awaiting" || evidence === "reported") {
      if (phase !== "unready" || values(record, "investigation").length || values(record, "request").length) return null;
    } else if (!["unready", "investigating", "failed", "assessed"].includes(phase ?? "")) return null;
  }
  return { evidence, target, input, revision, observation, awaitingConfirmation: phase === "ready" } as const;
}

/** A completed observation belongs to one applied change. The desktop
 *  never infers an outcome from its clock or from current readiness. */
export function followup(record: RecordInfo) {
  const one = single(record);
  const full = /^[0-9a-f]{64}$/;
  const agent = one("agent");
  const target = one("target");
  const phase = one("phase");
  const origin = one("origin");
  const conditions = values(record, "conditions");
  const started = startedAt(record);
  const window = Number(one("window"));
  if (!agent || !target || !configuration(target) || !changeNumber(record) ||
      (origin === "recurrence" && conditions.length !== 1) ||
      !full.test(record.id) || one("investigation") !== `${INVESTIGATIONS[0]}/${record.id}` ||
      !full.test(one("change") ?? "") || (origin !== "recovery" && origin !== "recurrence") ||
      !conditions.length || one("condition_count") !== String(conditions.length) ||
      new Set(conditions).size !== conditions.length || !conditions.every(individual) ||
      !started || !Number.isInteger(window) || window <= 0 || window > 0xffffffff ||
      one("window") !== String(window)) return;
  const failed = one("failed");
  if (phase === "returned" ? !failed || !conditions.includes(failed) : values(record, "failed").length > 0) return;
  let evidence: { input: string; revision: string; first?: string; confirmation?: string } | undefined;
  const fields = ["input", "revision", "first", "confirmation"];
  if (record.point.type_name === MEASURED_FOLLOWUP) {
    const input = one("input");
    const revision = one("revision");
    const first = one("first");
    const confirmation = one("confirmation");
    if (origin !== "recovery" || conditions.length !== 1 || phase === "quiet" ||
        !input || !stateInput(input, conditions[0]) || !positive(revision) ||
        (values(record, "first").length && !positive(first))) return;
    if (phase === "verified") {
      if (!first || !positive(confirmation) || BigInt(confirmation) <= BigInt(first)) return;
    } else if (values(record, "confirmation").length) return;
    evidence = { input, revision, first, confirmation };
  } else if (record.point.type_name !== FOLLOWUP || record.fields.some(([name]) => fields.includes(name))) return;
  const observation = { agent, target, origin, conditions, started, window, evidence };
  if (phase === "observing") {
    if (!values(record, "elapsed").length) return { ...observation, phase } as const;
    return;
  }
  const elapsed = Number(one("elapsed"));
  if (!Number.isSafeInteger(elapsed) || elapsed < 0 || one("elapsed") !== String(elapsed)) return;
  if (!evidence && elapsed > window) return;
  if ((phase === "verified" && evidence) || (phase === "returned" && (evidence || elapsed < window)) ||
      phase === "unknown" || (phase === "quiet" && elapsed === window)) {
    return { ...observation, phase, elapsed, failed } as const;
  }
}

/** Select before checking the outcome. A newer, partly hidden report
 *  must not bring an earlier quiet interval back into view. */
export function recentFollowups(rows: RecordInfo[], agent?: string) {
  const latest = new Map<string, RecordInfo>();
  const order = (r: RecordInfo) => changeNumber(r) ?? 0x10000000000000000n;
  for (const row of rows) {
    const name = single(row)("agent");
    if (!name || (agent && name !== agent)) continue;
    const previous = latest.get(name);
    if (!previous || order(row) > order(previous)) latest.set(name, row);
  }
  return [...latest.values()];
}

/** The node identifies the trend. A reader can lose some of its links.
 *  Return null for an incomplete or expired pattern, undefined when the
 *  assessment concerns only present conditions. */
export function recurrence(record: RecordInfo) {
  const fields = ["recurring", "incidents", "incident_count", "window", "trend", "expires"];
  if (!record.fields.some(([name]) => fields.includes(name))) return;
  const one = single(record);
  const condition = one("recurring");
  const incidents = values(record, "incidents");
  const seconds = Number(one("window"));
  const expires = Number(one("expires"));
  const trend = one("trend");
  if (!["investigating", "assessed", "failed"].includes(one("phase") ?? "") ||
      !condition || !individual(condition) ||
      one("unmet_count") !== "0" || values(record, "unmet").length || values(record, "incident").length ||
      incidents.length < 3 || incidents.length > 16 || one("incident_count") !== String(incidents.length) ||
      new Set(incidents).size !== incidents.length || incidents.some((id) => !/^[A-Za-z0-9._-]+$/.test(id)) ||
      !Number.isSafeInteger(seconds) || seconds <= 0 ||
      !Number.isSafeInteger(expires) || expires <= Date.now() / 1000 ||
      !trend || !["recurring", "longer", "closer", "both"].includes(trend)) return null;
  return { condition, incidents, seconds, trend };
}

/** A current proposal requires all failed conditions or the complete
 *  pattern named by this agent's assessment. */
export function namesFinding(record: RecordInfo, investigation: RecordInfo) {
  if (!record.id || record.id !== value(record, "agent") || value(record, "phase") !== "assessed" ||
      !investigation.id || value(record, "investigation") !== investigation.id ||
      value(investigation, "agent") !== record.id || value(investigation, "start") !== "unready" ||
      repairEvidence(record) === null) return false;
  const pattern = recurrence(record);
  if (pattern !== undefined) return pattern !== null;
  const unmet = values(record, "unmet");
  return unmet.length > 0 && new Set(unmet).size === unmet.length && unmet.every(Boolean) &&
    value(record, "unmet_count") === String(unmet.length);
}

export function waiting(investigation: RecordInfo, assessments: RecordInfo[] | undefined) {
  return FIXES.includes(value(investigation, "outcome") ?? "") && !declined(investigation) &&
    (value(investigation, "start") !== "unready" || !!assessments?.some((r) => namesFinding(r, investigation)));
}

/** A result and the investigation it eventually names have different identities.
 *  Only a question submitted in this window has a receipt here. */
export type Selection =
  | { kind: "request"; id: string; ticket?: Ticket }
  // A followed result pins its question. Selecting the saved investigation
  // directly also works when the original result has expired.
  | { kind: "investigation"; id: string; question?: string | null };

/** A recovered request opens by public ID. A receipt always takes precedence. */
export function openSelection({ id, ticket, published }: Pick<Open, "id" | "ticket" | "published">): Selection | null {
  if (ticket) return { kind: "request", id: ticket.id, ticket };
  if (published) return { kind: "request", id: published };
  return id ? { kind: "investigation", id } : null;
}

/** A failed request may name a saved run. Its failure remains the answer. */
export function investigationOf(answer: RecordInfo): string | undefined {
  if (value(answer, "phase") !== "done") return;
  const path = value(answer, "investigation")?.split("/");
  if (path?.length === 2 && path[0] === INVESTIGATIONS[0] && path[1]) return path[1];
}

/** A receipt can only be followed through a verified report. The public list
 *  is for browsing, even if it contains the same address and question. */
function selectedAnswer(
  selection: Selection | null, answers: RecordInfo[] | null, verified: RecordInfo | null,
): RecordInfo | undefined {
  if (!selection) return answers?.find((a) => value(a, "phase") === LOOKING);
  if (selection.kind === "investigation") return;
  if (selection.ticket) return verified?.id === selection.id ? verified : undefined;
  return answers?.find((a) => a.id === selection.id);
}

/** A saved investigation can arrive before its answer, or afterwards.
 *  Keep showing the selected request until the two records agree. */
export function selectedRun(
  selection: Selection | null, answers: RecordInfo[] | null, verified: RecordInfo | null,
  investigations: RecordInfo[] | null, fallback?: RecordInfo,
) {
  const answer = selectedAnswer(selection, answers, verified);
  const following = selection?.kind === "request" || !!answer;
  const id = answer ? investigationOf(answer) : selection?.kind === "investigation" ? selection.id : undefined;
  const picked = id ? investigations?.find((r) => r.id === id)
    : !selection && answers && !answer ? fallback : undefined;
  const question = answer ? questionId(answer) ?? null
    : selection?.kind === "investigation" ? selection.question : undefined;
  return { answer, following, picked, question };
}

export const CLARIFICATION = "operator.Clarification.v1.state";

/** A cited answer is only resumable when it explicitly names its own question. */
export function questionId(answer: RecordInfo): string | undefined {
  if (investigationOf(answer) && value(answer, "outcome") === "answer" &&
      value(answer, "clarification") === `${CLARIFICATION}/${answer.id}`) return answer.id;
}

/** Bind by the entire investigation address, agent and requester. A selected
 *  result additionally requires its exact request ID. No matching on prose. */
export function linkedQuestions(records: RecordInfo[], record: RecordInfo, result = false) {
  const id = result ? investigationOf(record) : record.id;
  const request = result ? questionId(record) : undefined;
  const agent = value(record, "agent");
  const requester = value(record, "requester");
  if (!id || !agent || !requester || value(record, "outcome") !== "answer" || (result && !request)) return [];
  return records.filter((r) => r.id && (!result || request === r.id) &&
    value(r, "agent") === agent && value(r, "requester") === requester &&
    value(r, "investigation") === `${INVESTIGATIONS[0]}/${id}` && value(r, "question")?.trim());
}

export function awaitingReply(record: RecordInfo) {
  return value(record, "phase") === "waiting" && value(record, "resolution") === undefined;
}

/** Only a published reply action identifies a continuation for public browsing. */
export function continuation(record: RecordInfo) {
  if (value(record, "phase") !== "resumed") return;
  const action = recordParts(value(record, "resolution") ?? "");
  if (action?.type === "operator.Ask.v1.action" && !action.id.includes("/")) return action.id;
}
