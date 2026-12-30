import { describe, expect, it } from "vitest";
import { sttSetupBlockMessage, SttSetupBlockedError, modelReady, sttSetupBlockText, sttSetupIssues } from "./sttSetup";
import type { LocalSTTEngineInfo, MeetingAudioConfig, PartyAudioConfig, STTProviderType } from "./types";

const engine = (id: string, downloaded: boolean): LocalSTTEngineInfo => ({
  engine: id,
  name: id,
  description: "",
  models: [
    { id: "m", engine: id, name: "m", size_bytes: 1, accuracy_rating: 1, speed_rating: 1, is_streaming: true, is_downloaded: downloaded },
  ],
});
const party = (role: "You" | "Them", provider: STTProviderType, input: boolean): PartyAudioConfig => ({
  role,
  device_id: "default",
  is_input_device: input,
  stt_provider: provider,
});
const cfg = (you: STTProviderType, them: STTProviderType, themInput = false): MeetingAudioConfig => ({
  you: party("You", you, true),
  them: party("Them", them, themInput),
  recording_enabled: false,
});

describe("sttSetupIssues", () => {
  it("raises nothing while the downloaded models are not known yet", () => {
    expect(sttSetupIssues(cfg("parakeet_tdt", "parakeet_tdt"), null)).toEqual({});
    expect(sttSetupIssues(cfg("parakeet_tdt", "parakeet_tdt"), [])).toEqual({});
  });

  it("marks a side on the local engine with no downloaded model, and only that side", () => {
    const issues = sttSetupIssues(cfg("deepgram", "parakeet_tdt"), [engine("parakeet_tdt", false)]);
    expect(issues.you).toBeUndefined();
    expect(issues.them).toMatchObject({ side: "them" });
  });

  it("is ready once a model of the engine is downloaded", () => {
    expect(modelReady([engine("parakeet_tdt", false)], "parakeet_tdt")).toBe(false);
    expect(modelReady([engine("parakeet_tdt", true)], "parakeet_tdt")).toBe(true);
    expect(modelReady([engine("another", true)], "parakeet_tdt")).toBe(false);
    expect(sttSetupIssues(cfg("parakeet_tdt", "parakeet_tdt"), [engine("parakeet_tdt", true)])).toEqual({});
  });

  it("never marks a cloud engine, with or without models", () => {
    for (const p of ["deepgram", "cartesia"] as const) {
      expect(sttSetupIssues(cfg(p, p), [engine("parakeet_tdt", false)])).toEqual({});
    }
  });

  it("checks only the room in an in-person meeting", () => {
    expect(sttSetupIssues(cfg("parakeet_tdt", "deepgram", true), [engine("parakeet_tdt", false)], "in_person")).toEqual({});
  });

  it("names the sides in the refusal", () => {
    const issues = sttSetupIssues(cfg("parakeet_tdt", "parakeet_tdt"), [engine("parakeet_tdt", false)]);
    expect(sttSetupBlockText(issues)).toBe(`You and Them: ${sttSetupBlockMessage()}`);
    expect(new SttSetupBlockedError(issues).message).toBe(`You and Them: ${sttSetupBlockMessage()}`);
    expect(sttSetupBlockText({ them: issues.them }, "in_person")).toBe(`Room: ${sttSetupBlockMessage()}`);
  });
});
