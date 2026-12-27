import { renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { LiveTranscriptUpdate, Meeting } from "../lib/types";
import { loadFixture } from "../contracts/loadFixture";

const backend = vi.hoisted(() => ({ all: null as unknown, send: (_: unknown) => {} }));
vi.mock("../lib/ipc", async (original) => ({ ...(await original<object>()), getLiveTranscript: async () => backend.all }));
vi.mock("../lib/events", async (original) => ({
  ...(await original<object>()),
  onLiveTranscriptChanged: async (handler: (u: unknown) => void) => {
    backend.send = handler;
    return () => {};
  },
}));

import { useTranscript } from "./useTranscript";
import { useMeetingStore } from "../stores/meetingStore";
import { useSpeakerStore } from "../stores/speakerStore";
import { useTranscriptStore } from "../stores/transcriptStore";

afterEach(() => useMeetingStore.setState({ activeMeeting: null }));

it("shows the backend's lines and speakers, whatever the window had before", async () => {
  const all = loadFixture<LiveTranscriptUpdate>("transcript_changed");
  backend.all = all;
  useTranscriptStore.getState().putSegments([{ ...all.lines[0], id: "old" }]);
  useMeetingStore.setState({ activeMeeting: { id: "m" } as Meeting });
  renderHook(() => useTranscript());
  const ids = () => useTranscriptStore.getState().segments.map((s) => s.id);
  await vi.waitFor(() => expect(ids()).toEqual(["a", "b"]));
  expect(useSpeakerStore.getState().speakers["them:S1"].display_name).toBe("Alice");
  backend.send({ meeting_id: "m", seq: all.seq + 1, full: false, lines: [{ ...all.lines[0], id: "c" }], removed: ["b"] });
  expect(ids()).toEqual(["a", "c"]);
});
