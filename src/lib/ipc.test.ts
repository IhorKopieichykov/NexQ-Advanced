import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invoke(...args),
}));

import { generateAssist, startCapturePerParty, testAzureMaiConnection } from "./ipc";
import type { PartyAudioConfig } from "./types";
import { useTranscriptStore } from "../stores/transcriptStore";

describe("generateAssist", () => {
  beforeEach(() => {
    invoke.mockReset();
    invoke.mockResolvedValue(undefined);
  });

  it("sends a fresh request id and leaves the running meeting's transcript to the backend", async () => {
    useTranscriptStore.setState({ segments: [{ id: "a", text: "hello", speaker: "Them", timestamp_ms: 1, is_final: true }] } as never);
    await generateAssist("Assist");
    await generateAssist("Assist");
    const [first, second] = invoke.mock.calls.map((call) => call[1]);
    expect(invoke.mock.calls[0][0]).toBe("generate_assist");
    expect(typeof first.requestId).toBe("string");
    expect(first.requestId).not.toBe(second.requestId);
    expect("transcriptSegments" in first).toBe(false);
  });

  it("sends the source pills only when the caller has them (no pills = automatic = no sources)", async () => {
    useTranscriptStore.setState({ segments: [] } as never);
    await generateAssist("Assist");
    expect("sources" in invoke.mock.calls[0][1]).toBe(false);
    await generateAssist("Assist", "Who is Dana?", { sources: { library: true, tools: false } });
    expect(invoke.mock.calls[1][1].sources).toEqual({ library: true, tools: false });
  });

  it("marks an automatic summary as background, and leaves every other request without the flag", async () => {
    useTranscriptStore.setState({ segments: [] } as never);
    await generateAssist("MeetingSummary", undefined, { pastMeetingId: "m1", background: true });
    await generateAssist("MeetingSummary", undefined, { pastMeetingId: "m1" });
    expect(invoke.mock.calls[0][1].background).toBe(true);
    expect("background" in invoke.mock.calls[1][1]).toBe(false);
  });

  it("names the picked transcript lines by id and sends no text of them in the question", async () => {
    useTranscriptStore.setState({ segments: [{ id: "a", text: "hello", speaker: "Them", timestamp_ms: 1, is_final: true }] } as never);
    await generateAssist("Assist", undefined, { selectedSegmentIds: ["a"] });
    expect(invoke.mock.calls[0][1].selectedSegmentIds).toEqual(["a"]);
    expect(invoke.mock.calls[0][1].customQuestion).toBeUndefined();
    await generateAssist("Assist");
    await generateAssist("Assist", undefined, { selectedSegmentIds: [] });
    expect("selectedSegmentIds" in invoke.mock.calls[1][1]).toBe(false);
    expect("selectedSegmentIds" in invoke.mock.calls[2][1]).toBe(false);
  });

  it("sends who asked only for a live question, never for picked lines or a past meeting", async () => {
    await generateAssist("Assist", "Why?", { askedBy: "Alice" });
    await generateAssist("Assist", "Why?", { askedBy: "Alice", pastMeetingId: "m1" });
    await generateAssist("Assist", "Why?", { askedBy: "Alice", selectedSegmentIds: ["l1"] });
    await generateAssist("Assist", "Why?", { askedBy: null });
    expect(invoke.mock.calls[0][1].askedBy).toBe("Alice");
    for (const n of [1, 2, 3]) expect("askedBy" in invoke.mock.calls[n][1]).toBe(false);
  });

  it("uses the caller's request id and transcript segments", async () => {
    const segments = [{ id: "s1", text: "past", speaker: "You", timestamp_ms: 5 }];

    await generateAssist("BookmarkSuggestions", "Find moments", {
      requestId: "req-42",
      transcriptSegments: segments,
    });

    expect(invoke).toHaveBeenCalledWith("generate_assist", {
      mode: "BookmarkSuggestions",
      customQuestion: "Find moments",
      transcriptSegments: JSON.stringify(segments),
      requestId: "req-42",
    });
  });

  it("sends a picked scope, and nothing for the default", async () => {
    const scope = { kind: "minutes" as const, since_ms: 100, minutes: 5, label: "Last 5 min" };
    await generateAssist("Recap", undefined, { requestId: "r", scope });
    expect(invoke.mock.calls[0][1].scope).toEqual(scope);

    await generateAssist("Recap", undefined, { scope: { kind: "default", since_ms: null, label: "" } });
    await generateAssist("Recap", undefined, { scope: null });
    expect("scope" in invoke.mock.calls[1][1]).toBe(false);
    expect("scope" in invoke.mock.calls[2][1]).toBe(false);
  });
});

describe("startCapturePerParty", () => {
  const you: PartyAudioConfig = { role: "You", device_id: "Mic", is_input_device: true, stt_provider: "cartesia" };
  const them: PartyAudioConfig = { role: "Them", device_id: "Room mic", is_input_device: true, stt_provider: "cartesia" };

  beforeEach(() => {
    invoke.mockReset();
    invoke.mockResolvedValue(undefined);
  });

  it("asks the backend to skip the You transcriber when told to", async () => {
    await startCapturePerParty(you, them, { skipYouStt: true });
    expect(invoke).toHaveBeenCalledWith("start_capture_per_party", {
      youConfig: JSON.stringify(you),
      themConfig: JSON.stringify(them),
      skipYouStt: true,
    });
  });

  it("starts both transcribers by default", async () => {
    await startCapturePerParty(you, them);
    expect(invoke.mock.calls[0][1].skipYouStt).toBe(false);
  });
});

describe("testAzureMaiConnection", () => {
  beforeEach(() => {
    invoke.mockReset();
    invoke.mockResolvedValue(true);
  });

  it("uses the dedicated command with key and region in camel case", async () => {
    await expect(testAzureMaiConnection("speech-key", "swedencentral")).resolves.toBe(true);
    expect(invoke).toHaveBeenCalledExactlyOnceWith("test_azure_mai_connection", {
      key: "speech-key",
      region: "swedencentral",
    });
  });
});
