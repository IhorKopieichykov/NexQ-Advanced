import { beforeEach, describe, expect, it } from "vitest";
import { useSpeakerStore } from "../stores/speakerStore";
import { addPeople, changePerson, showPeople } from "../test/speakers";
import { findPersonByName, joinedOnTheWay, lineKindOf, peopleForKind, speakersToSave } from "./lineSpeaker";
import type { TranscriptSegment } from "./types";

const speakers = () => useSpeakerStore.getState();
const people = (kind: "remote" | "person" = "remote") => peopleForKind(kind, speakers().speakers);

beforeEach(() => showPeople("you", "them", "them:S1", "them:S2"));

describe("a typed name", () => {
  it("matches an existing person's shown name, ignoring case and edge spaces", () => {
    changePerson("them:S2", { display_name: "Erin Kay" });
    const shown = (p: { name: string }) => p.name;
    expect(findPersonByName("  erin kay ", people(), shown)?.key).toBe("them:S2");
    expect(findPersonByName("Erin", people(), shown)).toBeNull();
    expect(findPersonByName("   ", people(), shown)).toBeNull();
    changePerson("them:S2", { joined_into: "them:S1" });
    expect(findPersonByName("Erin Kay", people(), shown)).toBeNull();
  });
});

describe("kinds of line", () => {
  it("only the other people can be changed", () => {
    expect(lineKindOf({ speaker: "User", speaker_id: "you" })).toBeNull();
    expect(lineKindOf({ speaker: "Them", speaker_id: "__pending" })).toBeNull();
    expect(lineKindOf({ speaker: "Them", speaker_id: "room" })).toBeNull();
    expect(lineKindOf({ speaker: "Them", speaker_id: "them" })).toBe("remote");
    expect(lineKindOf({ speaker: "Them", speaker_id: "speaker_1" })).toBe("person");
  });

  it("lists the remote voices, or the diarized people, of the meeting", () => {
    expect(people().map((p) => p.key)).toEqual(["them:S1", "them:S2"]);
    addPeople("speaker_0", "speaker_1");
    expect(people("person").map((p) => p.key)).toEqual(["speaker_0", "speaker_1"]);
  });
});

describe("joins", () => {
  it("are followed one after the other, and never endlessly", () => {
    expect(joinedOnTheWay("a", { a: "b", b: "c" })).toEqual(["a", "b"]);
    expect(joinedOnTheWay("c", { a: "b", b: "c" })).toEqual([]);
    expect(joinedOnTheWay("a", { a: "b", b: "a" })).toEqual(["a", "b"]);
  });
});

describe("what gets saved", () => {
  it("leaves out a person made by hand that no line has", () => {
    addPeople("them:X1");
    const line = (speaker_tag: string) => ({ id: "a", speaker: "Them", speaker_id: "them", speaker_tag }) as TranscriptSegment;
    const saved = (tag: string) => speakersToSave(speakers().getRemoteSpeakers(), [line(tag)]).map((s) => s.id);
    expect(saved("X1")).toEqual(["them:S1", "them:S2", "them:X1"]);
    expect(saved("S1")).toEqual(["them:S1", "them:S2"]);
  });
});
