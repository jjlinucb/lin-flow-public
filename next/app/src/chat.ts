// The call chat's quick prompts and the order of its messages, kept apart from the panel page so
// they can be tested.

import type { ChatUpdate, QuestionTurn } from "./api";

/** Before or at the start of a call: what it is, who is on it, what to say. With a notes folder
 * set, Claude reads the prep there. */
export const BRIEF: [string, string] = [
  "Brief me",
  "Brief me for this meeting: what it is about, who is on it and what each of them cares about, what I should say or bring, and what to listen for. Use the invite and my notes.",
];

/** One click, one question: what John reaches for most in the middle of a call. */
export const QUICK: [string, string][] = [
  BRIEF,
  ["What did I miss?", "What happened in the last few minutes? Two or three short bullets."],
  ["What should I say?", "Given where the conversation is right now, what is a good thing for me to say or ask next? Give one or two options."],
  ["How am I doing?", "Give me quick, honest feedback on how I am coming across in this call so far, and one thing to do better in the rest of it."],
];

/** A quick prompt shows as its label, the way John clicked it; anything typed shows as typed. */
export function shortQuestion(q: string): string {
  return QUICK.find(([, full]) => full === q)?.[0] ?? q;
}

/** One message in the chat: a question John asked with its answer, or a minute update. */
export type ChatItem = { kind: "turn"; turn: QuestionTurn } | { kind: "update"; update: ChatUpdate };

/** The chat as one stream, oldest first: John's questions and the minute updates by the time each
 * arrived. At the same second the update comes first, since the question was asked seeing it. */
export function stream(turns: QuestionTurn[], updates: ChatUpdate[]): ChatItem[] {
  const items: [number, number, ChatItem][] = [
    ...updates.map((update): [number, number, ChatItem] => [Date.parse(update.postedAt) || 0, 0, { kind: "update", update }]),
    ...turns.map((turn): [number, number, ChatItem] => [Date.parse(turn.askedAt) || 0, 1, { kind: "turn", turn }]),
  ];
  return items.sort((a, b) => a[0] - b[0] || a[1] - b[1]).map(([, , item]) => item);
}

/// Seconds a call has run: from when its recording began to now. Zero when the start is unknown
/// or not a date, and never negative when the two clocks disagree.
export function elapsed(startedAt: string | null | undefined, now: number): number {
  const began = startedAt ? Date.parse(startedAt) : NaN;
  return Number.isFinite(began) ? Math.max(0, Math.floor((now - began) / 1000)) : 0;
}
