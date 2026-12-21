// Settings, in the groups the Mac app uses: Dictation, Notetaker, Skin, App.

import { useEffect, useState } from "preact/hooks";
import { call, type Settings as S, type SettingsView, type UpdateView } from "../api";
import { SKINS } from "../skin";

export function Settings({ view, recorded, onChange, onError }: { view: SettingsView | null; recorded: { raw?: string | null; label?: string | null } | null; onChange: (s: S) => void; onError: (e: string) => void }) {
  // Which talk key Record is listening for: the first, the second, or none.
  const [recording, setRecording] = useState<"first" | "second" | null>(null);
  useEffect(() => setRecording(null), [recorded]);
  if (!view) return <div class="section" />;
  const s = view.settings;
  const set = <K extends keyof S>(k: K, v: S[K]) => onChange({ ...s, [k]: v });
  const fail = (e: unknown) => onError(String(e));
  const isMac = view.platform === "mac";

  return (
    <div class="section">
      <div class="section-head">
        <h1>Settings</h1>
      </div>
      <div class="form">
        {!view.trusted ? (
          <div class="banner warning" style={{ borderRadius: 8, marginTop: 14 }}>
            Lin Flow needs Accessibility and Input Monitoring to hear the talk key and paste.
            <span class="spacer" />
            <button onClick={() => call("request_access")}>Open the request</button>
          </div>
        ) : null}

        <h2>Dictation</h2>
        <div class="group">
          <TalkKey
            label="Hold to talk"
            help="Any key, combination or extra mouse button. Escape cancels a recording."
            value={view.hotkey}
            options={view.hotkeyPresets}
            recording={recording === "first"}
            onPick={(raw) => call("set_hotkey", { raw }).catch(fail)}
            onRecord={() => {
              setRecording("first");
              call("record_hotkey", { second: false });
            }}
            onCancel={() => {
              call("cancel_record_hotkey");
              setRecording(null);
            }}
          />
          <TalkKey
            label="Second talk key"
            help="Works beside the first, for a mouse: set a mouse button to send it."
            value={view.secondHotkey}
            options={[["", "None"], ...withCurrent(view.hotkeyPresets.filter(([raw]) => raw !== view.hotkey), view.secondHotkey, view.secondHotkeyLabel)]}
            recording={recording === "second"}
            onPick={(raw) => call("set_second_hotkey", { raw }).catch(fail)}
            onRecord={() => {
              setRecording("second");
              call("record_hotkey", { second: true });
            }}
            onCancel={() => {
              call("cancel_record_hotkey");
              setRecording(null);
            }}
          />
          <div class="field">
            <span class="label">
              Model
              <span class="help">{view.models.find((m) => m.id === s.modelID)?.note}</span>
            </span>
            <select value={s.modelID} onChange={(e) => set("modelID", e.currentTarget.value)}>
              {view.models.map((m) => (
                <option value={m.id}>
                  {m.label}
                  {m.installed ? "" : ` (download ${m.sizeMb} MB)`}
                </option>
              ))}
            </select>
          </div>
          <div class="field">
            <span class="label">
              Language
              <span class="help">Parakeet is English only. Whisper takes any two-letter code, or auto.</span>
            </span>
            <input value={s.language} style={{ width: 80 }} onChange={(e) => set("language", e.currentTarget.value.trim() || "en")} />
          </div>
          <div class="field">
            <span class="label">
              Cleanup
              <span class="help">None pastes the engine's words as they came. Light fixes fillers, dictionary spellings and punctuation instantly.</span>
            </span>
            <select value={s.cleanupLevel} onChange={(e) => set("cleanupLevel", e.currentTarget.value as S["cleanupLevel"])}>
              <option value="none">None</option>
              <option value="light">Light</option>
            </select>
          </div>
          <Toggle label="Spoken commands (“new line”, “question mark”)" value={s.spokenCommands} onChange={(v) => set("spokenCommands", v)} />
          <Toggle label="Numbers as digits (“twenty two” becomes 22)" value={s.numbersAsDigits} onChange={(v) => set("numbersAsDigits", v)} />
          <Toggle label="Add a space after each dictation" value={s.trailingSpace} onChange={(v) => set("trailingSpace", v)} />
          <div class="field">
            <span class="label">
              When you fix pasted text
              <span class="help">Lin Flow reads back the field it pasted into and turns a word you fix into a dictionary correction. Editing a dictation here does the same.</span>
            </span>
            <select value={s.learnCorrections} onChange={(e) => set("learnCorrections", e.currentTarget.value as S["learnCorrections"])}>
              <option value="auto">Learn on its own, ask when unsure</option>
              <option value="ask">Always ask first</option>
              <option value="off">Don't learn</option>
            </select>
          </div>
          <div class="field">
            <span class="label">Keep dictation audio for</span>
            <input type="number" min={0} max={365} step={5} value={s.audioRetentionDays} style={{ width: 70 }} onChange={(e) => set("audioRetentionDays", Math.max(0, Number(e.currentTarget.value) || 0))} />
            <span class="muted">days</span>
          </div>
        </div>

        <h2>Notetaker</h2>
        <div class="group">
          <Toggle label="Offer to record when a call starts" help="When Zoom, Teams, Meet in a browser or another call app picks up the microphone." value={s.offerMeetingNotes} onChange={(v) => set("offerMeetingNotes", v)} />
          <Toggle label="Name notes after the calendar meeting" help="When a call starts during a meeting on your Google Calendar, the note takes the meeting's name, time and invitees. Read with the gws command on this computer." value={s.calendarMeetings} onChange={(v) => set("calendarMeetings", v)} />
          <Toggle label="Record calendar meetings without asking" help="Start the note as soon as the call app picks up the microphone during a calendar meeting, instead of offering. Make sure everyone on the call is fine being recorded." value={s.recordCalendarMeetings} onChange={(v) => set("recordCalendarMeetings", v)} />
          <Toggle label="Keep meeting audio files" help="About 115 MB per hour per side. The transcript, notes and summary are always kept." value={s.keepMeetingAudio} onChange={(v) => set("keepMeetingAudio", v)} />
          <Toggle label="Transcribe the recording again when a meeting ends" help="The live transcript keeps up by cutting every few seconds. Afterwards the saved audio is transcribed whole and replaces it." value={s.transcribeAfterMeeting} onChange={(v) => set("transcribeAfterMeeting", v)} />
          <Toggle label="Write running notes during a meeting" help="Every minute or so, a few bullets on what was just said." value={s.runningNotes} onChange={(v) => set("runningNotes", v)} />
          <Toggle label="Show the call chat during a meeting" help="A chat at the edge of the screen: ask about the call or for feedback, answered from what has been said so far. Share one window, not the whole screen, to keep it off the call. Reopen it from the menu bar." value={s.callTracker} onChange={(v) => set("callTracker", v)} />
          <Toggle label="Post a minute update in the call chat" help="About once a minute the chat says what the call is talking about, without being asked. Written by the local model on this Mac. A minute on the same subject posts nothing." value={s.chatUpdates} onChange={(v) => set("chatUpdates", v)} />
          <Toggle label="Answer the call chat with Claude" help="Questions you type in the call chat go to Claude Opus through your own signed-in Claude Code, with the newest part of the transcript, so they reach Anthropic like your Claude chats. Running notes, the tracker and summaries stay on this Mac. Off, or when Claude Code is missing or slow, the local model answers." value={s.chatWithClaude} onChange={(v) => set("chatWithClaude", v)} />
          <div class="field">
            <span class="label">
              Folder Claude can read
              <span class="help">Your own notes for Claude to look through when it answers the call chat: meeting prep, past meeting notes, who's who. It can read files in this folder and nothing else, and only when you ask something. Leave empty to send only the call.</span>
            </span>
            <input value={s.chatFolder} placeholder="~/Notes" style={{ width: 160 }} disabled={!s.chatWithClaude} onChange={(e) => set("chatFolder", e.currentTarget.value.trim())} />
          </div>
          <Toggle label="Tell the voices on a call apart" help="After each call, and every couple of minutes during it, the other side's lines are grouped by voice and named from who the call window shows unmuted. A voice named once is kept as a voiceprint and recognized in later calls. Rename a speaker in a note to correct or teach it. The speaker model (27 MB, WeSpeaker, CC BY 4.0) is fetched once, and the voiceprints stay on this Mac." value={s.voiceId} onChange={(v) => set("voiceId", v)} />
          <div class="field">
            <span class="label">
              Claude
              <span class="help">Meetings never use this key. Only the command line's ask and summarize read it. The call chat reaches Claude through Claude Code instead.</span>
            </span>
            <span class={view.claudeReady ? "" : "muted"}>{view.claudeReady ? "Key saved" : "No key"}</span>
          </div>
          <div class="field">
            <span class="label">
              Local model
              <span class="help">Ollama, for running notes, the call tracker, summaries and Ask, without sending anything off this computer.</span>
            </span>
            <input value={s.notesModel} style={{ width: 120 }} onChange={(e) => set("notesModel", e.currentTarget.value.trim())} />
          </div>
        </div>

        <h2>Skin</h2>
        <div class="group">
          <div class="skins" role="radiogroup" aria-label="Skin">
            {SKINS.map((k) => (
              <button key={k.id} role="radio" aria-checked={(s.skin || "current") === k.id} class={`skin-card${(s.skin || "current") === k.id ? " on" : ""}`} data-skin-preview={k.id} onClick={() => set("skin", k.id)}>
                <span class="skin-swatch" />
                <span class="skin-name">{k.name}</span>
                <span class="help">{k.note}</span>
              </button>
            ))}
          </div>
        </div>

        <h2>App</h2>
        <div class="group">
          <Toggle label="Show the floating pill" value={s.showHUD} onChange={(v) => set("showHUD", v)} />
          {isMac ? <Toggle label="Show in Dock" value={s.showInDock} onChange={(v) => set("showInDock", v)} /> : null}
          <Toggle label="Sounds" value={s.sounds} onChange={(v) => set("sounds", v)} />
          <Toggle label="Open this window when Lin Flow starts" value={s.openWindowAtLaunch} onChange={(v) => set("openWindowAtLaunch", v)} />
          <Toggle label="Start when you log in" value={s.launchAtLogin} onChange={(v) => set("launchAtLogin", v)} />
          <div class="field">
            <span class="label">
              Files
              <span class="help">{view.dataDir}</span>
            </span>
            <button onClick={() => call("open_data_folder")}>Open Data Folder</button>
            <button onClick={() => call("open_log")}>Open Log</button>
          </div>
          {isMac ? null : <Updates onError={onError} />}
        </div>
      </div>
    </div>
  );
}

