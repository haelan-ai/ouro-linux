// SPDX-License-Identifier: MPL-2.0

// Dictation: the microphone button beside a text box. The page records the
// microphone picked here and hands its samples to this Mac's own speech
// recognizer (src-tauri/src/dictation.rs); the words come back as they're
// heard. Nothing is sent until the person sends it.
import { useEffect, useRef, useState, type KeyboardEvent as KeyEvent, type MutableRefObject, type PointerEvent } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  dictationHear, dictationLanguages, dictationStart, dictationStop,
  type DictationFailed, type Heard, type Language,
} from "./api";

/** What the person picked, kept on this computer between runs. */
const saved = {
  get: (key: string) => localStorage.getItem(`dictation.${key}`),
  set: (key: string, value: string | null) =>
    value === null ? localStorage.removeItem(`dictation.${key}`) : localStorage.setItem(`dictation.${key}`, value),
};

/** About a tenth of a second of samples per call to the recognizer. */
const STRETCH = 0.1;

/** The waveform: how many bars it shows, and how much sound each bar stands for, in seconds. */
const BARS = 40;
const BAR = 0.05;

/** A bar's height from 0 to 1: its loudness from -60 dB (silence, a dot) to -12 dB (full). */
const tall = (rms: number) => Math.min(1, Math.max(0, (20 * Math.log10(Math.max(rms, 1e-6)) + 60) / 48));

/** How long to wait for the recognizer's last words after the microphone stops, in milliseconds. */
const LAST = 3000;

type State = "idle" | "starting" | "hearing" | "finishing";

/** The words of a transcription. */
const words = (text: string) => text.trim().split(/\s+/).filter(Boolean);

/** Whether `text` begins a new transcription rather than revising `was`.
 *  On the device, macOS starts over after a pause and reports only what
 *  follows it. A revision keeps about as many words and the same first one;
 *  a new transcription starts from one or two. */
