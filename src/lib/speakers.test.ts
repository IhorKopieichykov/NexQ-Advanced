import { describe, expect, it } from "vitest";
import { readSpeakers, speakerMemoryWanted } from "./speakers";

describe("the speakers setting", () => {
  it("reads a saved value, and what an older version saved with it is left out", () => {
    expect(readSpeakers({ enabled: true, localOnly: true })).toEqual({ enabled: true, recognizePeople: false });
    expect(readSpeakers({ enabled: true, recognizePeople: "yes" })).toMatchObject({ recognizePeople: false });
    expect(readSpeakers({ enabled: true, recognizePeople: true })).toMatchObject({ recognizePeople: true });
    expect(readSpeakers(undefined)).toBeNull();
  });

  it("speaker memory never runs while speakers are off", () => {
    expect(speakerMemoryWanted({ enabled: true, recognizePeople: true })).toBe(true);
    expect(speakerMemoryWanted({ enabled: false, recognizePeople: true })).toBe(false);
    expect(speakerMemoryWanted({ enabled: true, recognizePeople: false })).toBe(false);
  });
});