/** Windows only: the Mac's app is signed on the Mac and updates from its build script. */
function Updates({ onError }: { onError: (e: string) => void }) {
  const [view, setView] = useState<UpdateView | null>(null);
  const [busy, setBusy] = useState<"" | "checking" | "updating">("");
  const check = () => {
    setBusy("checking");
    call<UpdateView>("check_update")
      .then(setView)
      .catch((e) => onError(String(e)))
      .finally(() => setBusy(""));
  };
  const update = () => {
    setBusy("updating");
    // Lin Flow quits here and opens again once the new copy is in place.
    call("install_update").catch((e) => {
      setBusy("");
      onError(String(e));
    });
  };
  const line = !view
    ? "Looks on GitHub for the newest Windows build. Nothing updates until you click Update."
    : view.error
      ? view.error
      : view.newer
        ? `A newer build is out: ${view.latest}, from ${view.published}. This one is ${view.current || "unknown"}.`
        : `Up to date: ${view.current}.`;
  return (
    <div class="field">
      <span class="label">
        Updates
        <span class="help">{busy === "updating" ? "Downloading. Lin Flow closes, updates and opens again." : line}</span>
      </span>
      {view?.newer ? (
        <button disabled={busy !== ""} onClick={update}>
          Update
        </button>
      ) : (
        <button disabled={busy !== ""} onClick={check}>
          {busy === "checking" ? "Checking…" : "Check for updates"}
        </button>
      )}
    </div>
  );
}

