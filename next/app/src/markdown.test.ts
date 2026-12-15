import { describe, expect, it } from "vitest";
import { blocks } from "./markdown";

describe("blocks", () => {
  it("reads a numbered list as numbered items", () => {
    expect(blocks("The three:\n1. Ontology\n2) Briefs\n- loose")).toEqual([
      { kind: "paragraph", text: "The three:" },
      { kind: "number", n: 1, text: "Ontology" },
      { kind: "number", n: 2, text: "Briefs" },
      { kind: "bullet", text: "loose" },
    ]);
  });

  it("leaves a year or a time at the start of a line as text", () => {
    expect(blocks("2026 was busy")[0].kind).toBe("paragraph");
    expect(blocks("10:28 she said")[0].kind).toBe("paragraph");
  });
});
