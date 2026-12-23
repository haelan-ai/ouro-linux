// SPDX-License-Identifier: MPL-2.0

// The config editor: YAML with its keys, values and comments told apart,
// and completions from the schemas the node publishes, so what it offers is
// always what the node's owners take. Nothing here knows any one kind.
import { useEffect, useRef } from "react";
import {
  acceptCompletion, autocompletion, completionKeymap, completionStatus, CompletionContext, startCompletion,
  type Completion, type CompletionResult,
} from "@codemirror/autocomplete";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { yaml } from "@codemirror/lang-yaml";
import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { EditorView, highlightActiveLine, hoverTooltip, keymap, lineNumbers, placeholder } from "@codemirror/view";
import { tags as t } from "@lezer/highlight";
import type { Field, Kind } from "./api";

const colors = HighlightStyle.define([
  { tag: [t.propertyName, t.definition(t.propertyName)], color: "#f3d79a" },
  { tag: [t.string, t.special(t.string)], color: "#a9e3c9" },
  { tag: [t.number, t.integer, t.float], color: "#a9c1ff" },
  { tag: [t.bool, t.null, t.atom, t.keyword], color: "#e8a6d8" },
  { tag: [t.comment, t.lineComment], color: "#8d919b", fontStyle: "italic" },
  { tag: [t.meta, t.processingInstruction], color: "#E0A63E" },
  { tag: [t.punctuation, t.separator, t.squareBracket, t.brace], color: "#a3a7b0" },
]);

const theme = EditorView.theme(
  {
    "&": { color: "#e6e7ea", backgroundColor: "#111215", fontSize: "13px", height: "100%" },
    ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "1.6" },
    ".cm-content": { caretColor: "#E0A63E", padding: "10px 0" },
    ".cm-gutters": { backgroundColor: "#111215", color: "#5d616b", border: "none" },
    ".cm-activeLine": { backgroundColor: "#1a1b20" },
    ".cm-activeLineGutter": { backgroundColor: "#1a1b20", color: "#a3a7b0" },
    "&.cm-focused .cm-cursor": { borderLeftColor: "#E0A63E" },
    "&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection": { backgroundColor: "#3a3220 !important" },
    ".cm-placeholder": { color: "#8d919b" },
    ".cm-tooltip": { backgroundColor: "#1c1e23", border: "1px solid #33363e", borderRadius: "8px" },
    ".cm-tooltip-autocomplete > ul > li": { fontFamily: "var(--mono)", padding: "3px 10px" },
    ".cm-tooltip-autocomplete > ul > li[aria-selected]": { backgroundColor: "#2a2518", color: "#f3d79a" },
    ".cm-completionDetail": { color: "#8d919b", fontStyle: "normal", marginLeft: "10px" },
    ".bubble-in": { maxWidth: "320px", padding: "10px 12px", fontFamily: "var(--sans)", fontSize: "13px", color: "#e6e7ea" },
    ".bubble-in p": { margin: "4px 0 6px", lineHeight: "1.45" },
    ".bubble-in .what": { fontFamily: "var(--mono)", fontSize: "12px", color: "#f3d79a" },
    ".bubble-in .facts": { fontFamily: "var(--mono)", fontSize: "11px", color: "#8d919b" },
    ".cm-completionInfo": { maxWidth: "320px", padding: "8px 10px", fontFamily: "var(--sans)", color: "#c9ccd3" },
  },
  { dark: true },
);

/** The document the cursor is in: the lines between the `---` around it. */
function documentAt(lines: string[], at: number): { from: number; to: number } {
  let from = at;
  while (from > 0 && lines[from - 1].trim() !== "---") from--;
  let to = at;
  while (to < lines.length - 1 && lines[to + 1].trim() !== "---") to++;
  return { from, to };
}

/** The type a document names in its `api:`: `<namespace>.<kind>.<version>`, and `.<facet>` for a facet. */
function typeOf(lines: string[]): string | null {
  const api: Record<string, string> = {};
  let inside = false;
  for (const line of lines) {
    if (/^\S/.test(line)) inside = line.startsWith("api:");
    const field = inside && line.match(/^\s+(namespace|kind|version|facet):\s*(\S+)/);
    if (field) api[field[1]] = field[2];
  }
  if (!api.namespace || !api.kind || !api.version) return null;
  return [api.namespace, api.kind, api.version, ...(api.facet ? [api.facet] : [])].join(".");
}

