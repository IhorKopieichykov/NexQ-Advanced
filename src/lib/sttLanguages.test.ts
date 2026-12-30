import { afterEach, describe, expect, it } from "vitest";
import { setLanguage } from "../i18n";
import type { STTProviderType } from "./types";
import cases from "./autoDetectCases.json";
import {
  FLUX_MULTI_LANGUAGES,
  DEEPGRAM_MODEL_LABELS,
  STT_LANGUAGES,
  autoDetectProblem,
  cartesiaSupportsLanguage,
  sideLanguage,
  sideLanguageHint,
  supportsSTTAutoDetection,
} from "./sttLanguages";

/**
 * autoDetectCases.json is the provider/model table the Rust side checks too
 * (`detects_language`, in src-tauri/src/stt/catalog.rs).
 */
const AUTO_DETECT_CASES = cases.cases as {
  provider: STTProviderType;
  model: string;
  supported: boolean;
  name?: string;
}[];

describe("autoDetectCases.json (shared with Rust)", () => {
  it.each(AUTO_DETECT_CASES)("$provider / $model", ({ provider, model, supported, name }) => {
    expect(supportsSTTAutoDetection(provider, model)).toBe(supported);
    const problem = autoDetectProblem({ provider, localModel: model || undefined }, { deepgram: model }, "You");
    if (supported) {
      expect(problem).toBeNull();
    } else {
      expect(problem).not.toBeNull();
      expect(problem!.startsWith(`Auto-detect doesn't work with ${name}, used for You. `)).toBe(true);
    }
  });
});

describe("model labels (shared with Rust)", () => {
  it("uses the labels in autoDetectCases.json", () => {
    expect(DEEPGRAM_MODEL_LABELS).toEqual(cases.deepgramLabels);
  });
});

describe("autoDetectProblem", () => {
  it("names the side, the provider and what to change", () => {
    expect(autoDetectProblem(CTC, {}, "You")).toBe(
      "Auto-detect doesn't work with Parakeet CTC 110M, used for You. " +
      "Choose Parakeet TDT 0.6B v3, Deepgram Flux Multilingual or Cartesia for that side, or pick a language."
    );
    expect(autoDetectProblem({ provider: "deepgram" }, { deepgram: "nova-2" }, "Room")).toContain(
      "Deepgram Nova 2, used for Room"
    );
  });

  it("uses the model a side falls back to", () => {
    expect(autoDetectProblem({ provider: "parakeet_tdt" }, { parakeet: "parakeet-tdt-ctc-110m-int8" }, "You"))
      .toContain("Parakeet CTC 110M");
  });
});

describe("supportsSTTAutoDetection", () => {
  it("checks the selected model for model-dependent engines", () => {
    expect(supportsSTTAutoDetection("deepgram", "nova-3")).toBe(true);
    expect(supportsSTTAutoDetection("deepgram", "flux-general-multi")).toBe(true);
    expect(supportsSTTAutoDetection("deepgram", "flux-general-en")).toBe(false);
    expect(supportsSTTAutoDetection("parakeet_tdt", "parakeet-tdt-0.6b-v3-int8")).toBe(true);
    expect(supportsSTTAutoDetection("parakeet_tdt", "parakeet-tdt-ctc-110m-int8")).toBe(false);
  });
});

describe("cartesiaSupportsLanguage", () => {
  it("accepts every language the app lists, Russian and Ukrainian among them", () => {
    for (const { value } of STT_LANGUAGES.filter((l) => l.value !== "auto")) {
      expect(cartesiaSupportsLanguage(value), value).toBe(true);
    }
    expect(cartesiaSupportsLanguage("et-EE")).toBe(false);
  });
});

describe("sideLanguage", () => {
  it("is the side's own language, else the shared one", () => {
    expect(sideLanguage({ language: "es-ES" }, "en-US")).toBe("es-ES");
    expect(sideLanguage({ language: "auto" }, "en-US")).toBe("auto");
    // A config saved before this setting has no language.
    expect(sideLanguage({}, "en-US")).toBe("en-US");
    expect(sideLanguage({ language: "" }, "fr-FR")).toBe("fr-FR");
    expect(sideLanguage({ language: "  " }, "fr-FR")).toBe("fr-FR");
    expect(sideLanguage(null, "de-DE")).toBe("de-DE");
    expect(sideLanguage({}, "auto")).toBe("auto");
  });
});

/** A side whose model writes English only and can't detect the language. */
const CTC = { provider: "parakeet_tdt" as const, localModel: "parakeet-tdt-ctc-110m-int8" };

