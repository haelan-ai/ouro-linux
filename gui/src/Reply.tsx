// SPDX-License-Identifier: MPL-2.0

import { useRef, useState, type ReactNode } from "react";
import type { RecordInfo } from "./api";
import { value } from "./fields";
import { awaitingReply, continuation } from "./investigation";

/** A reply only continues the investigation. It has no review or approval handle. */
export function Reply({ record, send, close, open, commands }: {
  record: RecordInfo;
  send: (reply: string) => Promise<void>;
  close: () => Promise<void>;
  open: (id: string) => void;
  commands: ReactNode;
}) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState<"sending" | "closing" | "closed" | null>(null);
  const [error, setError] = useState<string>();
  const pending = useRef(false);
  const waiting = awaitingReply(record);
  const next = continuation(record);
  async function act(reply: boolean) {
    if (pending.current || !waiting || (reply && !text.trim())) return;
    pending.current = true;
    setBusy(reply ? "sending" : "closing");
    setError(undefined);
    try {
      if (reply) await send(text);
      else {
        await close();
        setText("");
        setBusy("closed");
      }
    } catch (err) {
      pending.current = false;
      setBusy(null);
      setError(String(err));
    }
  }
  return <div className="clarification">
    <span className="lbl">Clarification</span>
    <p>{value(record, "question")}</p>
    <details>
      <summary>Request and prior dialogue</summary>
      <span className="count mono">{record.id}</span>
      <p className="said">{value(record, "context")}</p>
    </details>
    {busy === "closed" || value(record, "phase") === "cancelled"
      ? <span className="count" role="status">Question cancelled</span>
      : next ? <>
        <span className="count">Reply from {value(record, "requester")}</span>
        <p>{value(record, "response")}</p>
        {busy !== "sending" && <button type="button" className="link" onClick={() => open(next)}>View continuation</button>}
      </> : waiting ? <>
        <label>Your reply
          <textarea rows={3} value={text} disabled={!!busy}
            onChange={(e) => setText(e.target.value)} />
        </label>
        <div className="actions">
          <button type="button" className="btn small primary" disabled={!!busy || !text.trim()} onClick={() => act(true)}>
            {busy === "sending" ? "Sending…" : "Reply and resume"}
          </button>
          <button type="button" className="btn small" disabled={!!busy} onClick={() => act(false)}>
            {busy === "closing" ? "Cancelling…" : "Cancel question"}
          </button>
        </div>
        {error && <div role="alert" className="error">{error}</div>}
        {commands}
      </> : <span className="count">Question unavailable</span>}
  </div>;
}