/** The top-level key a line falls under: `api` or `spec`. */
function sectionOf(lines: string[], line: number): string | null {
  for (let i = line; i >= 0; i--) {
    const top = lines[i].match(/^(\w[\w-]*):/);
    if (top) return top[1];
  }
  return null;
}

const describe = (field: Field) =>
  [field.required ? "required" : "", field.description].filter(Boolean).join(". ") || undefined;

/** What the schema says of the key under the pointer, as the ⓘ shows it
 *  elsewhere: a spec field's words, or a kind's. */
function explain(kinds: () => Kind[]) {
  return hoverTooltip((view, pos) => {
    const doc = view.state.doc;
    const line = doc.lineAt(pos);
    const found = line.text.match(/^(\s*)([\w-]+):\s*(\S*)/);
    if (!found) return null;
    const [, indent, key, value] = found;
    const start = line.from + indent.length;
    if (pos < start || pos > start + key.length + 2 + value.length) return null;
    const lines = doc.toString().split("\n");
    const index = line.number - 1;
    const { from, to } = documentAt(lines, index);
    const kind = kinds().find((k) => k.type === typeOf(lines.slice(from, to + 1)));
    if (!kind) return null;
    const section = sectionOf(lines.slice(from, index + 1), index - from);
    let title = "", words = "", facts: string[] = [];
    if (key === "kind" && indent.length === 2 && section === "api") {
      [title, words, facts] = [kind.type, kind.description, []];
    } else if (indent.length === 2 && section === "spec") {
      const field = kind.fields.find((f) => f.name === key);
      if (!field) return null;
      title = field.name;
      words = field.description;
      facts = [field.shape, field.unit && `in ${field.unit}`, field.required ? "required" : "", field.choices.length ? `one of ${field.choices.join(", ")}` : ""].filter(Boolean);
    }
    if (!words) return null;
    return {
      pos: start,
      end: start + key.length,
      above: false,
      create: () => {
        const dom = document.createElement("div");
        dom.className = "bubble-in";
        const what = dom.appendChild(document.createElement("span"));
        what.className = "what";
        what.textContent = title;
        dom.appendChild(document.createElement("p")).textContent = words;
        if (facts.length) {
          const more = dom.appendChild(document.createElement("span"));
          more.className = "facts";
          more.textContent = facts.join(" · ");
        }
        return { dom };
      },
    };
  }, { hoverTime: 350 });
}

/** What may come at the cursor, from the schema of the document it's in. */
function complete(kinds: Kind[]) {
  return (context: CompletionContext): CompletionResult | null => {
    const doc = context.state.doc;
    const lineAt = doc.lineAt(context.pos);
    const before = lineAt.text.slice(0, context.pos - lineAt.from);
    const lines = doc.toString().split("\n");
    const index = lineAt.number - 1;
    const { from, to } = documentAt(lines, index);
    const own = lines.slice(from, to + 1);
    const kind = kinds.find((k) => k.type === typeOf(own));
    const section = sectionOf(lines.slice(from, index + 1), index - from);

    // A value, after `key: `.
    const value = before.match(/^(\s*)([\w-]+):\s*([^\s]*)$/);
    if (value && before.includes(": ")) {
      const [, indent, key, typed] = value;
      const start = context.pos - typed.length;
      if (indent.length === 2 && section === "api" && key === "kind") {
        const options = [...new Set(kinds.map((k) => k.type.slice(k.namespace.length + 1).split(".")[0]))].map((label) => ({ label, type: "type" }));
        return { from: start, options };
      }
      const field = indent.length === 2 && section === "spec" ? kind?.fields.find((f) => f.name === key) : undefined;
      if (!field) return null;
      const options: Completion[] = field.choices.length > 0
        ? field.choices.map((label) => ({ label, type: "enum" }))
        : field.shape === "bool" ? ["true", "false"].map((label) => ({ label, type: "keyword" })) : [];
      return options.length > 0 ? { from: start, options } : null;
    }

    // A key, at the start of a line.
    const key = before.match(/^(\s*)([\w-]*)$/);
    if (!key || (!context.explicit && key[2] === "" && key[1] === "")) return null;
    const [, indent, typed] = key;
    const start = context.pos - typed.length;
    if (indent.length === 0) {
      // On a fresh line under a section, its keys come first, indented for it.
      const nested = section && typed === "" ? keysOf(section, kind, own) : [];
      const top: Completion[] = ["api", "spec"]
        .filter((label) => !own.some((l) => l.startsWith(`${label}:`)))
        .map((label) => ({ label, type: "keyword", apply: `${label}:\n  ` }));
      const next: Completion[] = section === "spec" ? [{ label: "---", detail: "a new document", type: "keyword", apply: "---\napi:\n  " }] : [];
      return { from: start, options: [...nested.map((o) => ({ ...o, apply: `  ${o.apply}` })), ...top, ...next] };
    }
    if (indent.length === 2 && section) {
      const options = keysOf(section, kind, own, typed);
      return options.length > 0 ? { from: start, options } : null;
    }
    return null;
  };
}

