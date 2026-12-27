import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({ get: async () => undefined, set: async () => {} }),
}));

import { useMeetingStore } from "./meetingStore";
import { useSpeakerStore } from "./speakerStore";
import type { LivePersonRef, Meeting } from "../lib/types";
import { addPeople, changePerson } from "../test/speakers";

const calls = new Map<string, Record<string, unknown>>();
const alice: LivePersonRef = { id: "p-alice", name: "Alice", color: "#112233", is_self: false };

beforeAll(() => {
  mockWindows("launcher");
  mockIPC((cmd, args) => {
    calls.set(cmd, args as Record<string, unknown>);
    return [];
  });
});
beforeEach(() => {
  calls.clear();
  useSpeakerStore.getState().reset();
  useMeetingStore.setState({ activeMeeting: { id: "m1", title: "Standup" } as Meeting, isRecording: true });
  addPeople("them:S2");
});
afterEach(() => {
  useMeetingStore.getState().stopTimer();
  useMeetingStore.setState({ activeMeeting: null, currentView: "launcher", isRecording: false });
  useSpeakerStore.getState().reset();
});

/** The speaker goes by the name of the person whose voice it is. */
function showMatch(band: "high" | "confirmed") {
  const { display_name, color = "" } = useSpeakerStore.getState().speakers["them:S2"];
  const live_match = { ...alice, band, placeholder: display_name, placeholder_color: color };
  changePerson("them:S2", { display_name: alice.name, color: alice.color, live_match });
}

async function savedSpeakers(): Promise<Array<{ speaker_id: string; display_name: string; color: string | null }>> {
  await useMeetingStore.getState().endMeetingFlow();
  const json = calls.get("save_meeting_speakers")?.speakersJson as string | undefined;
  expect(json).toBeDefined();
  return JSON.parse(json as string);
}

describe("saving the speakers of a meeting that had live matches", () => {
  it("saves a matched name as the name it replaced, so the match is not mistaken for a typed name", async () => {
    const before = useSpeakerStore.getState().speakers["them:S2"];
    showMatch("high");
    const saved = await savedSpeakers();
    const row = saved.find((s) => s.speaker_id === "them:S2");
    expect(row?.display_name).toBe(before.display_name);
    expect(row?.color).toBe(before.color);
  });

  it("saves a name you typed over a match as typed", async () => {
    showMatch("high");
    changePerson("them:S2", { display_name: "Alicia", typed: true, live_match: undefined });
    const saved = await savedSpeakers();
    expect(saved.find((s) => s.speaker_id === "them:S2")?.display_name).toBe("Alicia");
  });

  it("saves a name you accepted from Alice? as it is", async () => {
    showMatch("confirmed");
    const saved = await savedSpeakers();
    expect(saved.find((s) => s.speaker_id === "them:S2")?.display_name).toBe("Alice");
  });

  it("saves an unanswered Alice? under the speaker's own name", async () => {
    const before = useSpeakerStore.getState().speakers["them:S2"];
    changePerson("them:S2", { live_suggestion: alice });
    const saved = await savedSpeakers();
    expect(saved.find((s) => s.speaker_id === "them:S2")?.display_name).toBe(before.display_name);
  });
});
