// The skin every window wears: one attribute on the page's root, which styles.css answers with
// its own set of look tokens. The main window applies it from its settings; the pill, the toasts
// and the call panel call `followSkin`, which asks for it again whenever the settings change.

import { call, onEvent } from "./api";

export const SKINS: { id: string; name: string; note: string }[] = [
  { id: "current", name: "Current", note: "The color flow and dark glass" },
  { id: "holiday", name: "Holiday", note: "Pine, berry red and gold, with a little snow" },
  { id: "linwud", name: "Lin WUD", note: "John's brand: dusk blue and rust on salt white" },
];

export function applySkin(skin: string | undefined) {
  const root = document.documentElement;
  if (skin && skin !== "current" && SKINS.some((s) => s.id === skin)) root.dataset.skin = skin;
  else delete root.dataset.skin;
}

export function followSkin() {
  const load = () => call<string>("skin").then(applySkin, () => {});
  load();
  onEvent((e) => {
    if (e.type === "settingsChanged") load();
  });
}
