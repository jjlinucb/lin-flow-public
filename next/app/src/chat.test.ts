import { describe, expect, it } from "vitest";
import { QUICK, shortQuestion } from "./chat";

describe("call chat", () => {
  it("shows a quick prompt as its label and anything typed as typed", () => {
    for (const [label, full] of QUICK) expect(shortQuestion(full)).toBe(label);
    expect(shortQuestion("When does the Mac get the new build?")).toBe("When does the Mac get the new build?");
  });
  it("offers feedback among the quick prompts", () => {
    expect(QUICK.map(([l]) => l)).toContain("How am I doing?");
  });
});
