// A jig for the call panel's look: a throwaway panel of sliders, shown only by the dev server
// with `?jig` on the address (tracker.tsx imports it under `import.meta.env.DEV`, so it is never
// in a build). Each control moves one `--cc-*` token in styles.css. Send posts the values that
// changed to the dev server (`/__jig` in vite.config.ts), which the chat building this watches.

import { render } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";

type Kind = "chat" | "main" | "pill";

/** `root` puts the token on the page's root, where the color tokens are worked out. */
type Control =
  | { key: string; label: string; group: string; min: number; max: number; step: number; unit: string; start: number; before: number; root?: boolean }
  | { key: string; label: string; group: string; options: [string, string][]; start: string; before: string; root?: boolean };

const SYSTEM = '-apple-system, system-ui, sans-serif';
const ROUNDED = 'ui-rounded, "SF Pro Rounded", -apple-system, system-ui, sans-serif';
const SERIF = 'ui-serif, "New York", Georgia, serif';
const MONO = 'ui-monospace, "SF Mono", Menlo, monospace';

/** The whole app's look: the same controls in every jig, and one value each in styles.css, so the
 *  windows cannot drift apart (John, 2026-12-15: "the overall screen needs to be consistent").
 *  Only what the look was `before` differs by window. */
const shared = (kind: Kind): Control[] => {
  const b = kind === "main" ? { ah: 211, al: 50, th: 240, ts: 0, soft: 0.2, glass: 0.94 } : { ah: 211, al: 64, th: 240, ts: 4, soft: 0.55, glass: kind === "pill" ? 0.92 : 0.94 };
  return [
    { group: "Whole app · changes every screen", key: "--accent-h", label: "Accent color", min: 0, max: 360, step: 1, unit: "", start: 200, before: b.ah, root: true },
    { group: "Whole app · changes every screen", key: "--accent-l", label: "Accent brightness", min: 30, max: 70, step: 1, unit: "%", start: 35, before: b.al, root: true },
    { group: "Whole app · changes every screen", key: "--tint-h", label: "Tint color", min: 0, max: 360, step: 1, unit: "", start: 209, before: b.th, root: true },
    { group: "Whole app · changes every screen", key: "--tint-s", label: "Tint strength", min: 0, max: 40, step: 1, unit: "%", start: 20, before: b.ts, root: true },
    { group: "Whole app · changes every screen", key: "--soft", label: "Secondary text strength", min: 0.3, max: 1, step: 0.02, unit: "", start: 1, before: b.soft, root: true },
    { group: "Whole app · changes every screen", key: "--glass-a", label: "Floating glass darkness", min: 0.55, max: 1, step: 0.01, unit: "", start: 0.69, before: b.glass, root: true },
    { group: "Whole app · changes every screen", key: "--head-font", label: "Heading font", options: [["Rounded", ROUNDED], ["System", SYSTEM], ["Serif", SERIF], ["Mono", MONO]], start: ROUNDED, before: SYSTEM, root: true },
    { group: "Flow · changes every screen", key: "--flow-wash", label: "Color wash on the main window", min: 0, max: 1, step: 0.05, unit: "", start: 0.45, before: 0, root: true },
    { group: "Flow · changes every screen", key: "--flow-edge", label: "Color ring on the glass", min: 0, max: 1, step: 0.05, unit: "", start: 0.75, before: 0, root: true },
    { group: "Flow · changes every screen", key: "--flow-fill", label: "Blue and violet in buttons and numbers", min: 0, max: 100, step: 5, unit: "%", start: 85, before: 0, root: true },
    { group: "Flow · changes every screen", key: "--flow-speed", label: "Drift time (lower is faster)", min: 4, max: 40, step: 1, unit: "s", start: 16, before: 16, root: true },
  ];
};

