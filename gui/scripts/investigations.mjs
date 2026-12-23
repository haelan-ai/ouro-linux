// SPDX-License-Identifier: MPL-2.0

// Check what the two screens show with the same React components they
// use in the window. No desktop process, network listener or node.
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { createServer } from "vite";

const vite = await createServer({
  configFile: false,
  server: { middlewareMode: true, watch: null, hmr: false },
  optimizeDeps: { noDiscovery: true },
});
try {
  // Render the real dock with records already available. No effect or
  // dropdown event should be needed to open the only chat agent.
  {
    globalThis.window = { crypto: globalThis.crypto };
    mockIPC((command) => assert.fail(`Unexpected command ${command}`), { shouldMockEvents: true });
    try {
      const { Directory, agentChoice, visit } = await vite.ssrLoadModule("/src/agents.ts");
      const { Answers } = await vite.ssrLoadModule("/src/reports.tsx");
      const { OperatorDock } = await vite.ssrLoadModule("/src/OperatorDock.tsx");
      const dock = (agents, visible = true, rows = []) => renderToStaticMarkup(
        createElement(Directory.Provider, { value: { agents, failed: null } },
          createElement(Answers.Provider, { value: { rows } },
            createElement(OperatorDock, { node: "example/node", visible }))));
      const only = { name: "operator", automatic: true, chat: true, fixes: 8 };
      const solitary = dock([only]);
      assert.doesNotMatch(solitary, /Select an agent|<select/);
      assert.match(solitary, /<strong[^>]*>operator<.*Investigations.*8 proposed.*<div class="dock-conversation">/);
      const running = { id: "q.1", fields: [["agent", "operator"], ["phase", "running"], ["activity", "Collecting evidence"]] };
      assert.match(dock([only], true, [running]), /Collecting evidence.*<div class="dock-conversation">/);
      assert.doesNotMatch(dock([only], false), /dock-conversation/);
      assert.match(dock(null), /Reading agents/);
      assert.match(dock([{ ...only, chat: false }]), /No agent accepts chat/);
      const second = { ...only, name: "second", automatic: false };
      const multiple = dock([second, only]);
      assert.match(multiple, /<select.*<option value="operator" selected="">operator<.*class="dock-conversation"/);
      const visited = visit([only.name], second.name);
      assert.deepEqual(visited, ["second", "operator"]);
      assert.equal(agentChoice([only, { ...second }], visited[0], true).selected.name, "second");
      assert.deepEqual(visit(visited, only.name), ["operator", "second"]);
      assert.equal(agentChoice([only], visited[0], true).selected, only);
      assert.equal(agentChoice([{ ...second, chat: false }, only], visited[0], true).selected, only);
    } finally {
      clearMocks();
      delete globalThis.window;
    }
  }
  {
    const { revise, unsaved } = await vite.ssrLoadModule("/src/conversation.ts");
    // A second chat can ask the very same thing before the first receipt arrives.
    const first = { text: "Clock status?", before: 0, ticket: null };
    const second = { ...first };
    const ticket = { id: "first" };
    let writing = revise(new Map(), "one", { taking: first }).next;
    writing = revise(writing, "two", { taking: second }).next;
    writing = revise(writing, "one", { draft: "Follow up" }).next;
    const admitted = { ...first, ticket };
    writing = revise(writing, "one", { taking: admitted }, first).next;
    assert.deepEqual(writing.get("one"), { draft: "Follow up", taking: admitted });
    assert.equal(writing.get("two").taking, second);
    assert.deepEqual(unsaved("two", writing, []), ["two", "one"]);
    assert.deepEqual(unsaved("two", writing, [{ id: "one" }]), ["two"]);
    assert.equal(revise(writing, "one", { draft: "More" }).release, undefined);
    const done = revise(writing, "one", { taking: null }, admitted);
    assert.equal(done.release, ticket);
    assert.equal(done.next.get("one").draft, "Follow up");
    assert.equal(revise(done.next, "one", { draft: "" }).next.has("one"), false);
    for (const current of [writing, new Map()]) {
      const late = revise(current, "two", { taking: admitted }, first);
      assert.equal(late.release, ticket);
      assert.equal(late.next, current);
    }
  }
  const { answersFor, runningRequests, openSelection, selectedRun, INVESTIGATIONS } = await vite.ssrLoadModule("/src/investigation.ts");
  const { ActiveRequest, Marks, Progress } = await vite.ssrLoadModule("/src/Steps.tsx");
  const pass = { status: "pass", text: "Pass" };
  const fail = { status: "fail", text: "Fail · protected setting removed" };
  const pending = { status: "pending", text: "Pending · awaiting approval" };
  const preview = { edit: "edit", parent: "before" };
  const grade = { id: "run", ...preview, investigation: pass, proposal: pass, recovery: pending, correction: pending };
  const marks = (props = {}) => renderToStaticMarkup(createElement(Marks, {
    grade, investigation: grade.id, preview, ...props,
  }));
  assert.match(marks(), /Investigation.*Pass.*Proposal.*Pass.*Recovery.*Pending/);
  const question = { ...grade, edit: null, parent: null, clarification: { status: "pending", text: "Human review · Which owner?" } };
  const review = marks({ grade: question, preview: null });
  assert.match(review, /Investigation.*Pass.*Clarification.*Which owner.*Yes.*No.*This view only/);
  assert.doesNotMatch(review, /Proposal|Recovery|Correction|Approve/);
  assert.doesNotMatch(marks({ grade: question, preview: null, investigation: "other" }), /Which owner|Yes/);
  assert.doesNotMatch(marks({ grade: { ...question, clarification: fail }, preview: null }), /Yes|This view only/);
  assert.match(marks({ grade: { ...grade, proposal: fail } }), /Proposal.*Fail.*protected setting/);
  assert.match(marks({ grade: { ...grade, parent: null, recovery: pass, correction: { status: "fail", text: "Fail · workaround applied" } } }), /Recovery.*Pass.*Correction.*Fail.*workaround/);
  assert.match(marks({ grade: { ...grade, parent: null, correction: pass } }), /Recovery.*Pending.*Correction.*Pass/);
  assert.match(marks({ preview: undefined }), /Investigation.*Pass.*Recovery.*Pending/);
  assert.doesNotMatch(marks({ investigation: "another", preview: undefined }), /Pass|Pending/);
  for (const changed of [{ investigation: "another" }, { preview: { ...preview, edit: "different" } }, { preview: { ...preview, parent: "another" } }, { preview: null }]) {
    assert.doesNotMatch(marks(changed), /Pass|Pending/);
  }
  const report = (id, fields, steps = []) => ({ id, fields: Object.entries(fields), value: { steps } });
  {
    const { Assessment, AssessmentSummary } = await vite.ssrLoadModule("/src/Assessment.tsx");
    const { waiting } = await vite.ssrLoadModule("/src/investigation.ts");
    const agent = "observer";
    const assessment = { agent, phase: "assessed", investigation: "saved", unmet: "garden/watered", unmet_count: "1" };
    const findings = { agent, start: "unready", outcome: "removal", hypothesis: "A blocked valve <west>.", reason: "Remove the override." };
    const saved = report("saved", findings);
    const show = (fields = {}, investigations = [saved]) => renderToStaticMarkup(createElement(Assessment, {
      record: report(agent, { ...assessment, ...fields }), investigations,
    }));
    assert.match(show(), /observer.*assessed.*garden\/watered.*View investigation.*Model hypothesis.*&lt;west&gt;.*Proposed change.*Remove the override/);
    assert.doesNotMatch(show(), /Approve|Decline|Stop investigation/);
    const rows = (extra = {}) => [report(agent, { ...assessment, ...extra })];
    assert.equal(waiting(saved, rows()), true);
    assert.equal(waiting(saved, undefined), false);
    assert.equal(waiting(saved, []), false);
    for (const changed of [{ phase: "ready" }, { agent: "other" }, { investigation: "saved2" },
      { unmet_count: undefined }, { unmet_count: "2" }, { unmet_count: "0" }, { unmet: "" }]) {
      assert.equal(waiting(saved, rows(changed)), false);
      assert.doesNotMatch(show(changed), /View investigation|blocked valve|Remove the override/);
    }
    assert.equal(waiting(report("saved", { ...findings, declined: "yes" }), rows()), false);
    for (const start of ["chat", "request", undefined]) {
      assert.equal(waiting(report("other", { ...findings, start }), undefined), true);
    }
    for (const runs of [[], [report("saved2", findings)], [report("saved", { ...findings, agent: "other" })],
      [report("saved", { ...findings, start: "request" })]]) {
      assert.match(show({}, runs), /Investigation unavailable/);
      assert.doesNotMatch(show({}, runs), /View investigation|blocked valve|Remove the override/);
    }
    for (const phase of ["unknown", "ready", "unready", "investigating", "failed"]) {
      assert.doesNotMatch(show({ phase }), /View investigation|blocked valve|Remove the override/);
    }
    assert.match(show({ phase: "investigating", request: "q.1" }), /View request/);
    assert.doesNotMatch(show({ phase: "ready", request: "q.1" }), /View request/);
    assert.equal(show({ agent: "other" }), "");
    const ended = (fields) => show({}, [report("saved", { ...findings, ...fields })]);
    assert.match(ended({ declined: "yes" }), /Proposal declined/);
    assert.doesNotMatch(ended({ declined: "yes" }), /Proposed change|Remove the override/);
    assert.doesNotMatch(ended({ hypothesis: "" }), /Remove the override/);
    assert.match(ended({ outcome: "gave-up", reason: "Window full" }), /Investigation stopped.*Window full/);
    assert.match(ended({ outcome: "answer", answer: "Tank empty" }), /Agent finding.*Tank empty/);
    assert.match(ended({ outcome: "nothing", reason: "Fault cleared" }), /Agent finding.*Fault cleared/);

    // A ready node can still have a current investigation of repeated failures.
    const now = Math.floor(Date.now() / 1000);
    const pattern = ({ incidents = ["start", "middle", "latest"], ...fields } = {}) => {
      const row = report(agent, {
        agent, phase: "assessed", investigation: "saved", unmet_count: "0", recurring: "garden/watered",
        incident_count: "3", window: "3600", expires: String(now + 300), trend: "recurring", ...fields,
      });
      row.fields.push(...incidents.map((id) => ["incidents", id]));
      return row;
    };
    const warning = (record, investigations = [saved]) => renderToStaticMarkup(createElement(Assessment, {
      record, investigations, onIncident: () => {},
    }));
    const summary = (record) => renderToStaticMarkup(createElement(AssessmentSummary, { record }));
    const repair = (fields = {}) => report(agent, {
      agent, phase: "unready", unmet: "garden/watered", unmet_count: "1", evidence: "awaiting",
      input: "garden.Flow.v1.state/west/1#flowing", target: "garden.Valve.v1.configuration/west",
      revision: "18446744073709551615", ...fields,
    });
    assert.match(summary(rows()[0]), /Current assessment.*assessed/);
    assert.match(summary(repair()), /Current assessment.*awaiting evidence/);
    assert.match(warning(repair()), /unready.*garden\/watered.*Waiting for a fresh observation.*Valve.*revision 18446744073709551615.*Flow.*flowing/);
    const received = repair({ evidence: "reported", observation: "9007199254740993" });
    assert.match(summary(received), /awaiting recovery/);
    assert.match(warning(received), /Observation 9007199254740993 succeeded.*Waiting for the condition/);
    assert.doesNotMatch(warning(received), /verified|View investigation|Proposed change/);
    const observed = { phase: "investigating", request: "q.2" };
    assert.match(warning(repair({ ...observed, evidence: "failure", observation: "7" })), /View request.*Observation 7 confirmed the failure/);
    const missing = repair({ ...observed, evidence: "missing" });
    assert.match(summary(missing), /missing evidence/);
    assert.match(warning(missing), /View request.*required observation or condition report is missing.*unverified/);
    assert.doesNotMatch(warning(missing), /confirmed the failure|Proposed change/);
    const unconfirmed = (fields = {}) => {
      const row = repair({ phase: "ready", unmet_count: "0", evidence: "missing", ...fields });
      row.fields = row.fields.filter(([name]) => name !== "unmet");
      return row;
    };
    assert.match(summary(unconfirmed()), /ready · unverified/);
    assert.match(warning(unconfirmed({ request: "q.3" })), /ready.*View request.*confirming observation is missing.*unverified/);
    assert.doesNotMatch(warning(unconfirmed()), /Unmet|View request|Proposed change|confirmed the failure/);
    for (const change of [
      { unmet_count: "1" }, { investigation: "saved" }, { input: "garden.Flow.v1.state/west" },
      { observation: "1" }, { evidence: "awaiting" }, { evidence: "reported", observation: "1" },
    ]) assert.match(warning(unconfirmed(change)), /Repair evidence incomplete/);
    for (const change of [
      { evidence: "unexpected" }, { evidence: "reported" }, { evidence: "failure", observation: "0" },
      { evidence: "missing", observation: "1" }, { revision: "18446744073709551616" }, { revision: "01" },
      { input: undefined }, { input: "other.Flow.v1.state/west#flowing" }, { target: undefined },
      { unmet_count: "2" }, { phase: "assessed", investigation: "saved" },
    ]) {
      const partial = repair(change);
      assert.equal(waiting(saved, [partial]), false);
      assert.match(warning(partial), /Repair evidence incomplete/);
      assert.doesNotMatch(warning(partial), /View investigation|confirmed the failure|Proposed change|revision|flowing/);
      assert.doesNotMatch(summary(partial), /awaiting evidence|awaiting recovery|missing evidence/);
    }
    const duplicate = repair();
    duplicate.fields.push(["revision", "2"]);
    assert.match(warning(duplicate), /Repair evidence incomplete/);
    assert.equal(waiting(saved, [repair({ phase: "assessed", evidence: "missing", investigation: "saved" })]), true);
    assert.equal(waiting(saved, [pattern()]), true);
    const ready = warning(pattern());
    assert.match(ready, /ready now.*assessed.*View investigation.*garden\/watered.*failed at least 3 times in the last hour/);
    assert.match(ready, /Incident records.*<button[^>]*>start<.*middle.*latest.*Model hypothesis.*Proposed change/);
    assert.doesNotMatch(ready, /Unmet|longer|closer|Approve|Decline/);
    assert.match(warning(pattern({ trend: "longer", window: "900" })), /last 15 minutes.*last three failures lasted progressively longer/);
    assert.match(warning(pattern({ trend: "closer" })), /last three failures started closer together/);
    assert.match(warning(pattern({ trend: "both" })), /closer together and lasted progressively longer/);
    const running = pattern({ phase: "investigating", request: "q.1" });
    assert.match(warning(running), /ready now.*investigating.*View request/);
    assert.doesNotMatch(warning(running), /View investigation|Proposed change/);
    assert.match(warning(pattern({ phase: "failed" })), /ready now.*Investigation failed/);
    for (const change of [
      { incidents: [] }, { incidents: ["start", "middle"] }, { incidents: ["start", "start", "latest"] },
      { incident_count: "4" }, { recurring: undefined }, { unmet_count: "1", unmet: "garden/watered" },
      { incidents: ["first", "*", "last"] }, { recurring: "node/ready" }, { incident: "open" },
      { expires: String(now) }, { expires: undefined }, { window: "0" }, { trend: "unknown" },
    ]) {
      const partial = pattern(change);
      assert.equal(waiting(saved, [partial]), false);
      assert.match(warning(partial), /incomplete or expired/);
      assert.doesNotMatch(warning(partial), /View investigation|failed at least|blocked valve|Proposed change/);
    }
    for (const run of [report("other", findings), report("saved", { ...findings, agent: "different" }),
      report("saved", { ...findings, declined: "yes" })]) {
      assert.equal(waiting(run, [pattern()]), false);
      assert.doesNotMatch(warning(pattern(), [run]), /Proposed change|Remove the override/);
    }
  }
  {
    const { Followup } = await vite.ssrLoadModule("/src/Assessment.tsx");
    const { FOLLOWUP, MEASURED_FOLLOWUP, recentFollowups } = await vite.ssrLoadModule("/src/investigation.ts");
    const id = "a".repeat(64);
    const observed = (changes = {}, type = FOLLOWUP) => ({ ...report(id, {
      agent: "gardener", investigation: `${INVESTIGATIONS[0]}/${id}`, change: "b".repeat(64),
      target: "garden.Valve.v1.configuration/west", origin: "recovery", source: "history.Change.v1.state/24",
      condition_count: "1", conditions: "garden/watered", started: "1740000000",
      window: "3600", phase: "quiet", elapsed: "3600", ...changes,
    }), point: { type_name: type, id, address: id === "default" ? type : `${type}/${id}` } });
    const measured = (changes) => observed(changes, MEASURED_FOLLOWUP);
    const show = (record) => renderToStaticMarkup(createElement(Followup, { record, onRecord: () => {} }));
    const quiet = observed();
    assert.match(show(quiet), /gardener.*quiet.*Valve.*View record.*After recovery.*garden\/watered.*No failure observed for 1 hour/);
    assert.doesNotMatch(show(quiet), /Approve|Decline|Proposed change|fixed|success/i);
    assert.match(show(observed({ target: "garden.Valve.v1.configuration/west/1" })), /west\/1.*No failure observed/);
    const observing = observed({ phase: "observing", origin: "recurrence" });
    observing.fields = observing.fields.filter(([name]) => name !== "elapsed");
    assert.match(show(observing), /observing.*After preventive change.*Observation window of 1 hour/);
    assert.doesNotMatch(show(observing), /No failure observed/);
    const returned = observed({ phase: "returned", elapsed: "120", condition_count: "2", failed: "garden/drained" });
    returned.fields.push(["conditions", "garden/drained"]);
    assert.match(show(returned), /returned.*garden\/watered.*garden\/drained.*failed again after 2 minutes/);
    assert.match(show(observed({ phase: "unknown", elapsed: "30" })), /unknown.*Observation interrupted.*at least 30 seconds/);
    assert.doesNotMatch(show(observed({ phase: "unknown" })), /No failure observed|quiet/);
    assert.doesNotMatch(show(observed({ phase: "unknown", elapsed: "0" })), /at least|No failure observed/);
    for (const change of [
      { investigation: `${INVESTIGATIONS[0]}/${"c".repeat(64)}` }, { target: undefined }, { change: "" },
      { origin: undefined }, { phase: "observing" }, { condition_count: "2" }, { conditions: "node/ready" },
      { phase: "returned" }, { phase: "returned", failed: "garden/watered" }, { source: undefined },
      { source: "history.Change.v1.state/0" }, { phase: "returned", failed: "garden/missing" }, { failed: "garden/watered" },
      { window: "0" }, { window: "4294967296", elapsed: "4294967296" }, { phase: "complete" },
      { started: "" }, { elapsed: "3599" }, { elapsed: undefined }, { elapsed: "3601" },
    ]) {
      assert.match(show(observed(change)), /Follow-up evidence incomplete/);
      assert.doesNotMatch(show(observed(change)), /No failure observed|failed again|View record/);
    }
    const duplicate = observed({ condition_count: "2" });
    duplicate.fields.push(["conditions", "garden/watered"]);
    assert.match(show(duplicate), /Follow-up evidence incomplete/);
    const input = "garden.Flow.v1.state/west/1#flowing";
    const evidence = { input, revision: "18446744073709551615" };
    const pending = measured({ ...evidence, phase: "observing" });
    pending.fields = pending.fields.filter(([name]) => name !== "elapsed");
    assert.match(show(pending), /observing.*revision 18446744073709551615.*Flow.*flowing.*Waiting for a fresh observation/);
    pending.fields.push(["first", "15"]);
    assert.match(show(pending), /Observation 15 received.*next independent observation/);
    assert.doesNotMatch(show(pending), /Observation window|verified/);
    const verified = { ...evidence, phase: "verified", elapsed: "3700",
      first: "9007199254740992", confirmation: "9007199254740993" };
    assert.match(show(measured(verified)), /verified.*Verified by observations 9007199254740992 and 9007199254740993/);
    assert.match(show(measured({ ...verified, elapsed: "0" })), /Verified by observations/);
    assert.match(show(measured({ ...evidence, phase: "unknown", elapsed: "3700" })), /Observation interrupted/);
    assert.match(show(measured({ ...evidence, phase: "returned", elapsed: "3700", failed: "garden/watered" })), /failed again/);
    assert.match(show(observed(verified)), /Follow-up evidence incomplete/);
    assert.match(show(measured({})), /Follow-up evidence incomplete/);
    const ambiguous = measured({ ...verified, condition_count: "2" });
    ambiguous.fields.push(["conditions", "garden/wet"]);
    assert.match(show(ambiguous), /Follow-up evidence incomplete/);
    for (const change of [
      { ...evidence }, { phase: "verified" }, { ...evidence, phase: "verified", first: "1" },
      { ...evidence, phase: "verified", confirmation: "2" },
    ]) assert.match(show(measured(change)), /Follow-up evidence incomplete/);
    for (const change of [
      { phase: "unknown" }, { origin: "recurrence" },
      { revision: "0" }, { first: "01" }, { confirmation: "18446744073709551616" },
      { confirmation: verified.first }, { confirmation: "1" }, { elapsed: "-1" },
      { input: "garden.Flow.v1.state/#flowing" }, { input: "garden.Flow.v1.state/west" },
      { input: "garden.Flow.v1.state/default#flowing" }, { input: "garden/garden.Flow.v1.state/west#flowing" },
      { input: "garden.Flow.v1.state/*#flowing" }, { input: "other.Flow.v1.state/west#flowing" },
      { input: "garden/other.Flow.v1.state/west#flowing" }, { input: "garden.Flow.v1.state/west#foo#bar" },
    ]) assert.match(show(measured({ ...verified, ...change })), /Follow-up evidence incomplete/);
    for (const name of ["input", "first", "confirmation", "revision"]) {
      const repeated = measured(verified);
      repeated.fields.push([name, verified[name]]);
      assert.match(show(repeated), /Follow-up evidence incomplete/);
    }
    // A higher history number still wins if the clock went backward.
    const latest = measured({ ...verified, started: "1739990000", source: "history.Change.v1.state/25" });
    const partial = measured({ started: "1739990000", source: "history.Change.v1.state/25", condition_count: "2" });
    const other = observed({ agent: "other" });
    const newer = observed({ source: "history.Change.v1.state/26" });
    assert.deepEqual(recentFollowups([quiet, other, latest]), [latest, other]);
    assert.deepEqual(recentFollowups([latest, other, newer], "gardener"), [newer]);
    for (const record of [quiet, latest]) {
      let opened;
      const card = Followup({ record, onRecord: (target) => { opened = target; } });
      const header = card.props.children[0];
      header.props.children.find((child) => child.type === "button").props.onClick();
      assert.deepEqual(opened, { id, point: record.point });
    }
    assert.deepEqual(recentFollowups([partial, other, quiet]), [partial, other]);
    assert.deepEqual(recentFollowups([quiet, other, partial], "gardener"), [partial]);
    assert.deepEqual(recentFollowups([quiet, other], "absent"), []);
  }
  {
    const { Reply } = await vite.ssrLoadModule("/src/Reply.tsx");
    const { CLARIFICATION, linkedQuestions, questionId, continuation } =
      await vite.ssrLoadModule("/src/investigation.ts");
    const owner = { agent: "gardener", requester: "alice" };
    const parent = INVESTIGATIONS[0] + "/parent";
    const answer = report("q.1", {
      ...owner, outcome: "answer", phase: "done", investigation: parent, clarification: CLARIFICATION + "/q.1",
    });
    const episode = report("parent", { ...owner, outcome: "answer" });
    const question = (id, extra = {}) => report(id, {
      ...owner, investigation: parent, question: "Which crop?", context: "Bed 1 <west>", phase: "waiting", ...extra,
    });
    const savedQuestion = question("q.1");
    const all = [
      question("q.10", { investigation: parent + "2" }), question("q.1", { agent: "other" }),
      question("q.1", { requester: "bob" }), question("q.1", { question: "" }), savedQuestion,
    ];
    assert.equal(questionId(answer), "q.1");
    const selected = { kind: "request", id: answer.id };
    const followed = selectedRun(selected, [answer], null, [episode]);
    assert.equal(followed.question, answer.id);
    const kept = { kind: "investigation", id: episode.id, question: followed.question };
    assert.equal(selectedRun(kept, [], null, [episode]).question, answer.id);
    const terminal = report(answer.id, { ...Object.fromEntries(answer.fields), clarification: "" });
    assert.equal(selectedRun(selected, [terminal], null, [episode]).question, null);
    assert.deepEqual(linkedQuestions(all, episode), [savedQuestion]);
    assert.deepEqual(linkedQuestions([...all, question("q.2")], answer, true), [savedQuestion]);
    assert.deepEqual(linkedQuestions(all, episode, true), []);
    assert.equal(questionId(report("q.1", { ...Object.fromEntries(answer.fields), phase: "failed" })), undefined);
    assert.equal(questionId(report("q.1", { ...Object.fromEntries(answer.fields), clarification: CLARIFICATION + "/q.10" })), undefined);
    assert.deepEqual(linkedQuestions(all, report("parent", { ...owner, outcome: "proposal" })), []);
    const draw = (record) => renderToStaticMarkup(createElement(Reply, { record }));
    const waiting = draw(savedQuestion);
    assert.match(waiting, /Which crop\?.*textarea.*disabled="".*Reply and resume.*Cancel question/s);
    assert.match(waiting, /Request and prior dialogue.*q\.1.*Bed 1 &lt;west&gt;/s);
    assert.doesNotMatch(waiting, /Approve|Decline|Stop investigation/);
    const resolution = "operator.Ask.v1.action/reply.2";
    const resumed = question("q.1", { phase: "resumed", resolution, response: "Basil" });
    assert.equal(continuation(resumed), "reply.2");
    assert.match(draw(resumed), /Basil.*View continuation/);
    const closed = question("q.1", { phase: "cancelled" });
    assert.match(draw(closed), /Question cancelled/);
    for (const record of [closed, resumed, question("q.1", { resolution }),
      question("q.1", { phase: "resumed", resolution: resolution + "/extra" })]) {
      assert.doesNotMatch(draw(record), /textarea|Reply and resume|Cancel question/);
    }
  }

  const render = (of) => renderToStaticMarkup(createElement(Progress, { of }));
  const running = { text: "Check the route", phase: "running" };
  const first = report("first", { ...running, activity: "Queued" });
  const withControl = (fields) => renderToStaticMarkup(createElement(Progress, {
    of: report("first", fields), stop: createElement("button", null, "Stop investigation"),
  }));
  assert.doesNotMatch(withControl(running), /Stop investigation/);
  assert.match(withControl({ ...running, cancellable: "yes" }), /Stop investigation/);
  assert.doesNotMatch(withControl({ phase: "done", cancellable: "yes" }), /Stop investigation/);
  const cancellation = "operator.Cancel.v1.action/5";
  assert.match(withControl({ ...running, cancellation }), /Stopping investigation/);
  const cancelledView = withControl({ phase: "failed", cancellation, reason: "Cancelled by Alice" });
  assert.match(cancelledView, /Investigation stopped.*Cancelled by Alice/);
  assert.doesNotMatch(cancelledView, /Stop investigation|Request failed/);

  const next = report("next", running);
  const old = report("previous", { ask: running.text });
  const saved = report("result", { ask: running.text });
  const list = [old, saved];
  const request = { kind: "request", id: first.id };
  const tracked = { ...request, ticket: { id: first.id } };

  // Opening Agents from a resumed drill pins the matching public ID.
  const reopened = openSelection({ id: "", published: first.id });
  assert.deepEqual(reopened, request);
  assert.equal(selectedRun(reopened, [next, first], null, list, old).answer, first);
  assert.deepEqual(openSelection({ id: "", published: next.id, ticket: tracked.ticket }), tracked);

  // An earlier answer for the same question must never take the pane.
  assert.equal(selectedRun(null, [first], null, list, old).answer, first);
  assert.equal(selectedRun(request, [next, first], null, list, old).answer, first);
  assert.equal(selectedRun(request, [next], null, list, old).picked, undefined);
  // A disconnected watch and an unverifiable ticket both hide the answer,
  // even when the list reports a result under the same address.
  assert.equal(selectedRun(request, null, null, list, old).answer, undefined);
  assert.equal(selectedRun(tracked, [first], null, list, old).answer, undefined);
  assert.equal(selectedRun(tracked, [first], next, list, old).answer, undefined);
  assert.equal(selectedRun(tracked, [first], first, list, old).picked, undefined);
  assert.match(render(first), /Queued.*No steps reported/);
  assert.match(render(next), /Activity not reported/);

  // Practice keeps context in its footer. The same prompt acknowledgment
  // appears in the status line there and in the Agents detail pane.
  const prompt = (processed, total, extra = {}) => report(first.id, {
    ...running, activity: "Processing prompt", prompt_processed: processed, prompt_total: total,
    context_used: "5411", context_capacity: "25312", ...extra,
  });
  const loading = prompt("3200", "5412");
  const practice = renderToStaticMarkup(createElement(Progress, { of: loading, inlineContext: false }));
  for (const view of [practice, render(loading)]) {
    assert.match(view, /Processing prompt.*role="progressbar".*aria-valuenow="3200".*aria-valuemax="5412".*3,200 of 5,412 tokens/);
  }
  assert.match(render(loading), /5,411 of 25,312 tokens/);
  assert.doesNotMatch(practice, /context-ring/);
  assert.match(render(prompt("64", "128")), /64 of 128 tokens/);
  for (const pair of [["", "10"], ["5", undefined], ["11", "10"], ["-1", "10"], ["0", "0"], ["10", "10"], ["1", "9007199254740992"]]) {
    assert.doesNotMatch(render(prompt(...pair)), /progressbar/);
  }
  for (const phase of ["done", "failed"]) {
    assert.doesNotMatch(render(prompt("64", "128", { phase })), /progressbar|Processing prompt/);
  }

  // Two successive revisions of the same request may go from full to
  // nearly empty. A later request must never inherit either measurement.
  const usage = (used, capacity, extra = {}) => render(report(first.id, {
    ...running, context_used: used, context_capacity: capacity, ...extra,
  }));
  assert.doesNotMatch(usage("16384", "16384"), /<meter|role="tooltip"/);
  assert.match(usage("16384", "16384"), /16,384 of 16,384 tokens.*stroke-dasharray="100 100"/);
  assert.match(usage("4096", "16384", { context_retries: "1" }), /4,096 of 16,384 tokens.*1 retry.*stroke-dasharray="25 100"/);
  assert.match(usage("0", "32768"), /0 of 32,768 tokens.*stroke-dasharray="0 100"/);
  assert.match(usage("15", "30", { phase: "failed" }), /Last context sample/);
  assert.match(render(next), /Context usage unavailable/);
  assert.doesNotMatch(renderToStaticMarkup(createElement(Progress, { of: first, inlineContext: false })), /context-ring/);
  for (const pair of [["", "10"], ["5", undefined], ["11", "10"], ["-1", "10"], ["0", "0"]]) {
    assert.match(usage(...pair), /Context usage unavailable/);
    assert.doesNotMatch(usage(...pair), /tokens|<meter/);
  }

  const call = JSON.stringify({ name: "get", arguments: { id: "link" } });
  const steps = [
    { call: "changes", answer: "one change", thought: "private" },
    { call: "list", answer: "one address" },
  ];
  const active = render(report(first.id, { ...running, activity: "Checking", call }, steps));
  assert.match(active, /Checking.*get link.*2 steps reported/);
  assert.match(active, /details open="".*one address.*one change/);
  assert.doesNotMatch(active, /private/);

  const ended = { phase: "done", investigation: `${INVESTIGATIONS[0]}/${saved.id}`, outcome: "gave-up", reason: "Compaction failed" };
  const stopped = report(first.id, { ...ended, activity: "Checking", call }, steps);
  assert.match(render(stopped), /Investigation stopped.*Compaction failed/);
  assert.doesNotMatch(render(stopped), /Checking|get link/);
  assert.equal(selectedRun(tracked, [first], stopped, [old], old).picked, undefined);
  assert.equal(selectedRun(tracked, [first], stopped, list, old).picked, saved);
  const failed = report(first.id, { ...ended, phase: "failed" });
  assert.match(render(failed), /Request failed/);
  assert.equal(selectedRun(request, [failed], null, list, old).picked, undefined);

  // The assessment may not name a request yet. Public IDs distinguish
  // identical prompts, including a second one waiting to run.
  {
    const fields = { ...running, agent: "operator" };
    const queued = report("q.1", { ...fields, activity: "Queued" });
    const address = "time.Sync.v1.configuration";
    const reading = report("q.2", { ...fields, activity: "Collecting evidence", cancellable: "yes",
      call: JSON.stringify({ name: "get", parameters: { address }, investigator: "source" }) }, steps);
    const working = report("q.3", { ...fields, activity: "Processing prompt",
      prompt_processed: "3200", prompt_total: "5412" }, steps);
    const others = [report("q.4", { ...fields, agent: "other" }), report("q.5", running),
      report("q.6", { ...fields, phase: "done" }), report("q.7", { ...fields, phase: "failed" }),
      report("q.8", { agent: "operator" }), report("", fields)];
    const rows = [queued, ...others, reading, working];
    const dock = (rows) => runningRequests(answersFor(rows, "operator"));
    assert.deepEqual(dock(rows), [reading, working, queued]);
    assert.equal(answersFor(undefined, "operator"), null);
    assert.deepEqual(dock(undefined), []);
    assert.deepEqual(dock(others), []);
    const draw = (of) => renderToStaticMarkup(createElement(ActiveRequest, { of, onOpen: () => {} }));
    const activity = draw(reading);
    assert.match(activity, /Check the route.*View request.*Collecting evidence.*get time.Sync.v1.configuration.*2 steps reported/);
    assert.doesNotMatch(activity, /Stop investigation|one address|one change|private|source|Last |context-ring/);
    assert.match(draw(working), /Processing prompt.*3,200 of 5,412 tokens.*2 steps reported.*Last .*list/);
    assert.match(draw(queued), /Queued/);
    assert.doesNotMatch(draw(queued), /steps reported|list|prompt-count/);
    const long = "x".repeat(256);
    const details = draw(report("q.9", { ...fields, text: `Inspect <${long}>`, call: `get ${long}` }));
    assert.ok(details.includes(`title="Inspect &lt;${long}&gt;"`));
    assert.ok(details.includes(`title="get ${long}"`));
    const selection = openSelection({ of: fields.agent, id: "", published: reading.id });
    assert.equal(selectedRun(selection, answersFor(rows, fields.agent), null, list, old).answer, reading);
  }
} finally {
  await vite.close();
}
