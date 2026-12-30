import { describe, expect, it } from "vitest";
import { DEFAULT_DEEPGRAM_CONFIG, deepgramModelLabel, readDeepgramConfig } from "./deepgramConfig";

describe("readDeepgramConfig", () => {
  it("completes a partial config with the defaults", () => {
    expect(readDeepgramConfig(undefined)).toEqual(DEFAULT_DEEPGRAM_CONFIG);
    expect(readDeepgramConfig({ model: "flux-general-en", keyterms: ["Zed"] })).toEqual({ ...DEFAULT_DEEPGRAM_CONFIG, model: "flux-general-en", keyterms: ["Zed"] });
  });

  it("moves a model meetings no longer have to Flux Multilingual, and drops the options it had", () => {
    const saved = { model: "nova-3", smart_format: true, endpointing: 300, diarize: true, numerals: true, keyterms: ["NexQ"] };
    expect(readDeepgramConfig(saved)).toEqual({ model: "flux-general-multi", profanity_filter: false, numerals: true, keyterms: ["NexQ"] });
  });
});

it("a model is named as the pickers name it", () => {
  expect(deepgramModelLabel("flux-general-multi")).toBe("Flux Multilingual");
  expect(deepgramModelLabel("nova-3")).toBe("nova-3");
});