function anew(text: string, was: string): boolean {
  const [these, those] = [words(text), words(was)];
  if (these.length === 0 || those.length === 0) return false;
  const first = (all: string[]) => all[0].toLowerCase().replace(/[^\p{L}\p{N}']/gu, "");
  return these.length * 2 <= those.length || (text.length < was.length && first(these) !== first(those));
}

/** The audio graph's context and its sample reader, made once and kept, so a
 *  press only has to open the microphone. Made before any press it starts
 *  suspended, and holds nothing open until a recording resumes it. */
let shared: Promise<AudioContext> | null = null;
function audio(): Promise<AudioContext> {
  if (!shared) {
    const context = new AudioContext();
    shared = context.audioWorklet.addModule("/dictation.js").then(() => context);
    shared.catch(() => { shared = null; });
  }
  return shared;
}

/** The microphone as dictation wants it: as heard, without the processing
 *  made for calls. Echo cancellation runs macOS's voice processing, which is
 *  slow to start and hands over silence first; the recognizer does its own. */
const raw = (microphone: string | null): MediaTrackConstraints => ({
  ...(microphone ? { deviceId: { exact: microphone } } : {}),
  echoCancellation: false,
  noiseSuppression: false,
  autoGainControl: false,
});

/** One recording: the microphone, the audio graph, and the dictation it feeds. */
interface Recording {
  stream: MediaStream;
  context: AudioContext;
  stop: () => void;
}

/** A dictation as the text box sees it: whether one is going, until its last words are in, and a way to end it. */
export interface Dictating { going: boolean; stop: () => void }

/** The microphone button and its menu. `onHeard` gets everything heard so far, each time. */
export function Dictate({ onStart, onHeard, disabled, control }: {
  onStart: () => void;
  onHeard: (text: string, last: boolean) => void;
  disabled?: boolean;
  /** Filled in for the text box, so Enter can end a dictation before it sends. */
  control?: MutableRefObject<Dictating | null>;
}) {
  const [state, setState] = useState<State>("idle");
  // The last BARS stretches of sound, loudest last, while hearing.
  const [levels, setLevels] = useState<number[]>(() => Array(BARS).fill(0));
  const [failed, setFailed] = useState<string | null>(null);
  const [menu, setMenu] = useState(false);
  const [microphones, setMicrophones] = useState<MediaDeviceInfo[]>([]);
  const [languages, setLanguages] = useState<Language[] | null>(null);
  const [microphone, setMicrophone] = useState<string | null>(() => saved.get("microphone"));
  const [language, setLanguage] = useState<string | null>(() => saved.get("language"));
  const [hold, setHold] = useState(() => saved.get("hold") === "true");
  const recording = useRef<Recording | null>(null);
  // Whether the person still wants to dictate: a hold can end before the recognizer is ready.
  const want = useRef(false);
  const heard = useRef(onHeard);
  heard.current = onHeard;
  const box = useRef<HTMLDivElement>(null);

  useEffect(() => saved.set("microphone", microphone), [microphone]);
  // Ready before the first press: only the microphone is left to open then.
  useEffect(() => { audio().catch(() => {}); }, []);
  useEffect(() => saved.set("language", language), [language]);
  useEffect(() => saved.set("hold", String(hold)), [hold]);

  // The microphones as macOS names them; it names them only once one has been allowed.
  const list = async () => {
    let found = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === "audioinput");
    if (found.some((d) => !d.label)) {
      const asked = await navigator.mediaDevices.getUserMedia({ audio: true });
      asked.getTracks().forEach((t) => t.stop());
      found = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === "audioinput");
    }
    setMicrophones(found);
  };

  useEffect(() => {
    if (!menu) return;
    list().catch((err) => setFailed(String(err)));
    if (languages === null) dictationLanguages().then(setLanguages).catch((err) => setFailed(String(err)));
    navigator.mediaDevices.addEventListener("devicechange", list);
    const away = (e: MouseEvent) => { if (!box.current?.contains(e.target as Node)) setMenu(false); };
    const escape = (e: KeyboardEvent) => { if (e.key === "Escape") setMenu(false); };
    window.addEventListener("mousedown", away);
    window.addEventListener("keydown", escape);
    return () => {
      navigator.mediaDevices.removeEventListener("devicechange", list);
      window.removeEventListener("mousedown", away);
      window.removeEventListener("keydown", escape);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [menu]);

  const start = async () => {
    if (state !== "idle") return;
    want.current = true;
    setFailed(null);
    setState("starting");
    const unlisten: Promise<UnlistenFn>[] = [];
    let dictation: number | null = null;
    let stream: MediaStream | null = null;
    let context: AudioContext | null = null;
    let starting: Promise<number> | null = null;
    let over = false;
    // Set once the person ends it: from then the recognizer's end is the dictation's.
    let stopping = false;
    // Closes the microphone, while it's open.
    let release: (() => void) | null = null;
    const done = () => {
      if (over) return;
      over = true;
      unlisten.forEach((u) => u.then((stop) => stop()));
      release?.();
      recording.current = null;
      setState("idle");
    };
    // macOS starts a new transcription after a pause, and its last result can
    // be empty: what earlier transcriptions heard is kept here, not dropped.
    let kept = "";
    let now = "";
    try {
      context = await audio();
      const sampleRate = context.sampleRate;
      // The recognizer starts while the microphone opens; what's heard before it's ready waits.
      starting = dictationStart(language, sampleRate);
      starting.catch(() => {});
      [stream] = await Promise.all([
        navigator.mediaDevices.getUserMedia({ audio: raw(microphone) }),
        context.resume(),
      ]);
      const source = context.createMediaStreamSource(stream);
      const hear = new AudioWorkletNode(context, "hear");
      source.connect(hear);
      hear.connect(context.destination);

      // What the microphone gives before the recognizer is ready waits here.
      let waiting: number[] = [];
      const stretch = Math.round(context.sampleRate * STRETCH);
      let sounded = false;
      setLevels(Array(BARS).fill(0));
      const bar = Math.round(context.sampleRate * BAR);
      let squares = 0;
      let counted = 0;
      hear.port.onmessage = ({ data }: MessageEvent<Float32Array>) => {
        // Hearing once the microphone gives sound, not the silence it opens with: from here every word is kept.
        if (!sounded && data.some((sample) => sample !== 0)) {
          sounded = true;
          setState((s) => (s === "starting" ? "hearing" : s));
        }
        for (const sample of data) {
          waiting.push(sample);
          squares += sample * sample;
          if (++counted === bar) {
            const rms = Math.sqrt(squares / counted);
            squares = 0;
            counted = 0;
            setLevels((was) => [...was.slice(1), rms]);
          }
        }
        if (dictation !== null && waiting.length >= stretch) {
          const samples = waiting;
          waiting = [];
          dictationHear(samples).catch((err) => setFailed(String(err)));
        }
      };

      unlisten.push(listen<Heard>("dictation-heard", ({ payload }) => {
        if (payload.dictation !== dictation || over) return;
        const text = payload.text.trim();
        if (anew(text, now)) kept = `${kept}${now} `;
        if (text) now = text;
        const ended = payload.last && (stopping || !now);
        heard.current(kept + now, ended);
        if (ended) return done();
        if (payload.last) {
          // The recognizer ended by itself while the microphone is still open:
          // a new one carries on, and what's heard meanwhile waits for it.
          kept = `${kept}${now} `;
          now = "";
          dictation = null;
          dictationStart(language, sampleRate)
            .then((next) => { if (!over && !stopping) dictation = next; })
            .catch((err) => { setFailed(String(err)); done(); });
        }
      }));
      unlisten.push(listen<DictationFailed>("dictation-failed", ({ payload }) => {
        if (payload.dictation !== dictation || over) return;
        setFailed(payload.reason);
        done();
      }));

      const [microphoneStream, graph] = [stream, context];
      let finished = false;
      const finish = () => {
        if (finished) return;
        finished = true;
        hear.port.onmessage = null;
        if (waiting.length > 0) dictationHear(waiting).catch(() => {});
        waiting = [];
        microphoneStream.getTracks().forEach((t) => t.stop());
        source.disconnect();
        hear.disconnect();
        graph.suspend();
      };
      release = finish;
      dictation = await starting;
      recording.current = {
        stream: microphoneStream, context: graph,
        stop: () => {
          stopping = true;
          finish();
          recording.current = null;
          setState("finishing");
          dictationStop().catch((err) => { setFailed(String(err)); done(); });
          // The recognizer's last words normally come within a moment; what's in the box stays either way.
          setTimeout(done, LAST);
        },
      };
      onStart();
      setState("hearing");
      if (!want.current) recording.current.stop();
    } catch (err) {
      setFailed(String(err));
      stream?.getTracks().forEach((t) => t.stop());
      context?.suspend();
      if (starting) dictationStop().catch(() => {});
      recording.current = null;
      done();
    }
  };

  const stop = () => {
    want.current = false;
    recording.current?.stop();
  };

  // A recording doesn't outlive the screen.
  useEffect(() => () => recording.current?.stop(), []);

  const on = state === "starting" || state === "hearing";
  if (control) control.current = { going: state !== "idle", stop };
  const press = hold
    ? {
        onPointerDown: (e: PointerEvent) => { e.preventDefault(); start(); },
        onPointerUp: stop,
        onPointerLeave: () => { if (on) stop(); },
        onKeyDown: (e: KeyEvent) => { if ((e.key === " " || e.key === "Enter") && !e.repeat) { e.preventDefault(); start(); } },
        onKeyUp: (e: KeyEvent) => { if (e.key === " " || e.key === "Enter") { e.preventDefault(); stop(); } },
      }
    : { onClick: () => (on ? stop() : start()) };

  return (
    <div className="dictate" ref={box}>
      <div className="split">
        <button type="button" className={`btn icon mic${state === "hearing" ? " on" : state === "starting" ? " starting" : ""}`} disabled={disabled || state === "finishing"}
          aria-label={on ? "Stop dictation" : hold ? "Hold to dictate" : "Dictate"} aria-pressed={on} {...press}>
          <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
            <rect x="5.5" y="1.5" width="5" height="8.5" rx="2.5" />
            <path d="M3 7.5a5 5 0 0 0 10 0M8 12.5v2" />
          </svg>
        </button>
        <button type="button" className="btn icon more" aria-label="Dictation settings" aria-expanded={menu} aria-haspopup="menu"
          onClick={() => setMenu((m) => !m)}>
          <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M2 3.5 5 6.5 8 3.5" /></svg>
        </button>
      </div>
      {menu && (
        <div className="menu" role="menu">
          <span className="head">Microphone</span>
          {[{ deviceId: "", label: "System default" }, ...microphones.filter((m) => m.deviceId !== "default")].map((m) => (
            <button key={m.deviceId} role="menuitemradio" aria-checked={(microphone ?? "") === m.deviceId}
              onClick={() => setMicrophone(m.deviceId || null)}>
              <span>{m.label || "Microphone"}</span>
              {(microphone ?? "") === m.deviceId && <Check />}
            </button>
          ))}
          <hr />
          <label className="row">
            <span>Language</span>
            <select value={language ?? ""} onChange={(e) => setLanguage(e.target.value || null)}>
              <option value="">System</option>
              {languages?.map((l) => <option key={l.id} value={l.id}>{l.name}</option>)}
            </select>
          </label>
          <label className="row">
            <span>Hold to record</span>
            <input type="checkbox" role="switch" className="switch" checked={hold} onChange={(e) => setHold(e.target.checked)} />
          </label>
        </div>
      )}
      {failed
        ? <p className="count failed" role="status">{failed}</p>
        : state === "starting" ? <p className="said starting" role="status">Opening the microphone…</p>
        : state === "hearing" ? (
          <div className="wave" role="status" aria-label="Listening">
            {levels.map((level, i) => <span key={i} style={{ height: `${2 + Math.round(tall(level) * 18)}px` }} />)}
          </div>
        )
        : state === "finishing" ? <p className="said" role="status">Finishing…</p>
        : null}
    </div>
  );
}

function Check() {
  return (
    <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M2.5 7.5 5.5 10.5 11.5 3.5" /></svg>
  );
}
