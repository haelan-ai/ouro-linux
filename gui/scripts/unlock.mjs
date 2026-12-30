// SPDX-License-Identifier: MPL-2.0

// Check that a locked organization can be chosen and opened while none of
// its nodes can be seen. No desktop process, network listener or node.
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
  const { inView, organizationsOf } = await vite.ssrLoadModule("/src/App.tsx");
  const { Nodes } = await vite.ssrLoadModule("/src/screens/Nodes.tsx");

  const shut = { name: "garden", yubikey: null };
  assert.deepEqual(organizationsOf([], [shut]), ["garden"]);
  assert.deepEqual(organizationsOf([{ organization: "lab" }, { organization: "lab" }], [shut]), ["lab", "garden"]);

  // Locking or unlocking the one in view keeps it in view.
  const bench = { organization: "lab", name: "lab/bench" };
  const roses = { organization: "garden", name: "garden/roses" };
  const ferns = { organization: "garden", name: "garden/ferns" };
  assert.deepEqual(inView([], [shut], { organization: "", node: "" }), { organization: "garden", node: "" });
  assert.deepEqual(inView([bench], [shut], { organization: "garden", node: roses.name }), { organization: "garden", node: "" });
  assert.deepEqual(inView([bench, roses], [], { organization: "garden", node: "" }), { organization: "garden", node: roses.name });
  assert.deepEqual(inView([ferns, roses], [], { organization: "garden", node: roses.name }), { organization: "garden", node: roses.name });

  const draw = (locked) => renderToStaticMarkup(createElement(Nodes, { organization: "garden", nodes: [], locked, onRefresh() {} }));
  assert.match(draw(shut), /ouro unlock --organization garden.*placeholder="Passphrase or recovery key".*Unlock/s);
  assert.match(draw({ ...shut, yubikey: 1234 }), /placeholder="PIN for YubiKey 1234"/);
  assert.doesNotMatch(draw(shut), /No nodes are filed yet/);
  assert.match(draw(undefined), /No nodes are filed yet/);
} finally {
  clearMocks();
  delete globalThis.window;
  await vite.close();
}
