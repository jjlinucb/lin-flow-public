import { describe, expect, it } from "vitest";
import { BRIEF, QUICK, elapsed, shortQuestion, stream } from "./chat";

describe("call chat", () => {
  it("shows a quick prompt as its label and anything typed as typed", () => {
    for (const [label, full] of QUICK) expect(shortQuestion(full)).toBe(label);
    expect(shortQuestion("When does the Mac get the new build?")).toBe("When does the Mac get the new build?");
  });
  it("offers feedback among the quick prompts", () => {
    expect(QUICK.map(([l]) => l)).toContain("How am I doing?");
  });
  it("offers a brief first, for the start of a call", () => {
    expect(QUICK[0]).toBe(BRIEF);
    expect(shortQuestion(BRIEF[1])).toBe("Brief me");
  });
  it("puts minute updates and questions in one stream by when each arrived", () => {
    const turn = (askedAt: string) => ({ question: "q", answer: "a", askedAt });
    const update = (postedAt: string, text: string) => ({ at: 0, postedAt, subject: "", text });
    const items = stream([turn("2026-01-05T10:02:30Z"), turn("2026-01-05T10:04:00Z")], [update("2026-01-05T10:01:00Z", "one"), update("2026-01-05T10:03:00Z", "two"), update("2026-01-05T10:04:00Z", "three")]);
    expect(items.map((i) => (i.kind === "update" ? i.update.text : "asked"))).toEqual(["one", "asked", "two", "three", "asked"]);
    expect(stream([], [])).toEqual([]);
  });
  it("counts how long a call has run", () => {
    const start = "2026-01-05T10:00:00Z";
    expect(elapsed(start, Date.parse("2026-01-05T10:07:05.900Z"))).toBe(425);
    expect(elapsed(start, Date.parse("2026-01-05T09:59:00Z"))).toBe(0);
    expect(elapsed(null, 1000)).toBe(0);
    expect(elapsed("not a date", 1000)).toBe(0);
  });
});
