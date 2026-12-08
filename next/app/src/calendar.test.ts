import { describe, expect, it } from "vitest";
import type { CalendarEventView } from "./api";
import { canStart, dayLabel, invited } from "./views/Calendar";

const ev = (n: number, named = false): CalendarEventView => ({
  id: "x",
  title: "Invented",
  startsAt: "2026-03-02T17:00:00Z",
  endsAt: "2026-03-02T17:30:00Z",
  attendees: Array.from({ length: n }, (_, i) => ({ name: named && i === 0 ? "Dana Ortiz" : undefined, email: `p${i}@example.com` })),
  now: false,
});

describe("calendar", () => {
  it("names who was invited, short", () => {
    expect(invited(ev(0))).toBe("");
    expect(invited(ev(2, true))).toBe("Dana Ortiz, p1");
    expect(invited(ev(6, true))).toBe("Dana Ortiz, p1, p2 and 3 more");
    expect(invited(ev(6), 6)).toBe("p0, p1, p2, p3, p4, p5");
  });
  it("offers Start note on the meeting on now that has no note", () => {
    expect(canStart({ ...ev(1), now: true })).toBe(true);
    expect(canStart({ ...ev(1), now: true, noteId: "n1" })).toBe(false);
    expect(canStart(ev(1))).toBe(false);
  });
  it("labels the day", () => {
    const now = new Date(2026, 2, 2, 9, 0);
    expect(dayLabel(new Date(2026, 2, 2, 23, 0).toISOString(), now)).toBe("Today");
    expect(dayLabel(new Date(2026, 2, 3, 0, 30).toISOString(), now)).toBe("Tomorrow");
  });
});
