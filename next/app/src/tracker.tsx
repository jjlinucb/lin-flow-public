// The call panel: a chat beside the call while a meeting records. John asks about the call and
// gets feedback, answered by the local model from the transcript so far (`ask`, saved with the
// note as questions.json, so the note's Ask tab shows the same conversation). It replaced the
// tracker's list of questions and to-dos (John, 2026-12-09: "it really needs to be like Claude
// chat that I can talk to"); the tracker still fills the note's Tracker tab. The window never
// activates Lin Flow, so the call stays in front; a click in the chat box gives it the keyboard.
// It is left out of screen shares, and closes by itself a few seconds after the call ends (the
// app does that, `close_chat_after_call`); the conversation stays in the note's Chat tab.

import { render } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { call, clock, onEvent, setWindowSize, startDragging, windowSize, type ChatUpdate, type NoteDetail, type QuestionTurn, type StatusView } from "./api";
import { Close } from "./icons";
import { BRIEF, QUICK, elapsed, shortQuestion, stream } from "./chat";
import { Markdown } from "./markdown";
import { dragSize, savedSize } from "./resize";
import { followSkin } from "./skin";
import "./styles.css";

/** Where the size John last dragged the panel to is kept. */
const SIZE_KEY = "tracker-size";

/** The bottom-right corner: drag it to resize the panel, and the size is kept for next time. */
function Grip() {
  const start = useRef<{ width: number; height: number; x: number; y: number } | null>(null);
  const last = useRef<[number, number] | null>(null);
  return (
    <div
      class="tracker-grip"
      title="Drag to resize"
      onPointerDown={async (e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
        const { screenX: x, screenY: y } = e;
        const [width, height] = await windowSize();
        start.current = { width, height, x, y };
      }}
      onPointerMove={(e) => {
        if (!start.current) return;
        last.current = dragSize(start.current, e.screenX, e.screenY);
        setWindowSize(...last.current);
      }}
      onPointerUp={() => {
        start.current = null;
        if (!last.current) return;
        try {
          localStorage.setItem(SIZE_KEY, JSON.stringify(last.current));
        } catch {
          // A size that is not kept only means the default next time.
        }
        last.current = null;
      }}
    />
  );
}

