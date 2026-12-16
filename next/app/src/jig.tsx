// A jig for the call panel's look: a throwaway panel of sliders, shown only by the dev server
// with `?jig` on the address (tracker.tsx imports it under `import.meta.env.DEV`, so it is never
// in a build). Each control moves one `--cc-*` token in styles.css. Send posts the values that
// changed to the dev server (`/__jig` in vite.config.ts), which the chat building this watches.

import { render } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { applySkin, SKINS } from "./skin";

type Kind = "chat" | "main" | "pill";

/** `root` puts the token on the page's root, where the color tokens are worked out. */
/** `skin` marks a control whose start is the picked skin's value: left at its start, the jig takes
 *  it off the page so the skin's own tokens (and their dark versions) decide. */
type Control =
  | { key: string; label: string; group: string; min: number; max: number; step: number; unit: string; start: number; before: number; root?: boolean; skin?: boolean }
  | { key: string; label: string; group: string; options: [string, string][]; start: string; before: string; root?: boolean; skin?: boolean }
  | { key: string; label: string; group: string; color: true; start: string; before: string; root?: boolean; skin?: boolean };

/** Each skin's colors as styles.css holds them: the accent and tint as hue, strength and
 *  brightness, the wash's five blobs, the ring's six stops, the deep band's two far colors and
 *  the snow. Keep in step with the skin blocks in styles.css. */
type Look = { ah: number; as: number; al: number; th: number; ts: number; wash: string[]; ring: string[]; deep: [string, string]; snow: number };
const LOOKS: Record<string, Look> = {
  current: { ah: 200, as: 82, al: 35, th: 209, ts: 20, wash: ["#ee9dda", "#94c3f6", "#9c92f1", "#ffd1a0", "#bfdbd4"], ring: ["#e4578e", "#ffd1a0", "#bfdbd4", "#94c3f6", "#9c92f1", "#ee9dda"], deep: ["#2b4bff", "#8a38f5"], snow: 0 },
  holiday: { ah: 354, as: 70, al: 40, th: 150, ts: 16, wash: ["#f2a3ab", "#a6d6b6", "#f4d78c", "#f6c4bf", "#b8decb"], ring: ["#d0283e", "#f6ecd6", "#2e8a55", "#e8b949", "#f6ecd6", "#1d6b3f"], deep: ["#b3122e", "#1d6b3f"], snow: 0.75 },
  linwud: { ah: 205, as: 43, al: 33, th: 28, ts: 24, wash: ["#9ccbe8", "#d6c9b9", "#9ccbe8", "#e3d8c9", "#d6c9b9"], ring: ["#9ccbe8", "#305a78", "#d6c9b9", "#9e4f2a", "#6a5a4a", "#ece2d5"], deep: ["#305a78", "#6a5a4a"], snow: 0 },
};
const WASH_NAMES = ["bottom left", "top right", "bottom", "top", "right edge"];

/** The picked skin's colors, as controls. */
const skinColors = (skin: string): Control[] => {
  const k = LOOKS[skin] ?? LOOKS.current;
  const c = LOOKS.current;
  const g = "Skin colors · changes every screen";
  return [
    ...k.wash.map((v, i): Control => ({ group: g, key: `--wash-${i + 1}`, label: `Wash, ${WASH_NAMES[i]}`, color: true, start: v, before: c.wash[i], root: true, skin: true })),
    ...k.ring.map((v, i): Control => ({ group: g, key: `ring-${i}`, label: `Glass ring, stop ${i + 1}`, color: true, start: v, before: c.ring[i], root: true, skin: true })),
    { group: g, key: "--deep-a", label: "Buttons and numbers, middle", color: true, start: k.deep[0], before: c.deep[0], root: true, skin: true },
    { group: g, key: "--deep-b", label: "Buttons and numbers, end", color: true, start: k.deep[1], before: c.deep[1], root: true, skin: true },
    { group: g, key: "--snow-a", label: "Snow (Holiday)", min: 0, max: 1, step: 0.05, unit: "", start: k.snow, before: 0, root: true, skin: true },
  ];
};

