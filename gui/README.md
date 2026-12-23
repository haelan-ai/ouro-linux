# Ouro desktop

## Follow the evidence

Names have stopped resolving. A recent change to the name server might
explain it. What did the node actually observe? What changed?
You can answer those questions separately.

1. In **Overview**, open the network conditions and select
   `network/resolvable`. Choose **Why in Records**. Each row shows what the
   writer cited. A destination ending in `/*` names a whole collection.
2. Open the collection, then pick a lookup in the tree. **Record** shows
   its current fields. **Schema** gives the publisher's definitions.
   **Back to previous address** takes you back to the question you asked.
3. In **Records**, select the route configuration you want to investigate.
   Choose **History** and open the change above the arrow.
   Check who requested the change and which settings it affected.

The lookup is evidence of the failure. The change is evidence of an edit.
To connect them, check which route the machine would use for that name server.

| Question | Follow |
| --- | --- |
| What does this record name? | **Links** to the destinations named in its fields. |
| Who cites this address? | **References** back to each writer, including a writer that cited the whole collection. |
| What belongs to this system? | **Members** to its direct members, one level at a time. |
| What changed this setting? | **History** back to published changes. |
| What evidence did the writer give? | **Why** to cited records, collections, conditions, or individual fields. |

The arrow always runs from writer to destination. The underlined addresses
open a new question. The command under the answer asks the same
question in the terminal.

The node decides which relationships you can see. An empty page means it
disclosed no matches. **Next page** appears only when there are more
visible rows. If those relationships change while you are reading, choose
**First page** to start again. Returning to an address reads it again.

The [Records screen](src/screens/Records.tsx) and
[condition details](src/screens/Conditions.tsx) use the same
[calls](src/api.ts). The [Rust handler](src-tauri/src/navigation.rs)
opens a checked connection and asks the shared reader for one answer.
The [watch](src-tauri/src/watch.rs) tells the screen when to read again.
For the disclosure rules and their formal assumptions, see
[what the node saw](../os/docs/05-navigation.md).

## Operator conversation

Select **Operator** in the top bar to open the conversation beside any
screen. If only one agent accepts chat, its conversation opens immediately.
With several agents, use the **Agent** menu to switch. Choose a saved
conversation or select **New chat**.
A link in a message opens the investigation or record in the main view.
You can review it and keep talking in the same conversation. From
**Investigations**, **Open chat** selects that agent in the dock.

While the selected agent works, the dock shows each request above the
assessment, with queued requests last. The activity, current tool call,
prompt progress and completed step count update as the node reports them.
Choose **View request** for the steps and their results. Finished requests
leave the dock. A disconnected watch hides progress until it reconnects.

Hiding the dock or switching conversations keeps each draft and pending
request in this window. Changing nodes or closing the window clears these
local drafts and receipts. Saved conversations come from the selected
node. The app remembers whether the dock was open.

## Current assessment

Open **Overview** to see each automatic agent’s current assessment, or
expand **Current assessment** in the **Operator** dock for the selected
agent. Both views read the records without starting an investigation.

After a repair, **Awaiting evidence** means the operator is waiting for a
fresh observation under the changed configuration. Expand the assessment
to see the revision and the exact field being checked. **Awaiting recovery**
means the first check succeeded and the condition report is still pending.
**Missing evidence** means an observation or condition report is missing. If the node
reports ready and the confirming observation is missing, the dock shows
**Ready · unverified**. If a fresh check confirms the failure, the
assessment names its observation number.

**Ready now** can appear alongside a recurring failure. The assessment
shows which condition failed, how often it failed within the observation
window and whether the last three failures lasted longer or began closer
together. Expand **Incident records** to open the evidence in **Records**.
The assessment and the **Open** list withdraw the proposal when the
evidence expires or any incident link is missing.

**View request** follows an investigation in progress. **View investigation**
opens the exact saved run named by the assessment. The unmet conditions
come from the node. The model’s hypothesis and the recorded proposal
appear separately. Review the actual configuration changes in the
investigation before signing.

A disconnected watch hides the assessment. If some condition links or
the linked investigation are unavailable, the screen still shows the
agent’s reported phase and visible conditions.