function Panel() {
  const [id, setId] = useState<string | null>(null);
  const [recording, setRecording] = useState(false);
  const [title, setTitle] = useState("");
  // When the recording began, and how long it ran once it ended, for the timer in the header.
  const [startedAt, setStartedAt] = useState<string | null>(null);
  const [ranFor, setRanFor] = useState(0);
  const [now, setNow] = useState(() => Date.now());
  const [turns, setTurns] = useState<QuestionTurn[]>([]);
  // What the call is talking about, posted about once a minute without being asked.
  const [updates, setUpdates] = useState<ChatUpdate[]>([]);
  const [asking, setAsking] = useState(false);
  const [pending, setPending] = useState<string | null>(null);
  // The answer so far while Claude writes it.
  const [streaming, setStreaming] = useState<string | null>(null);
  const [heard, setHeard] = useState(false);
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const end = useRef<HTMLDivElement>(null);

  // What the panel last loaded, for the status check below without stale closures.
  const shown = useRef<{ id: string | null; recording: boolean }>({ id: null, recording: false });

  const load = (note: string) => {
    if (note !== shown.current.id) setPending(null);
    shown.current = { ...shown.current, id: note };
    setId(note);
    call<NoteDetail | null>("note", { id: note }).then((d) => {
      if (!d || shown.current.id !== note) return;
      setTitle(d.note.title);
      setStartedAt(d.note.createdAt);
      setRanFor(d.note.durationSeconds);
      setTurns(d.questions);
      setUpdates(d.updates ?? []);
      setAsking(d.asking);
      setHeard(d.segments.length > 0);
      if (!d.asking) {
        setPending(null);
        setStreaming(null);
      }
      setRecording(d.recording);
      shown.current = { id: note, recording: d.recording };
    });
  };

  // The size John last dragged it to, once, when the page loads. The panel starts at the right
  // edge of the screen, so it keeps that edge and grows to the left.
  useEffect(() => {
    let size: [number, number] | null = null;
    try {
      size = savedSize(localStorage.getItem(SIZE_KEY));
    } catch {
      // No storage: the default size.
    }
    if (size) setWindowSize(size[0], size[1], true);
  }, []);

  // The timer counts once a second, only while a call records.
  useEffect(() => {
    if (!recording) return;
    setNow(Date.now());
    const tick = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(tick);
  }, [recording]);

  useEffect(() => {
    // The panel is built hidden when the app starts, and a hidden page can miss the event that a
    // recording began: on 2026-11-02 it sat on "Call ended" through a whole call. So it also
    // asks, when it is shown and every few seconds, and picks up an answer it missed.
    const sync = () =>
      call<StatusView>("status").then((s) => {
        const now = s.recordingNote ?? null;
        if (now && (now !== shown.current.id || !shown.current.recording)) load(now);
        else if (shown.current.id) load(shown.current.id);
        if (!now && shown.current.recording) {
          shown.current = { ...shown.current, recording: false };
          setRecording(false);
        }
      });
    sync();
    const tick = window.setInterval(sync, 5000);
    const onShow = () => document.visibilityState === "visible" && sync();
    document.addEventListener("visibilitychange", onShow);
    const off = onEvent((e) => {
      if (e.type !== "note") return;
      const n = e.event;
      if (n.type === "recording") {
        setRecording(n.recording);
        shown.current = { ...shown.current, recording: n.recording };
        if (n.recording) load(n.id);
      }
      if (n.type === "answering" && n.id === shown.current.id) setStreaming(n.text);
      if ((n.type === "answer" || n.type === "update") && n.id === shown.current.id) load(n.id);
      if (n.type === "error") {
        setError(n.text);
        setPending(null);
        setStreaming(null);
        setAsking(false);
      }
    });
    return () => {
      window.clearInterval(tick);
      document.removeEventListener("visibilitychange", onShow);
      off.then((f) => f());
    };
  }, []);

  // The newest message in view, as a chat keeps it.
  useEffect(() => end.current?.scrollIntoView({ block: "end" }), [turns.length, updates.length, pending, streaming]);

  const send = (question: string) => {
    const q = question.trim();
    if (!id || !q || asking) return;
    setError(null);
    setPending(q);
    setStreaming(null);
    setAsking(true);
    setText("");
    call("ask", { id, question: q }).catch((e) => {
      setError(String(e));
      setPending(null);
      setAsking(false);
    });
  };

  return (
    <div class="tracker-panel">
      <div class="tracker-head" title="Drag to move" onMouseDown={(e) => e.button === 0 && !(e.target as HTMLElement).closest("button") && startDragging()}>
        <span class={`tracker-dot ${recording ? "on" : ""}`} />
        <span class="tracker-title">{recording ? title || "Call" : "Call ended"}</span>
        {id ? (
          <span class="tracker-timer" title={recording ? "How long this call has run" : "How long the call ran"}>
            {clock(recording ? elapsed(startedAt, now) : ranFor)}
          </span>
        ) : null}
        {id ? (
          <button class="tracker-link" title="Open this meeting in Lin Flow" onClick={() => call("tracker_open_note", { id })}>
            Open
          </button>
        ) : null}
        <button class="icon" title="Hide the panel. It comes back with the next recording, or from the menu bar." onClick={() => call("tracker_hide")}>
          <Close />
        </button>
      </div>
      <div class="chat-body">
        {turns.length === 0 && updates.length === 0 && !pending ? (
          <div class="chat-empty">{id ? "About once a minute, what the call is talking about shows up here by itself. Ask about the call or for feedback any time. Claude answers through your Claude Code, so your question and the newest part of the transcript go to Anthropic, like your Claude chats. Without it, the local model answers on this Mac." : "The chat opens with the next meeting note."}</div>
        ) : null}
        {stream(turns, updates).map((item) =>
          item.kind === "update" ? (
            // Quieter than an answer: no bubble, a stamp of where the call was.
            <div key={`u${item.update.postedAt}`} class="chat-update">
              <span class="chat-update-at">{clock(item.update.at)}</span>
              <div>
                {item.update.subject ? <div class="chat-update-subject">{item.update.subject}</div> : null}
                <div>{item.update.text}</div>
              </div>
            </div>
          ) : (
            <div key={item.turn.askedAt}>
              <div class="chat-msg mine">{shortQuestion(item.turn.question)}</div>
              <div class="chat-msg">
                <Markdown text={item.turn.answer} />
                {item.turn.by ? <div class="chat-by">{item.turn.by}</div> : null}
              </div>
            </div>
          ),
        )}
        {pending ? (
          <div>
            <div class="chat-msg mine">{shortQuestion(pending)}</div>
            {streaming ? (
              <div class="chat-msg">
                <Markdown text={streaming} />
              </div>
            ) : (
              <div class="chat-msg thinking">Thinking…</div>
            )}
          </div>
        ) : null}
        {error ? <div class="chat-error">{error}</div> : null}
        <div ref={end} />
      </div>
      <div class="chat-quick">
        {QUICK.map(([label, q]) => (
          // A brief needs only the invite and John's notes, so it works before anyone speaks.
          <button key={label} disabled={!id || asking || (!heard && q !== BRIEF[1])} onClick={() => send(q)} title={q}>
            {label}
          </button>
        ))}
      </div>
      <div class="chat-input">
        <input
          placeholder={asking ? "Thinking…" : "Ask about the call…"}
          value={text}
          disabled={!id}
          onInput={(e) => setText(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.isComposing) send(text);
          }}
        />
      </div>
      <Grip />
    </div>
  );
}

followSkin();
render(<Panel />, document.getElementById("root")!);

// The design jig: the dev server only, and only when asked for with `?jig`.
if (import.meta.env.DEV && new URLSearchParams(location.search).has("jig")) import("./jig").then((j) => j.startJig("chat"));