const SYSTEM = '-apple-system, system-ui, sans-serif';
const ROUNDED = 'ui-rounded, "SF Pro Rounded", -apple-system, system-ui, sans-serif';
const SERIF = 'ui-serif, "New York", Georgia, serif';
const MONO = 'ui-monospace, "SF Mono", Menlo, monospace';

/** The whole app's look: the same controls in every jig, and one value each in styles.css, so the
 *  windows cannot drift apart (John, 2026-12-15: "the overall screen needs to be consistent").
 *  Only what the look was `before` differs by window. */
const shared = (kind: Kind, skin: string): Control[] => {
  const b = kind === "main" ? { ah: 211, al: 50, th: 240, ts: 0, soft: 0.2, glass: 0.94 } : { ah: 211, al: 64, th: 240, ts: 4, soft: 0.55, glass: kind === "pill" ? 0.92 : 0.94 };
  const k = LOOKS[skin] ?? LOOKS.current;
  return [
    { group: "Whole app · changes every screen", key: "--accent-h", label: "Accent color", min: 0, max: 360, step: 1, unit: "", start: k.ah, before: b.ah, root: true, skin: true },
    { group: "Whole app · changes every screen", key: "--accent-s", label: "Accent strength", min: 0, max: 100, step: 1, unit: "%", start: k.as, before: 100, root: true, skin: true },
    { group: "Whole app · changes every screen", key: "--accent-l", label: "Accent brightness", min: 25, max: 70, step: 1, unit: "%", start: k.al, before: b.al, root: true, skin: true },
    { group: "Whole app · changes every screen", key: "--tint-h", label: "Tint color", min: 0, max: 360, step: 1, unit: "", start: k.th, before: b.th, root: true, skin: true },
    { group: "Whole app · changes every screen", key: "--tint-s", label: "Tint strength", min: 0, max: 40, step: 1, unit: "%", start: k.ts, before: b.ts, root: true, skin: true },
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
const MAIN_BEFORE_ONLY: Record<string, string> = {};

/** The message spring: damping below 1 overshoots, at 1 and above it settles without a bounce. */
const SPRING = { damping: { start: 0.92, before: 1 }, response: { start: 0.62, before: 0 } };
/** Tokens the before view also needs that no control moves. */
const BEFORE_ONLY: Record<string, string> = {};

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



const controlsFor = (kind: Kind, skin: string) => [...shared(kind, skin), ...(kind === "chat" ? CHAT : kind === "main" ? MAIN : PILL), ...skinColors(skin)];

function Jig({ kind }: { kind: Kind }) {
  // The dev server has no service: the mock keeps the skin in the browser, so every preview page
  // and every jig shares it.
  const [skin, setSkinState] = useState(() => new URLSearchParams(location.search).get("skin") ?? localStorage.getItem("linflow-skin") ?? "current");
  const CONTROLS = controlsFor(kind, skin);
  const chat = kind === "chat";
  const [values, setValues] = useState<Record<string, number | string>>(() => Object.fromEntries(CONTROLS.map((c) => [c.key, c.start])));
  /** A new skin starts its colors over at that skin's values and keeps every other change. */
  const pickSkin = (next: string) => {
    setSkinState(next);
    localStorage.setItem("linflow-skin", next);
    // The address's `?skin=` wins in the mock, so it follows the pick or the page would put the
    // old skin back the next time it reloads its settings.
    const url = new URL(location.href);
    if (url.searchParams.has("skin")) {
      url.searchParams.set("skin", next);
      history.replaceState(null, "", url);
    }
    applySkin(next);
    const fresh = controlsFor(kind, next).filter((c) => c.skin);
    setValues((v) => ({ ...v, ...Object.fromEntries(fresh.map((c) => [c.key, c.start])) }));
  };
  useEffect(() => applySkin(skin), []);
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
      if (c.key.startsWith("ring-")) continue;
      const v = before ? c.before : values[c.key];
      const target = c.root ? root : style;
      if (c.skin && !before && v === c.start) target.removeProperty(c.key);
      else target.setProperty(c.key, "unit" in c ? `${v}${c.unit}` : String(v));
      if (c.key === "--deep-a" || c.key === "--deep-b") {
        const glass = c.key.replace("--deep", "--glass-deep");
        if (c.skin && !before && v === c.start) root.removeProperty(glass);
        else root.setProperty(glass, String(v));
      }
    }
    // The ring is one gradient made of its stops, run back to the first so it loops.
    const ring = CONTROLS.filter((c) => c.key.startsWith("ring-"));
    const stops = ring.map((c) => String(before ? c.before : values[c.key]));
    if (!before && ring.every((c) => values[c.key] === c.start)) root.removeProperty("--flow");
    else root.setProperty("--flow", `linear-gradient(90deg, ${[...stops, stops[0]].join(", ")})`);
    for (const [k, v] of Object.entries(chat ? BEFORE_ONLY : MAIN_BEFORE_ONLY)) before ? root.setProperty(k, v) : root.removeProperty(k);
    if (!chat) return;
    for (const [k, v] of Object.entries(BEFORE_ONLY)) before ? style.setProperty(k, v) : style.removeProperty(k);
    style.setProperty("--cc-pop-ms", before ? "0ms" : `${Math.round(response * 1000)}ms`);
    style.setProperty("--cc-pop-ease", before ? "linear" : easing(damping));
  }, [values, damping, response, before, skin]);

  const changed: string[] = [];
  if (skin !== "current") changed.push(`Skin being tuned: ${skin}`);
  for (const c of CONTROLS) if (values[c.key] !== c.start) changed.push(`${c.label} (${c.key}): ${c.start} → ${"options" in c ? c.options.find((o) => o[1] === values[c.key])?.[0] : values[c.key]}${"unit" in c ? c.unit : ""}`);
  if (chat && damping !== SPRING.damping.start) changed.push(`Message spring damping: ${SPRING.damping.start} → ${damping}`);
  if (chat && response !== SPRING.response.start) changed.push(`Message spring response: ${SPRING.response.start}s → ${response}s`);

  const reset = () => {
    setValues(Object.fromEntries(CONTROLS.map((c) => [c.key, c.start])));
    setBefore(false);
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
    const body = { at: new Date().toISOString(), kind, skin, changed, values: chat ? { ...values, damping, response, ease: easing(damping) } : values };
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
          <div class="jig-group">Skin</div>
          <div class="jig-row jig-skins">
            {SKINS.map((k) => (
              <button key={k.id} class={skin === k.id ? "on" : ""} onClick={() => pickSkin(k.id)}>
                {k.name}
              </button>
            ))}
          </div>
          {groups.map((g) => (
            <div key={g}>
              <div class="jig-group">{g}</div>
              {CONTROLS.filter((c) => c.group === g).map((c) => (
                <label class="jig-row" key={c.key}>
                  <span class="jig-label">{c.label}</span>
                  {"color" in c ? (
                    <>
                      <input type="color" value={String(values[c.key])} onInput={(e) => setValues({ ...values, [c.key]: e.currentTarget.value })} />
                      <span class="jig-value jig-hex">{values[c.key]}</span>
                    </>
                  ) : "options" in c ? (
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
.jig-skins button { flex: 1; }
.jig-row input[type=color] { flex: 1; min-width: 0; height: 22px; padding: 0; border: 1px solid #d5d8df; border-radius: 5px; background: none; }
.jig-hex { flex: 0 0 62px; font-family: ui-monospace, monospace; font-size: 11px; }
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