An automatic proposal appears in **Open** only while the current
assessment names it. Once it expires, **All** still shows the saved
investigation as historical. You can inspect the proposed edit there.
Older nodes and agents without an assessment omit the assessment section.

**Latest follow-up** shows the most recent observation for each agent
after an approved change. When a controller provides fresh observations,
the follow-up shows the configuration revision, the input field and the
observation still needed. A verified follow-up names both observations.
A quiet interval means the operator observed no further failure
of the listed conditions during that window. A return names the condition
that failed again. An interruption leaves the outcome unknown.
**View record** opens the observation in **Records**.

## Follow an investigation

Ask an agent from the **Practice** guide. The guide shows the latest activity the agent reported, the tool call in progress when one is available, and the results it has published so far. The newest step opens first. Expand an earlier step to read its result. A large result may be an excerpt even in the saved investigation.

**Stop investigation** appears in Practice and Investigations when the operator reports that the request can be stopped. Only the person who made the request can stop it. **Stop requested** acknowledges the stop. Keep watching for the final reason and the steps that finished. If the operator already recorded its decision, the stop is refused. Use **Give up** separately to review and restore drill settings. Closing a window only stops following the request.

Drag Practice by its title bar. Text in the guide and behind it remains selectable when you release the handle.

**Processing prompt · 1,280 of 5,412 tokens** shows how much of the current input the model seat has confirmed, including any reused opening. Practice, Investigations and the Operator dock show the count beside the activity while more input remains. A new call starts its own count. Fast calls can finish between updates.

The small ring at the lower left of Practice shows the last measured share of the model’s context window in use. Hover, focus or click it for token counts and any retries after a full window. Investigations and the Operator dock use the same ring. It stays beside the Practice controls as the guide scrolls. A dashed ring means no valid sample is available yet. The prompt, tool results in view, deliberation and response share that space. Usage can fall when the operator rebuilds a prompt. A full ring says nothing about how close the investigation is to an answer.

Select the agent's name to follow that same request in **Investigations**. Two attempts can have identical questions. The [request receipt](src-tauri/src/requests.rs) keeps the guide on the right attempt. The [investigation pane](src/screens/Operator.tsx) switches to the saved record only when the answer names it. Selecting a request in Investigations also lets you inspect its current record in **Records**.

After a restart, Practice can follow a **published request** for a drill with or without a grading key. It checks the local drill note and the node’s history from the start of that run. Exactly one visible request must match the drill question. Earlier drills can ask the same question. If history is incomplete or several requests match, inspect them in **Investigations**. Reopening Practice never sends the question again. A published result does not restore the original sender’s receipt. You still review and approve any proposed change separately.

If the drill declares [expectations](../os/docs/06-practice.md), **Practice** grades that attempt on this computer. The model sees the question. The expected solution stays in the local recovery note.

* **Investigation** checks whether the saved answer cites the required reads and checks. Select the agent to inspect the steps. An investigation can cite a failed probe without establishing why it failed.
* **Proposal** compares the complete [reviewed edit](src-tauri/src/operator.rs) with the permitted solutions. A passing grade does not approve the edit.
* **Recovery** waits for the matching applied change in history, a subsequent known-good observation and the required live conditions. A healthy overview alone cannot pass this check.
* **Correction** checks the applied settings against the author’s label for a goal, an exact edit or a matching alternative. For a DNS goal, put `outcome: correction` or `outcome: workaround` alongside `dns` under `expect`. A workaround can restore service while leaving the underlying configuration wrong. A correction can pass while recovery is still pending. Drills without outcome labels leave correction unscored.

For a clarification exercise the guide shows Investigation and Clarification.
After a verified reply with the required citations and no edit, judge the
question with **Yes** or **No**. Your assessment lasts for that view of
the reply. Returning to it requires a fresh review. It grants no approval.
**End the drill** lets you review the restoration even while a condition fails.

Keep the drill open to see recovery. Use the command below the results to check again on this computer, even if the window has closed. The command needs the full request ID. Ending the drill removes the local note.

**No steps reported** means the current request shows no completed calls. A disconnected window waits to verify the answer again. **Investigation stopped** means the request ended without a conclusion. Read the reason before starting another attempt.

The saved investigation shows **Reasoning effort** when the agent sent that preference. It tells you what was requested. It cannot tell you how many tokens the model used.

