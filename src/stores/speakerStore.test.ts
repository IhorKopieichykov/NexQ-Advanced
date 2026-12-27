import { beforeEach, describe, expect, it, vi } from "vitest";

const ipc = vi.hoisted(() => ({ editLiveTranscript: vi.fn(async (_meetingId: string, _edit: unknown) => {}) }));
vi.mock("../lib/ipc", () => ipc);

import { resolveAsker } from "../lib/questionAsker";
import { addPeople, changePerson, showPeople } from "../test/speakers";
import { useSpeakerStore } from "./speakerStore";

const store = () => useSpeakerStore.getState();

beforeEach(() => {
  ipc.editLiveTranscript.mockClear();
  showPeople("you", "them", "them:S1", "them:S2");
});

describe("the speakers of the meeting", () => {
  it("keeps the people behind Them out of the stats and filters", () => {
    expect(store().getAllSpeakers().map((s) => s.id)).toEqual(["you", "them"]);
    expect(store().getRemoteSpeakers().map((s) => s.id)).toEqual(["them:S1", "them:S2"]);
  });

  it("lists nobody whose lines all went to another person, and shows that person as the asker", () => {
    addPeople("them:S3");
    changePerson("them:S2", { joined_into: "them:S1" });
    expect(store().getRemoteSpeakers().map((s) => s.id)).toEqual(["them:S1", "them:S3"]);
    expect(resolveAsker("them:S2", store().speakers)).toMatchObject({ key: "them:S1" });
    changePerson("them:S3", { joined_into: "them:S1" });
    // One unnamed person is left on that side.
    expect(resolveAsker("them:S1", store().speakers)).toBeNull();
  });

  it("sends what the user does to the backend and changes nothing by itself", async () => {
    const before = store().speakers;
    store().renameSpeaker("them:S1", "Erin");
    store().confirmSuggestion("them:S1");
    store().rejectSuggestion("them:S2");
    store().dismissNaming();
    await vi.waitFor(() => expect(ipc.editLiveTranscript).toHaveBeenCalledTimes(4));
    expect(ipc.editLiveTranscript.mock.calls.map(([, edit]) => edit)).toEqual([
      { kind: "rename", key: "them:S1", name: "Erin" },
      { kind: "confirm", key: "them:S1" },
      { kind: "reject", key: "them:S2" },
      { kind: "stop_asking" },
    ]);
    expect(store().speakers).toBe(before);
  });
});