describe("sideLanguageHint", () => {
  const none = {};
  it("takes Ukrainian on Flux Multilingual and Cartesia, and warns about Parakeet CTC and Vietnamese", () => {
    expect(sideLanguageHint({ provider: "deepgram" }, "uk-UA", { deepgram: "flux-general-multi" })).toBeNull();
    expect(sideLanguageHint({ provider: "cartesia" }, "uk-UA", none)).toBeNull();
    expect(sideLanguageHint({ provider: "cartesia" }, "es-ES", none)).toBeNull();
    expect(
      sideLanguageHint({ provider: "parakeet_tdt", localModel: "parakeet-tdt-ctc-110m-int8" }, "es-ES", none)?.text,
    ).toMatch(/English-only/);
    expect(
      sideLanguageHint({ provider: "parakeet_tdt", localModel: "parakeet-tdt-ctc-110m-int8" }, "en-GB", none),
    ).toBeNull();
    expect(sideLanguageHint({ provider: "parakeet_tdt" }, "vi-VN", none)?.text).toMatch(/Vietnamese/);
    expect(sideLanguageHint({ provider: "deepgram" }, "vi-VN", { deepgram: "nova-3" })?.tone).toBe("info");
  });

  it("warns when Parakeet TDT v3 isn't given one of the 25 languages on NVIDIA's model card", () => {
    const parakeet = { provider: "parakeet_tdt" as const };
    // In the app's list: English, Spanish, French, German, Italian, Portuguese, Dutch, Russian, Ukrainian, Polish, Czech, Swedish.
    for (const language of ["en-US", "en-GB", "es-ES", "fr-FR", "de-DE", "it-IT", "pt-BR", "nl-NL", "ru-RU", "uk-UA", "pl-PL", "cs-CZ", "sv-SE"]) {
      expect(sideLanguageHint(parakeet, language, none), language).toBeNull();
    }
    // Not on the card: Japanese, Chinese, Korean, Hindi, Arabic, Turkish.
    for (const language of ["ja-JP", "zh-CN", "ko-KR", "hi-IN", "ar-SA", "tr-TR"]) {
      expect(sideLanguageHint(parakeet, language, none)?.text, language).toMatch(/25 European languages/);
    }
    // The model the side runs decides; Vietnamese keeps its own wording.
    expect(sideLanguageHint(parakeet, "ja-JP", { parakeet: "parakeet-tdt-0.6b-v3-int8" })?.tone).toBe("warning");
    expect(sideLanguageHint(parakeet, "vi-VN", none)?.text).toMatch(/Vietnamese/);
    expect(
      sideLanguageHint({ ...parakeet, localModel: "parakeet-tdt-ctc-110m-int8" }, "ja-JP", none)?.text,
    ).toMatch(/English-only/);
  });

  it("treats Orukeet like Parakeet TDT v3: same 25 languages, named in the warning", () => {
    const orukeet = { provider: "parakeet_tdt" as const, localModel: "orukeet-v0.1.0-int8" };
    expect(sideLanguageHint(orukeet, "fr-FR", none)).toBeNull();
    expect(sideLanguageHint(orukeet, "ja-JP", none)?.text).toMatch(/^Orukeet transcribes 25 European languages/);
    expect(supportsSTTAutoDetection("parakeet_tdt", "orukeet-v0.1.0-int8")).toBe(true);
  });

  it("warns when Flux (English) is given another language, and Flux Multilingual isn't", () => {
    expect(sideLanguageHint({ provider: "deepgram" }, "es-ES", { deepgram: "flux-general-en" })?.text).toMatch(
      /English only/,
    );
    expect(sideLanguageHint({ provider: "deepgram" }, "uk-UA", { deepgram: "flux-general-en" })?.text).toBe(
      "Flux transcribes English only. Switch to Flux Multilingual or Nova-3 for this language.",
    );
    expect(sideLanguageHint({ provider: "deepgram" }, "en-GB", { deepgram: "flux-general-en" })).toBeNull();
    expect(sideLanguageHint({ provider: "deepgram" }, "es-ES", { deepgram: "flux-general-multi" })).toBeNull();
    // Flux Multilingual takes every language the app lists.
    for (const { value } of STT_LANGUAGES.filter((l) => l.value !== "auto")) {
      expect(FLUX_MULTI_LANGUAGES, value).toContain(value.split("-")[0]);
      expect(sideLanguageHint({ provider: "deepgram" }, value, { deepgram: "flux-general-multi" })?.tone, value).not.toBe("warning");
    }
    expect(sideLanguageHint({ provider: "deepgram" }, "es-ES", { deepgram: "nova-3" })).toBeNull();
    // Auto-detect on Flux (English) is the Auto-detect refusal's business.
    expect(sideLanguageHint({ provider: "deepgram" }, "auto", { deepgram: "flux-general-en" })).toBeNull();
  });

  it("leaves Auto-detect to autoDetectProblem and fine pairs alone", () => {
    expect(sideLanguageHint({ provider: "cartesia" }, "auto", none)).toBeNull();
  });
});

describe("autoDetectProblem in the UI language", () => {
  afterEach(async () => {
    await setLanguage("en");
  });

  it("is in English by default, with the advice", () => {
    expect(autoDetectProblem(CTC, {}, "You")).toBe(
      "Auto-detect doesn't work with Parakeet CTC 110M, used for You. Choose Parakeet TDT 0.6B v3, Deepgram Flux Multilingual or Cartesia for that side, or pick a language.",
    );
  });

  it("is in German, with the side label and advice from the catalog", async () => {
    await setLanguage("de");
    expect(autoDetectProblem(CTC, {}, "Ich")).toBe(
      "Die automatische Erkennung funktioniert nicht mit Parakeet CTC 110M (verwendet für „Ich“). Wählen Sie für diese Seite Parakeet TDT 0.6B v3, Deepgram Flux Multilingual oder Cartesia aus, oder wählen Sie eine Sprache.",
    );
    expect(autoDetectProblem({ provider: "deepgram" }, { deepgram: "nova-2" }, "Andere")).toContain("Deepgram Nova 2");
  });

  it("is in Japanese, with the side label and advice from the catalog", async () => {
    await setLanguage("ja");
    expect(autoDetectProblem(CTC, {}, "自分")).toBe(
      "Parakeet CTC 110Mでは自動検出を使用できません（自分用）。その側には、Parakeet TDT 0.6B v3、Deepgram Flux Multilingual、Cartesiaのいずれかを選択するか、言語を選択してください。",
    );
    expect(autoDetectProblem(CTC, {}, "自分", { advice: false })).toBe(
      "Parakeet CTC 110Mでは自動検出を使用できません（自分用）。",
    );
  });

  it("is null for a provider that can detect the language", async () => {
    await setLanguage("de");
    expect(autoDetectProblem({ provider: "deepgram" }, { deepgram: "nova-3" }, "Ich")).toBeNull();
  });
});