For a proposed fix, **Model hypothesis and evidence** shows the model's assessment and citations. **What approving changes** comes from the configuration document in the Rust review. Compare its target and fields with your requirements before deciding. If the recorded action and edit disagree, the client cannot open a review. Start a new investigation to obtain a fresh proposal.

## Reply to a clarification

When an agent saves a question, **Practice** shows it next to the
investigation. You can also open **Investigations → All** and
select a row marked **Reply needed**. Use Investigations after a restart or if
the original request has expired. Expand **Request and prior dialogue**
to check the full ID and what the agent heard before this question.
An ordinary answer has no reply box.
The node must support saved questions and the agent must have an ending
with `outcome: clarification`.

* **Reply and resume** signs your reply as a new request and follows it.
  The agent receives the earlier dialogue and can collect fresh evidence.
  Open a previous question and choose **View continuation** to follow
  the published request while its result is available.
* **Cancel question** closes that waiting question. To interrupt an
  investigation already in progress, use **Stop investigation**.
  Ending a drill and restoring its settings are separate actions.

Only the original requester can reply or cancel. The [controls](src/Questions.tsx)
follow the saved record by its full ID. Before signing, the [Rust
commands](src-tauri/src/requests.rs) check the selected node, parent
investigation and question again. Reopening the view sends nothing.
A reply is visible to readers of the investigation. It never approves
an edit. **Yes** and **No** in a drill assess the original question.
The follow-up has its own request and does not inherit that grade.

## What happens when I confirm a change?

Imagine opening two previews of the same history entry. Between them, another person changes the network settings. The second preview might have to remove a setting you never saw in the first one. The history number alone cannot tell us which change you approved.

The [History screen](src/screens/History.tsx) displays the preview and keeps its handle. A handle identifies the plan held by Rust. [Confirming a revert](src-tauri/src/revert.rs) spends that handle before looking up the signer. If another confirmation arrives at the same time, only one can take the plan. A canceled or expired preview requires a fresh review.

[Drill recovery](src-tauri/src/drill.rs) and [operator decisions](src-tauri/src/operator.rs) follow the same rule. Approving and declining are two possible endings for one proposal. Choosing either consumes the preview.

The [review store](src-tauri/src/review.rs) checks the window, node, operation and selection. It allows 64 open plans per operation and accepts a handle for 15 minutes. Closing the preview releases its plan. Expired handles stop working immediately on use and abandoned entries are reclaimed on the next registration. The handle itself grants no permission on the node.

If the connection fails during submission, read the current settings and history before starting over. Losing a reply can leave you uncertain about a change the node already made.

Run `make check` to check interface conventions, TypeScript and the desktop Rust tests.

## How do I know this answer is mine?

Two people can send the same words to one agent. The text cannot tell us which answer belongs to which person. The [request handler](src-tauri/src/requests.rs) keeps the node's receipt in Rust. The window receives a ticket for that request and the result address to display. The app can hold 64 requests across its windows. Closing a window releases its tickets.

[Ask](src/Ask.tsx) and [Chat](src/screens/Chat.tsx) use a watch to learn when to read again. The app checks the window, chosen node and ticket, then asks for the report tied to the original receipt. The node decides what the caller can still see. Once the receipt can no longer establish a match, the app tells you the answer is unavailable. The displayed command lets you inspect the current address independently.

If [Configuration](src/screens/Config.tsx) says history publication was pending, your change was accepted. Avoid submitting it again. The app is reporting the state of the journal when the node replied.

## After an upgrade

A machine can finish a trial and then boot a different image before the
app reconnects. The [Rust command](src-tauri/src/upgrade.rs) reports the
committed slot separately from the decision to trust the image on future
visits. It consumes the [same completed trial](../os/src/host/client/src/upgrade/pin.rs)
as the terminal. The window cannot nominate a different node or supply
its own measurement. If the quote no longer matches, the previous pin
stays in place.

## Development

Tauri connects the Rust commands to React and TypeScript. Vite builds the interface.

### Recommended editor setup

- [VS Code](https://code.visualstudio.com/) + [Tauri](https://marketplace.visualstudio.com/items?itemName=tauri-apps.tauri-vscode) + [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer)
