// SPDX-License-Identifier: MPL-2.0

import { records } from "../api";
import { Assessment, AssessmentSummary, Followup, FollowupPhase, type OpenAssessment } from "../Assessment";
import { useLiveness } from "../Changes";
import { value } from "../fields";
import { TypeInfo, useSchema } from "../Info";
import { ASSESSMENT, FOLLOWUP, INVESTIGATIONS, MEASURED_FOLLOWUP, OPERATOR, followup, recentFollowups, recurrence } from "../investigation";
import { useCurrent, useReports } from "../reports";
import { Section } from "../Section";

interface Props {
  node: string; agent?: string; onOpen: OpenAssessment; onRecord?: OpenAssessment;
}

export function Assessments(props: Props) {
  return <>
    <Current {...props} />
    <Followups {...props} />
  </>;
}

function useFollowups(node: string, type: string) {
  const schema = useSchema(type);
  const seen = useCurrent(node, type, !!schema);
  return { type, schema, seen };
}

/** A saved observation may outlive an automatic agent's assessment.
 *  A read in progress or refused must not revive an older observation. */
function Followups({ node, agent, onRecord }: Props) {
  const reports = [useFollowups(node, MEASURED_FOLLOWUP), useFollowups(node, FOLLOWUP)]
    .filter(({ schema }) => schema);
  if (reports.some(({ seen }) => !seen || seen.refreshing)) return null;
  const failed = reports.filter(({ seen }) => seen?.error);
  const rows = failed.length ? [] : recentFollowups(reports.flatMap(({ seen }) => seen?.rows ?? []), agent);
  const types = failed.length ? failed.map(({ type }) => type) : [...new Set(rows.map((r) => r.point.type_name!))];
  if (!types.length) return null;
  const phase = agent && rows.length ? followup(rows[0])?.phase ?? "incomplete" : undefined;
  return <Section className="page wide assessments" from={types.map((type) => records(node, OPERATOR, type))}
    summary={phase && <>Latest follow-up <FollowupPhase phase={phase} /></>}>
    <span className="lbl">Latest follow-up{types.map((type) => <TypeInfo key={type} type={type} />)}</span>
    {failed.map(({ type, seen }) => <span key={type} className="error">{seen?.error}</span>)}
    {rows.map((record) => <Followup key={record.point.address} record={record} onRecord={onRecord} />)}
  </Section>;
}

/** No assessment section on older nodes or for agents without a watch.
 *  Read the linked investigations separately under the viewer's grants. */
function Current({ node, agent, onOpen, onRecord }: Props) {
  const schema = useSchema(ASSESSMENT);
  const incidents = schema?.fields.find((f) => f.name === "incidents")?.link;
  const onIncident = incidents && onRecord ? (id: string) => onRecord({ of: incidents, id }) : undefined;
  const { live } = useLiveness();
  const { assessments: seen, investigations } = useReports();
  const rows = seen?.rows.filter((r) => (!agent || agent === r.id) && value(r, "agent") === r.id) ?? [];
  const linked = rows.some((r) => value(r, "phase") === "assessed" && value(r, "investigation"));
  if (!schema || (live !== false && !seen?.error && !rows.length)) return null;
  const calls = [records(node, OPERATOR, ASSESSMENT)];
  if (linked) calls.push(records(node, OPERATOR, INVESTIGATIONS[0]));
  const single = agent && rows.length && recurrence(rows[0]) !== null ? rows[0] : undefined;
  return <Section className="page wide assessments" from={calls}
    summary={single && <AssessmentSummary record={single} />}>
    <span className="lbl">Current assessment<TypeInfo type={ASSESSMENT} /></span>
    {live === false && <span className="count">Disconnected. Current assessment unavailable.</span>}
    {seen?.error && <span className="error">{seen.error}</span>}
    {rows.map((record) => <Assessment key={record.id} record={record} investigations={investigations?.rows}
      onOpen={onOpen} onIncident={onIncident} />)}
  </Section>;
}
