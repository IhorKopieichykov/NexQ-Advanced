// The overlay window keeps its own stores between meetings; a new meeting must
// start from nothing there (it used to show every earlier meeting's transcript).

import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({ get: async () => undefined, set: async () => {}, onKeyChange: async () => () => {} }),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));

import { resetMeetingScopedStores, roomVoicesToldApart } from "./resetMeeting";
import { useTranscriptStore } from "./transcriptStore";
import { useSpeakerStore } from "./speakerStore";
import { useStreamStore } from "./streamStore";
import { useConfigStore } from "./configStore";
import { addPeople } from "../test/speakers";

describe("resetMeetingScopedStores", () => {
  it("clears the previous meeting's transcript, speakers and answers", async () => {
    useTranscriptStore.getState().putSegments([{
      id: "them_1_acc_1",
      text: "Last meeting's line",
      speaker: "Them",
      speaker_id: "them",
      timestamp_ms: 1_000,
      is_final: true,
      confidence: 0.9,
    }]);
    addPeople("speaker_16");
    useStreamStore.getState().startStream("old", { mode: "Assist", model: "m", provider: "p" });

    await resetMeetingScopedStores();

    expect(useTranscriptStore.getState().segments).toEqual([]);
    expect(useStreamStore.getState().running).toEqual([]);
    expect(useStreamStore.getState().responseHistory).toEqual([]);
    expect(useSpeakerStore.getState().speakers).toEqual({});
  });
});

describe("people in a room", () => {
  it("are told apart when the setting is on and the voice model is on this PC, else there is a single Room", () => {
    for (const [enabled, speakerModelReady, apart] of [[true, true, true], [false, true, false], [true, false, false]]) {
      useConfigStore.setState({ speakers: { enabled, recognizePeople: false }, speakerModelReady });
      expect(roomVoicesToldApart()).toBe(apart);
    }
  });
});
