import { beforeEach, describe, expect, it } from "vitest";
import { resolveAsker } from "./questionAsker";
import { useSpeakerStore } from "../stores/speakerStore";
import { showPeople, addPeople, changePerson } from "../test/speakers";

const speakers = () => useSpeakerStore.getState().speakers;

beforeEach(() => {
  useSpeakerStore.getState().reset();
});

describe("resolveAsker", () => {
  it("says nothing for one unnamed voice on the other side (no 'Them asked' on every card)", () => {
    showPeople("you", "them");
    expect(resolveAsker("them", speakers())).toBeNull();
    addPeople("them:S1");
    expect(resolveAsker("them:S1", speakers())).toBeNull();
    showPeople("room");
    expect(resolveAsker("room", speakers())).toBeNull();
  });

  it("names an unnamed person only when two or more people speak on that side", () => {
    showPeople("you", "them");
    addPeople("them:S1");
    addPeople("them:S2");
    expect(resolveAsker("them:S2", speakers())).toMatchObject({ name: "Speaker 2", named: false });
    showPeople();
    addPeople("speaker_0");
    expect(resolveAsker("speaker_0", speakers())).toBeNull();
    addPeople("speaker_1");
    expect(resolveAsker("speaker_1", speakers())).toMatchObject({ name: "Speaker 2", named: false });
  });

  it("always names a person who has a name, with their color", () => {
    showPeople("you", "them");
    addPeople("them:S1");
    changePerson("them:S1", { display_name: "Alice" });
    const asker = resolveAsker("them:S1", speakers());
    expect(asker).toMatchObject({ key: "them:S1", name: "Alice", named: true });
    expect(asker?.color).toBeTruthy();
  });

  it("a renamed 'Them' counts as a name (the one interviewer)", () => {
    showPeople("you", "them");
    changePerson("them", { display_name: "Dana" });
    expect(resolveAsker("them", speakers())).toMatchObject({ name: "Dana", named: true });
  });

  it("follows a name given after the question was asked", () => {
    showPeople("you", "them");
    addPeople("them:S1");
    addPeople("them:S2");
    const key = "them:S2";
    expect(resolveAsker(key, speakers())?.name).toBe("Speaker 2");
    changePerson(key, { display_name: "Bob" });
    expect(resolveAsker(key, speakers())?.name).toBe("Bob");
  });

  it("is nothing for a speaker the store no longer has, or no key", () => {
    showPeople("you", "them");
    expect(resolveAsker("them:S9", speakers())).toBeNull();
    expect(resolveAsker(null, speakers())).toBeNull();
    expect(resolveAsker(undefined, speakers())).toBeNull();
  });
});
