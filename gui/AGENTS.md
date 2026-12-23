# Ouro desktop app: rules

The app is a client of the node, like `ouro`. It shows what the node publishes and teaches the CLI by showing it. `npm run check` checks the rules marked (checked).

## Sections
- Every call to a node is a `Call` in src/api.ts: the backend command and the `ouro` command that asks the same, defined together, once. Awaiting a Call runs it.
- Every card is a `<Section from={call}>` (src/Section.tsx), given the call its data came from; the command under it is that call's. `from` is required; `null` only where each part below shows its own. The compiler enforces it.
- A command anywhere else is `<Cmd of={call}>`. No command line is written by hand. (checked)
- An API read with no `ouro` equivalent is a gap to close in `cli/`, not a command to invent. Today: a node's conditions print only inside `ouro console`.
- A notice (`card notice`) is not a section and shows no command.

## Descriptions
- Every ⓘ comes from a schema: `<TypeInfo type>` or `<FieldInfo type field>` (src/Info.tsx). Where the schema has no description, there is no ⓘ. (checked)
- No hover text written by the app. A `title` shows the node's data or labels an icon button. (checked)
- A missing description is fixed in the node's schema, not in the app.

## Live
- Screens follow the node through `useChanged(types)` (src/Changes.tsx), one watch per node. No polling. (checked)
- A re-read keeps the selection, by name.

## Logic
- No second copy of the cli's logic. The Rust backend calls the cli library, the store client and config; what the library lacks is added there, not copied.
- Nothing hard-coded for one case: kinds, fields, namespaces and conditions come from the node.
- A config kind whose schema says `tab: <name>` gets a screen of that name (src/tabs.ts, src/screens/Tab.tsx), its words and columns from the same marks the console reads. A plugin's screen is asked for in its schemas, not written here. (checked, with an invented plugin: scripts/tabs.mjs)

## Wording
- Formal full words ("Configuration", "Organization"), terse, from an engineer's view. No metaphors, no explanatory captions.
- American spelling.