/** The keys a section may still take: `api`'s four, or every field of the kind's spec not yet set. */
function keysOf(section: string, kind: Kind | undefined, own: string[], typed = ""): Completion[] {
  const set = new Set(own.map((l) => l.match(/^ {2}([\w-]+):/)?.[1]).filter(Boolean));
  if (section === "api") {
    return ["namespace", "kind", "version", "facet"]
      .filter((label) => !set.has(label) || label === typed)
      .map((label) => ({ label, type: "property", apply: `${label}: ` }));
  }
  if (section !== "spec" || !kind) return [];
  return kind.fields
    .filter((f) => !set.has(f.name) || f.name === typed)
    .map((f) => ({
      label: f.name,
      type: "property",
      detail: f.choices.length > 0 ? f.choices.join(" | ") : f.shape,
      info: describe(f),
      boost: f.required ? 1 : 0,
      apply: `${f.name}: `,
    }));
}

/** Tab, as in a terminal: with suggestions open it takes the one picked; else it shows what fits here, and only
 *  indents when nothing does. */
function tab(kinds: () => Kind[]) {
  return (view: EditorView): boolean => {
    if (completionStatus(view.state) === "active") return acceptCompletion(view);
    const context = new CompletionContext(view.state, view.state.selection.main.head, true, view);
    const found = complete(kinds())(context);
    if (found && found.options.length > 0) return startCompletion(view);
    return false;
  };
}

/** A YAML editor whose completions come from `kinds`, the schemas of the namespace being edited. */
export function Editor({ value, onChange, kinds, label, empty }: {
  value: string;
  onChange: (text: string) => void;
  kinds: Kind[];
  label: string;
  empty?: string;
}) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  // The latest of each, read by the editor's callbacks, which are made once.
  const changed = useRef(onChange);
  const schemas = useRef(kinds);
  changed.current = onChange;
  schemas.current = kinds;

  useEffect(() => {
    view.current = new EditorView({
      parent: host.current!,
      state: EditorState.create({
        doc: value,
        extensions: [
          lineNumbers(),
          history(),
          highlightActiveLine(),
          yaml(),
          syntaxHighlighting(colors),
          theme,
          EditorView.lineWrapping,
          EditorState.tabSize.of(2),
          placeholder(empty ?? ""),
          explain(() => schemas.current),
          autocompletion({ override: [(context) => complete(schemas.current)(context)], activateOnTyping: true }),
          keymap.of([{ key: "Tab", run: tab(() => schemas.current) }, ...completionKeymap, indentWithTab, ...defaultKeymap, ...historyKeymap]),
          EditorView.contentAttributes.of({ "aria-label": label }),
          EditorView.updateListener.of((update) => {
            if (update.docChanged) changed.current(update.state.doc.toString());
          }),
        ],
      }),
    });
    return () => view.current?.destroy();
    // Made once; later values arrive through the effect below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // A value set from outside, such as Undo, Add one or a fresh read.
  useEffect(() => {
    const current = view.current;
    if (current && current.state.doc.toString() !== value) {
      current.dispatch({ changes: { from: 0, to: current.state.doc.length, insert: value } });
    }
  }, [value]);

  return <div className="editor" ref={host} />;
}
