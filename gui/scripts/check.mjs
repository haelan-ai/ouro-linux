// SPDX-License-Identifier: MPL-2.0

// The app's own rules, checked: `npm run check`. Each rule is in AGENTS.md;
// a rule broken here names the file and line and exits non-zero.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";

const root = new URL("../src/", import.meta.url).pathname;

/** Every .ts and .tsx file under `dir`. */
function sources(dir) {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return sources(path);
    return /\.tsx?$/.test(name) ? [path] : [];
  });
}

/** Each rule: what it forbids, where it is allowed, and why. */
const rules = [
  {
    forbids: /<(section|article|aside|nav|div)\b[^>]*className=["{`]+card(?! notice)/,
    except: ["Section.tsx"],
    why: "a card is a <Section from={call}>, so it shows the command of the call its data came from",
  },
  {
    forbids: /className=["{`]+cmd\b/,
    except: ["Section.tsx"],
    why: "a command is shown by <Cmd of={call}> or a Section's `from`; calls and their commands are defined in api.ts",
  },
  {
    forbids: /\btitle="[^"]*"/,
    except: [],
    why: "hover text is the node's data or a schema's description, never written by the app",
  },
  {
    forbids: /<Bubble\b/,
    except: ["Info.tsx"],
    why: "an ⓘ is <TypeInfo> or <FieldInfo>, from the schema",
  },
  {
    forbids: /\bsetInterval\(/,
    except: ["Changes.tsx"],
    why: "screens follow the node with useChanged, never by polling",
  },
];

let broken = 0;
for (const path of sources(root)) {
  const file = relative(root, path);
  const name = file.split("/").pop();
  readFileSync(path, "utf8").split("\n").forEach((line, i) => {
    if (/^\s*(\/\/|\*|\/\*)/.test(line)) return;
    for (const rule of rules) {
      if (rule.except.includes(name) || !rule.forbids.test(line)) continue;
      console.error(`src/${file}:${i + 1}: ${rule.why}\n    ${line.trim()}`);
      broken += 1;
    }
  });
}
if (broken > 0) {
  console.error(`${broken} broken`);
  process.exit(1);
}
await import("./investigations.mjs");
await import("./tabs.mjs");
await import("./unlock.mjs");
console.log("ok");