/** `start` is what styles.css holds now; `before` is the panel as it shipped on 2026-12-15. */
const CHAT: Control[] = [
  { group: "Panel", key: "--cc-radius", label: "Panel corners", min: 0, max: 28, step: 1, unit: "px", start: 10, before: 12 },
  { group: "Panel", key: "--cc-pad", label: "Room around things", min: 6, max: 24, step: 1, unit: "px", start: 12, before: 10 },
  { group: "Type", key: "--cc-size", label: "Text size", min: 11, max: 17, step: 0.5, unit: "px", start: 12, before: 12.5 },
  { group: "Type", key: "--cc-leading", label: "Line spacing", min: 1.2, max: 1.8, step: 0.05, unit: "", start: 1.2, before: 1.45 },
  { group: "Panel", key: "--cc-seam", label: "Header seam glow", min: 0, max: 1, step: 0.05, unit: "", start: 1, before: 0 },
  { group: "Messages", key: "--cc-answer-fill", label: "Answer bubble fill", min: 0, max: 0.2, step: 0.01, unit: "", start: 0.05, before: 0.09 },
  { group: "Messages", key: "--cc-mine-fill", label: "My question fill", min: 0.3, max: 1, step: 0.05, unit: "", start: 0.5, before: 0.85 },
  { group: "Messages", key: "--cc-bubble-radius", label: "Bubble corners", min: 4, max: 22, step: 1, unit: "px", start: 17, before: 12 },
  { group: "Buttons and box", key: "--cc-chip-radius", label: "Button corners", min: 4, max: 18, step: 1, unit: "px", start: 10, before: 12 },
  { group: "Buttons and box", key: "--cc-input-pad", label: "Question box height", min: 5, max: 14, step: 1, unit: "px", start: 7, before: 7 },
  { group: "Motion", key: "--cc-pulse", label: "Recording dot pulse", min: 0, max: 10, step: 1, unit: "px", start: 5, before: 0 },
];

/** The main window. Sizes are multiples of the plain look it shipped with on 2026-12-15. */
const MAIN: Control[] = [
  { group: "Size", key: "--type", label: "Text size", min: 0.7, max: 1.3, step: 0.01, unit: "", start: 0.85, before: 1 },
  { group: "Size", key: "--room", label: "Room around things", min: 0.3, max: 1.8, step: 0.05, unit: "", start: 0.6, before: 1 },
  { group: "Size", key: "--round", label: "Corners", min: 0, max: 12, step: 0.1, unit: "", start: 7, before: 1 },
  { group: "Surfaces", key: "--line-l", label: "Lines and chips (lower is stronger)", min: 65, max: 96, step: 0.5, unit: "%", start: 78, before: 90, root: true },
];
/** The pill. Its window is 40 points tall, so the pill can be at most 34. */
const PILL: Control[] = [
  { group: "Pill", key: "--pill-h", label: "Pill height", min: 22, max: 34, step: 1, unit: "px", start: 27, before: 34 },
  { group: "Pill", key: "--pill-text", label: "Text size", min: 10, max: 15, step: 0.5, unit: "px", start: 14, before: 13.5 },
  { group: "Pill", key: "--pill-round", label: "Roundness", min: 0, max: 1, step: 0.05, unit: "", start: 1, before: 1 },
  { group: "Pill", key: "--pill-gap", label: "Gap between parts", min: 2, max: 12, step: 1, unit: "px", start: 5, before: 7 },
  { group: "Pill", key: "--pill-button-l", label: "Button brightness", min: 15, max: 50, step: 1, unit: "%", start: 23, before: 30 },
];
const MAIN_BEFORE_ONLY: Record<string, string> = { "--accent-s": "100%" };

/** The message spring: damping below 1 overshoots, at 1 and above it settles without a bounce. */
const SPRING = { damping: { start: 0.92, before: 1 }, response: { start: 0.62, before: 0 } };
/** Tokens the before view also needs that no control moves. */
const BEFORE_ONLY: Record<string, string> = { "--accent-s": "100%" };

