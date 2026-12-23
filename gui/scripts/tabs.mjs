// SPDX-License-Identifier: MPL-2.0

// Check that a tab comes from a node's schemas alone: the plugin here is
// invented, and nothing in the app names a type of it. No desktop
// process, network listener or node.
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
  globalThis.window = { crypto: globalThis.crypto };
  mockIPC((command) => assert.fail(`Unexpected command ${command}`), { shouldMockEvents: true });
  const { tabsOf, called } = await vite.ssrLoadModule("/src/tabs.ts");
  const { Reports } = await vite.ssrLoadModule("/src/screens/Tab.tsx");
  const field = (name, marks = {}) => ({
    name, shape: "text", required: false, description: "", choices: [], unit: "", value: "", link: "",
    label: "", shown: true, good: "", bad: "", ...marks,
  });
  const type = (name, marks = {}) => ({
    namespace: name.split(".")[0], type: name, class: "state", description: "", fields: [], chat: false,
    result: null, tab: "", label: "", observed_by: "", ...marks,
  });

  // A config kind asks for a tab. What reports on its documents and the
  // state beside them follow; a request and state alone ask for none.
  const vent = type("garden.Vent.v1.state", {
    tab: "Garden", label: "vent",
    fields: [
      field("vent"), field("propped", { shape: "bool", label: "propped" }),
      field("phase", { choices: ["wide-open", "shut"], good: "wide-open", bad: "shut" }),
      field("turns-left", { label: "turns to go" }), field("blocked", { shape: "list", bad: "*" }),
      field("why", { bad: "*" }), field("serial", { shown: false }),
    ],
  });
  const policy = type("garden.AirPolicy.v1.configuration", { class: "intent", tab: "Garden", observed_by: vent.type });
  const tank = type("garden.WaterTank.v1.state", { tab: "Garden" });
  const open = type("garden.Open.v1.action", { class: "intent, kept 1 h", tab: "Garden" });
  const disk = type("lab.Disk.v1.state", { tab: "Hardware" });
  const tabs = (...all) => tabsOf(new Map(all.map((d) => [d.type, d])));
  assert.deepEqual(tabs(disk, tank, open, vent, policy), [{ name: "Garden", kinds: [policy], reports: [vent], beside: [tank] }]);
  assert.deepEqual(tabs(disk, tank, open, vent), []);
  assert.deepEqual(tabs(policy, tank), [{ name: "Garden", kinds: [policy], reports: [], beside: [tank] }]);
  assert.equal(called(vent), "vent");
  assert.equal(called(policy), "air policy");

  // Its table: a column for each field its schema shows, under the words
  // the schema gives it.
  const shown = (name, value, marks = {}) => ({
    field: name, called: name, value, items: [value], plain: false, judged: null, toward: null, ...marks,
  });
  const row = (id, ...fields) => ({ id, source: { address: "garden.AirPolicy.v1.configuration/day" }, shown: fields, progress: null });
  const draw = (rows, of = vent) => renderToStaticMarkup(createElement(Reports, { type: of, rows }));
  assert.match(draw([]), /Vents.*No vents yet\./);
  const north = row("7f3a", shown("vent", "north wall"), shown("propped", "true", { plain: true }),
    shown("phase", "wide-open", { judged: true }), shown("turns-left", "0"));
  const south = row("81c0", shown("vent", "south wall"), shown("propped", "false", { plain: true }),
    shown("phase", "shut", { judged: false }), shown("blocked", "leaves,a nest", { judged: false, items: ["leaves", "a nest"] }),
    shown("why", "the hinge is stuck", { judged: false }));
  const drawn = draw([north, south, { ...south, id: "93d2" }]);
  // Each cell's words, with `|` where one part of it ends and the next begins.
  const cells = (html, tag) => [...html.matchAll(new RegExp(`<${tag}(?: [^>]*)?>(.*?)</${tag}>`, "g"))]
    .map((m) => m[1].split(/<[^>]*>/).filter(Boolean).join("|"));
  assert.deepEqual(cells(drawn, "th"), ["Vent", "Phase", "Turns to go"]);
  assert.deepEqual(cells(drawn, "td").slice(0, 6),
    ["north wall| · propped", "wide open", "0", "south wall", "shut", "—|leaves|a nest"]);
  assert.match(drawn, /<tr title="the hinge is stuck">/);
  assert.equal(drawn.match(/<p class="error">the hinge is stuck<\/p>/g).length, 2);
  assert.doesNotMatch(drawn, /7f3a|serial/);
  // Without a field that names it, a record goes by its ID.
  assert.match(draw([north], { ...vent, label: "" }), /<td>7f3a/);
} finally {
  clearMocks();
  delete globalThis.window;
  await vite.close();
}