function Toggle({ label, help, value, onChange }: { label: string; help?: string; value: boolean; onChange: (v: boolean) => void }) {
  return (
    <label class="field">
      <span class="label">
        {label}
        {help ? <span class="help">{help}</span> : null}
      </span>
      <input type="checkbox" checked={value} onChange={(e) => onChange(e.currentTarget.checked)} />
    </label>
  );
}

/** A recorded key the presets don't list still shows as picked. */
function withCurrent(options: [string, string][], raw: string, label: string): [string, string][] {
  return raw && !options.some(([r]) => r === raw) ? [...options, [raw, label]] : options;
}

/** One talk key: pick from the list, or Record any key, keys or mouse button. */
function TalkKey(props: { label: string; help: string; value: string; options: [string, string][]; recording: boolean; onPick: (raw: string) => void; onRecord: () => void; onCancel: () => void }) {
  return (
    <div class="field">
      <span class="label">
        {props.label}
        <span class="help">{props.help}</span>
      </span>
      {props.recording ? (
        <>
          <span class="muted">Press a key, keys or mouse button…</span>
          <button onClick={props.onCancel}>Cancel</button>
        </>
      ) : (
        <>
          <select value={props.value} onChange={(e) => props.onPick(e.currentTarget.value)}>
            {props.options.map(([raw, label]) => (
              <option value={raw}>{label}</option>
            ))}
          </select>
          <button onClick={props.onRecord}>Record…</button>
        </>
      )}
    </div>
  );
}