/** A spring's position over time, as points from 0 to 1 that may pass 1 on the way. */
function spring(damping: number, points = 40): number[] {
  const w = 2 * Math.PI;
  const out: number[] = [];
  for (let i = 0; i <= points; i++) {
    const t = (i / points) * 1.6;
    let x: number;
    if (damping < 1) {
      const wd = w * Math.sqrt(1 - damping * damping);
      x = 1 - Math.exp(-damping * w * t) * (Math.cos(wd * t) + ((damping * w) / wd) * Math.sin(wd * t));
    } else {
      x = 1 - Math.exp(-w * t) * (1 + w * t);
    }
    out.push(x);
  }
  out[points] = 1;
  return out;
}

const easing = (damping: number) =>
  `linear(${spring(damping)
    .map((x) => x.toFixed(3))
    .join(", ")})`;



function Jig({ kind }: { kind: Kind }) {
  const CONTROLS = [...shared(kind), ...(kind === "chat" ? CHAT : kind === "main" ? MAIN : PILL)];
  const chat = kind === "chat";
  const [values, setValues] = useState<Record<string, number | string>>(() => Object.fromEntries(CONTROLS.map((c) => [c.key, c.start])));
  const [damping, setDamping] = useState(SPRING.damping.start);
  const [response, setResponse] = useState(SPRING.response.start);
  const [before, setBefore] = useState(false);
  const [sent, setSent] = useState("");
  const [open, setOpen] = useState(true);
  const [pos, setPos] = useState<{ x: number; y: number }>(() => {
    try {
      return JSON.parse(localStorage.getItem(`jig-position-${kind}`) ?? "") as { x: number; y: number };
    } catch {
      return { x: kind === "main" ? Math.max(16, window.innerWidth - 350) : 16, y: 16 };
    }
  });
  const drag = useRef<{ dx: number; dy: number } | null>(null);

  // Every change goes straight onto the page.
  useEffect(() => {
    const style = document.body.style;
    const root = document.documentElement.style;
    for (const c of CONTROLS) {
      const v = before ? c.before : values[c.key];
      (c.root ? root : style).setProperty(c.key, "unit" in c ? `${v}${c.unit}` : String(v));
    }
    for (const [k, v] of Object.entries(chat ? BEFORE_ONLY : MAIN_BEFORE_ONLY)) before ? root.setProperty(k, v) : root.removeProperty(k);
    if (!chat) return;
    for (const [k, v] of Object.entries(BEFORE_ONLY)) before ? style.setProperty(k, v) : style.removeProperty(k);
    style.setProperty("--cc-pop-ms", before ? "0ms" : `${Math.round(response * 1000)}ms`);
    style.setProperty("--cc-pop-ease", before ? "linear" : easing(damping));
  }, [values, damping, response, before]);

  const changed: string[] = [];
  for (const c of CONTROLS) if (values[c.key] !== c.start) changed.push(`${c.label} (${c.key}): ${c.start} → ${"options" in c ? c.options.find((o) => o[1] === values[c.key])?.[0] : values[c.key]}${"unit" in c ? c.unit : ""}`);
  if (chat && damping !== SPRING.damping.start) changed.push(`Message spring damping: ${SPRING.damping.start} → ${damping}`);
  if (chat && response !== SPRING.response.start) changed.push(`Message spring response: ${SPRING.response.start}s → ${response}s`);

  const reset = () => {
    setValues(Object.fromEntries(CONTROLS.map((c) => [c.key, c.start])));
    setDamping(SPRING.damping.start);
    setResponse(SPRING.response.start);
  };

  const replay = () => {
    for (const m of document.querySelectorAll<HTMLElement>(".chat-msg")) {
      m.style.animation = "none";
      void m.offsetWidth;
      m.style.animation = "";
    }
  };

  const send = async () => {
    const body = { at: new Date().toISOString(), kind, changed, values: chat ? { ...values, damping, response, ease: easing(damping) } : values };
    try {
      const r = await fetch("/__jig", { method: "POST", body: JSON.stringify(body) });
      setSent(r.ok ? `Sent ${changed.length} change${changed.length === 1 ? "" : "s"}. Claude is applying them.` : "Could not send.");
    } catch {
      setSent("Could not send.");
    }
  };

  const curve = spring(damping);
  const path = curve.map((x, i) => `${i === 0 ? "M" : "L"}${((i / (curve.length - 1)) * 100).toFixed(1)},${(34 - x * 26).toFixed(1)}`).join(" ");
  const groups = [...new Set(CONTROLS.map((c) => c.group))];

  return (
    <div class="jig" style={{ left: `${pos.x}px`, top: `${pos.y}px` }}>
      <div
        class="jig-bar"
        onPointerDown={(e) => {
          if ((e.target as HTMLElement).closest("button")) return;
          (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
          drag.current = { dx: e.clientX - pos.x, dy: e.clientY - pos.y };
        }}
        onPointerMove={(e) => {
          if (!drag.current) return;
          setPos({ x: Math.max(0, Math.min(window.innerWidth - 60, e.clientX - drag.current.dx)), y: Math.max(0, Math.min(window.innerHeight - 30, e.clientY - drag.current.dy)) });
        }}
        onPointerUp={() => {
          drag.current = null;
          localStorage.setItem(`jig-position-${kind}`, JSON.stringify(pos));
        }}
      >
        <b>{chat ? "Call chat jig" : kind === "main" ? "Main window jig" : "Pill jig"}</b>
        <span class="jig-count">{changed.length} changed</span>
        <button onClick={() => setOpen(!open)}>{open ? "Fold" : "Open"}</button>
      </div>
      {open ? (
        <div class="jig-body">
          <div class="jig-row jig-top">
            <button class={before ? "on" : ""} onClick={() => setBefore(!before)}>
              {before ? "Showing: before" : "Showing: new"}
            </button>
            <button onClick={reset}>Reset all</button>
          </div>
          {groups.map((g) => (
            <div key={g}>
              <div class="jig-group">{g}</div>
              {CONTROLS.filter((c) => c.group === g).map((c) => (
                <label class="jig-row" key={c.key}>
                  <span class="jig-label">{c.label}</span>
                  {"options" in c ? (
                    <select value={String(values[c.key])} onChange={(e) => setValues({ ...values, [c.key]: e.currentTarget.value })}>
                      {c.options.map(([name, v]) => (
                        <option key={name} value={v}>
                          {name}
                        </option>
                      ))}
                    </select>
                  ) : (
                    <>
                      <input type="range" min={c.min} max={c.max} step={c.step} value={Number(values[c.key])} onInput={(e) => setValues({ ...values, [c.key]: Number(e.currentTarget.value) })} />
                      <span class="jig-value">
                        {values[c.key]}
                        {c.unit}
                      </span>
                    </>
                  )}
                  <button class="jig-reset" title="Back to where it started" disabled={values[c.key] === c.start} onClick={(e) => (e.preventDefault(), setValues({ ...values, [c.key]: c.start }))}>
                    ↺
                  </button>
                </label>
              ))}
              {chat && g === "Motion" ? (
                <>
                  <label class="jig-row">
                    <span class="jig-label">Message bounce (damping)</span>
                    <input type="range" min={0.3} max={1.2} step={0.02} value={damping} onInput={(e) => setDamping(Number(e.currentTarget.value))} />
                    <span class="jig-value">{damping}</span>
                    <button class="jig-reset" disabled={damping === SPRING.damping.start} onClick={(e) => (e.preventDefault(), setDamping(SPRING.damping.start))}>
                      ↺
                    </button>
                  </label>
                  <label class="jig-row">
                    <span class="jig-label">Message speed (response)</span>
                    <input type="range" min={0} max={0.9} step={0.02} value={response} onInput={(e) => setResponse(Number(e.currentTarget.value))} />
                    <span class="jig-value">{response}s</span>
                    <button class="jig-reset" disabled={response === SPRING.response.start} onClick={(e) => (e.preventDefault(), setResponse(SPRING.response.start))}>
                      ↺
                    </button>
                  </label>
                  <div class="jig-row">
                    <svg viewBox="0 0 100 40" class="jig-curve">
                      <line x1="0" x2="100" y1="8" y2="8" />
                      <path d={path} />
                    </svg>
                    <button onClick={replay}>Replay</button>
                  </div>
                </>
              ) : null}
            </div>
          ))}
          <div class="jig-row jig-send">
            <button class="primary" disabled={changed.length === 0} onClick={send}>
              Send to Claude
            </button>
            <span>{sent}</span>
          </div>
        </div>
      ) : null}
    </div>
  );
}

const CSS = `
.jig { position: fixed; z-index: 9999; width: 330px; max-width: calc(100vw - 16px); max-height: calc(100vh - 16px); display: flex; flex-direction: column;
  background: #fbfbfd; color: #1d1f24; border-radius: 12px; box-shadow: 0 10px 40px rgba(0,0,0,.35), 0 0 0 1px rgba(0,0,0,.12); font: 12.5px/1.35 -apple-system, system-ui, sans-serif; }
.jig-bar { display: flex; align-items: center; gap: 8px; padding: 9px 10px 9px 12px; cursor: grab; border-bottom: 1px solid #e3e5ea; touch-action: none; user-select: none; }
.jig-count { flex: 1; color: #2d3139; font-size: 11.5px; }
.jig-body { overflow-y: auto; padding: 6px 12px 12px; }
.jig-group { margin: 12px 0 4px; font-weight: 700; font-size: 11px; letter-spacing: .06em; text-transform: uppercase; color: #3c55c8; }
.jig-row { display: flex; align-items: center; gap: 8px; padding: 3px 0; }
.jig-top { padding-top: 6px; }
.jig-label { flex: 0 0 128px; }
.jig { user-select: none; }
.jig-row input[type=range] { flex: 1; min-width: 0; accent-color: #3c55c8; }
.jig-value { flex: 0 0 44px; text-align: right; font-variant-numeric: tabular-nums; color: #2d3139; }
.jig button { background: #e9ebf1; color: #1d1f24; border: none; border-radius: 7px; padding: 4px 9px; font: inherit; cursor: pointer; }
.jig button.on { background: #1d1f24; color: #fff; }
.jig button.primary { background: #3c55c8; color: #fff; padding: 7px 14px; font-weight: 600; }
.jig button:disabled { opacity: .35; cursor: default; }
.jig .jig-reset { padding: 2px 6px; }
.jig select { flex: 1; font: inherit; padding: 3px; }
.jig-curve { flex: 1; height: 44px; background: #f0f1f5; border-radius: 6px; }
.jig-curve path { fill: none; stroke: #3c55c8; stroke-width: 1.5; }
.jig-curve line { stroke: #c5c8d2; stroke-width: .6; stroke-dasharray: 2 2; }
.jig-send { margin-top: 12px; }
body.jig-stage { display: flex; align-items: center; justify-content: center; min-height: 100vh; background: linear-gradient(135deg, #8fa3c8, #e8e4dc 45%, #c9b8d8) !important; }
.jig-stage.tracker #root { width: 320px; height: 460px; resize: both; overflow: hidden; border-radius: var(--cc-radius); box-shadow: 0 20px 60px rgba(0,0,0,.45); }
.jig-stage .tracker-panel { height: 100%; }
`;

/** Puts the panel on a stage the size of its window, with something behind it for the glass. */
export function startJig(kind: Kind) {
  const style = document.createElement("style");
  style.textContent = CSS;
  document.head.append(style);
  if (kind !== "main") document.body.classList.add("jig-stage");
  const host = document.createElement("div");
  document.body.append(host);
  render(<Jig kind={kind} />, host);
}
