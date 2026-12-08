// Today's and tomorrow's meetings from the calendar, so John can see which meeting a call will be
// tied to, who was invited, start a note for the one on now, and open the note each one left.

import { useEffect, useState } from "preact/hooks";
import { call, type CalendarEventView, type CalendarView } from "../api";
import { NavCalendar } from "../icons";

const time = (iso: string) => new Date(iso).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

/** "Today", "Tomorrow", then the weekday and date. */
export function dayLabel(iso: string, now = new Date()): string {
  const d = new Date(iso);
  const days = Math.round((new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime() - new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime()) / 86_400_000);
  if (days === 0) return "Today";
  if (days === 1) return "Tomorrow";
  return d.toLocaleDateString([], { weekday: "long", month: "short", day: "numeric" });
}

/** "Pat Lee, Sam Roe and 4 more", from names or the address before the @. */
export function invited(e: CalendarEventView, shown = 3): string {
  const names = e.attendees.map((a) => a.name?.trim() || a.email.split("@")[0]);
  if (names.length === 0) return "";
  const more = names.length - shown;
  return more > 0 ? `${names.slice(0, shown).join(", ")} and ${more} more` : names.join(", ");
}

/** Start note shows on a meeting that is on now or about to start and has no note yet. */
export function canStart(e: CalendarEventView): boolean {
  return e.now && !e.noteId;
}

function Meeting({ e, onOpen, onStart }: { e: CalendarEventView; onOpen: (id: string) => void; onStart: (e: CalendarEventView) => void }) {
  const [open, setOpen] = useState(false);
  const over = new Date(e.endsAt).getTime() < Date.now();
  return (
    <div class={`cal-row ${e.now ? "now" : ""} ${over ? "over" : ""}`}>
      <div class="cal-time">
        {time(e.startsAt)}
        <div class="small muted">{time(e.endsAt)}</div>
      </div>
      <div style={{ flex: 1, minWidth: 0 }}>
        <div class="row" style={{ gap: 8 }}>
          <span class="cal-title">{e.title}</span>
          {e.now ? <span class="chip now">Now</span> : null}
          {e.video ? <span class="chip">{e.video}</span> : null}
        </div>
        {e.attendees.length > 0 ? (
          <div class="small muted cal-people" onClick={() => setOpen(!open)} title={open ? "Show fewer" : "Show everyone invited"}>
            {open ? invited(e, e.attendees.length) : invited(e)}
          </div>
        ) : null}
      </div>
      {canStart(e) ? (
        <button class="primary" onClick={() => onStart(e)} title="Record a note for this meeting now, named after it">
          Start note
        </button>
      ) : null}
      {e.noteId ? (
        <button onClick={() => onOpen(e.noteId!)} title="Open the note Lin Flow recorded for this meeting">
          Open note
        </button>
      ) : null}
    </div>
  );
}

export function Calendar({ onOpenNote, onError }: { onOpenNote: (id: string) => void; onError: (e: string) => void }) {
  const [view, setView] = useState<CalendarView | null>(null);
  const [loading, setLoading] = useState(false);

  const load = (refresh: boolean) => {
    setLoading(true);
    call<CalendarView>("calendar_day", { refresh })
      .then(setView)
      .catch((e) => onError(String(e)))
      .finally(() => setLoading(false));
  };
  useEffect(() => {
    load(false);
    // Keeps "Now" and new notes current while the section is open.
    const t = setInterval(() => load(false), 60_000);
    return () => clearInterval(t);
  }, []);

  const [starting, setStarting] = useState(false);
  const start = (e: CalendarEventView) => {
    if (starting) return;
    setStarting(true);
    call<string>("start_calendar_note", { event: e.id })
      .then(onOpenNote)
      .catch((err) => onError(String(err)))
      .finally(() => setStarting(false));
  };

  const groups: [string, CalendarEventView[]][] = [];
  for (const e of view?.events ?? []) {
    const label = dayLabel(e.startsAt);
    const g = groups.find(([l]) => l === label);
    if (g) g[1].push(e);
    else groups.push([label, [e]]);
  }

  return (
    <div class="section">
      <div class="section-head">
        <h1>Calendar</h1>
        <span class="spacer" />
        <button onClick={() => load(true)} disabled={loading || view?.enabled === false}>
          {loading ? "Reading…" : "Refresh"}
        </button>
      </div>
      {view?.error ? <div class="banner warning">Lin Flow could not read your calendar: {view.error}</div> : null}
      {view && !view.enabled ? (
        <div class="empty centered">
          <div class="glyph">
            <NavCalendar />
          </div>
          <h2>Calendar is off</h2>
          Turn on "Name notes after the calendar meeting" in Settings to see your meetings here.
        </div>
      ) : view && groups.length === 0 && !view.error ? (
        <div class="empty centered">
          <div class="glyph">
            <NavCalendar />
          </div>
          <h2>No meetings today or tomorrow</h2>
          Meetings on your Google Calendar show up here, read with the gws command on this computer.
        </div>
      ) : (
        <div class="scroll cal">
          {groups.map(([label, events]) => (
            <div key={label}>
              <div class="cal-day">{label}</div>
              {events.map((e) => (
                <Meeting key={e.id} e={e} onOpen={onOpenNote} onStart={start} />
              ))}
            </div>
          ))}
          <div class="small muted cal-foot">A call that starts during one of these, or up to 10 minutes before, records under its name.</div>
        </div>
      )}
    </div>
  );
}
