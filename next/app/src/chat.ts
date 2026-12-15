// The call chat's quick prompts, kept apart from the panel page so they can be tested.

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
