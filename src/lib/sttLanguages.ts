import type { STTProviderType } from "./types";
import cases from "./autoDetectCases.json";
import i18n, { SOURCE_LANGUAGE, intlLocale } from "../i18n";

export const AUTO_STT_LANGUAGE = "auto";

/**
 * The languages the transcription pickers offer. `value` is what is saved in the config and sent to the
 * engines (never translated); `names` is the code Intl.DisplayNames turns into a name in the UI language
 * ("American English", "Spanisch"), so no English names are typed here. See sttLanguageName.
 */
export const STT_LANGUAGES = [
  { value: AUTO_STT_LANGUAGE, names: "" },
  { value: "en-US", names: "en-US" },
  { value: "en-GB", names: "en-GB" },
  { value: "es-ES", names: "es" },
  { value: "fr-FR", names: "fr" },
  { value: "de-DE", names: "de" },
  { value: "it-IT", names: "it" },
  { value: "pt-BR", names: "pt-BR" },
  { value: "ja-JP", names: "ja" },
  { value: "zh-CN", names: "zh-Hans" },
  { value: "ko-KR", names: "ko" },
  { value: "nl-NL", names: "nl" },
  { value: "hi-IN", names: "hi" },
  { value: "ru-RU", names: "ru" },
  { value: "uk-UA", names: "uk" },
  { value: "ar-SA", names: "ar" },
  { value: "tr-TR", names: "tr" },
  { value: "pl-PL", names: "pl" },
  { value: "cs-CZ", names: "cs" },
  { value: "sv-SE", names: "sv" },
  { value: "vi-VN", names: "vi" },
];

/** The BCP 47 tag Intl should use for the current UI language. */
function uiLocale(): string {
  return intlLocale(i18n.language || SOURCE_LANGUAGE);
}

/**
 * A transcription language as a person reads it, in the UI language: "Spanish" / "Spanisch" / "スペイン語".
 * "auto" is "Auto-detect" from the catalog. A code this list does not have is shown as it is. The
 * saved value never changes, only what is shown.
 */
export function sttLanguageName(value: string, locale: string = uiLocale()): string {
  if (value === AUTO_STT_LANGUAGE) return i18n.t("common:language.autoDetect");
  const entry = STT_LANGUAGES.find((l) => l.value === value);
  if (!entry) return value;
  try {
    return new Intl.DisplayNames([locale], { type: "language" }).of(entry.names) ?? value;
  } catch {
    return value;
  }
}

/** The options of a transcription-language picker, named in the UI language (Auto-detect first). */
export function sttLanguageOptions(locale: string = uiLocale()): { value: string; label: string }[] {
  const names = (() => {
    try {
      return new Intl.DisplayNames([locale], { type: "language" });
    } catch {
      return null;
    }
  })();
  return STT_LANGUAGES.map((l) => {
    if (l.value === AUTO_STT_LANGUAGE) return { value: l.value, label: i18n.t("common:language.autoDetect") };
    try {
      return { value: l.value, label: names?.of(l.names) ?? l.value };
    } catch {
      return { value: l.value, label: l.value };
    }
  });
}

/** The per-side picker's value for "use the shared transcription language". */
export const SAME_AS_SHARED_LANGUAGE = "";

/**
 * The language one side (You / Them / Room) is transcribed in: its own when it
 * has one, otherwise the shared transcription language. Mirrors
 * `PartyAudioConfig::effective_language` in src-tauri/src/audio/mod.rs.
 */
export function sideLanguage(
  side: { language?: string | null } | null | undefined,
  sharedLanguage: string,
): string {
  const own = side?.language?.trim();
  return own || sharedLanguage;
}

export function isDeepgramNova3(model?: string | null): boolean {
  return model === "nova-3" || model === "nova-3-general";
}

/**
 * Whether a provider (and its model) can detect the spoken language itself.
 * Mirrors `detects_language` in src-tauri/src/stt/catalog.rs,
 * which refuses a meeting start for the same cases; AUTO_DETECT_CASES in the
 * tests is the table both sides are checked against.
 */
export function supportsSTTAutoDetection(
  provider: STTProviderType,
  model?: string | null,
): boolean {
  switch (provider) {
    case "deepgram":
      return isDeepgramNova3(model) || model === "flux-general-multi";
    case "parakeet_tdt":
      return !model || (!model.includes("parakeet") && !model.includes("nemo") && !model.startsWith("orukeet"))
        || model.startsWith("parakeet-tdt-0.6b-v3") || model.startsWith("orukeet");
    case "cartesia":
      return true;
  }
}

/** The models a side falls back to when its own config doesn't name one. */
export interface AutoDetectModels {
  deepgram?: string | null;
  parakeet?: string | null;
}

export interface AutoDetectSide {
  provider: STTProviderType;
  localModel?: string | null;
}

/** The model that will actually run for a side, as far as the settings know. */
export function autoDetectModelFor(side: AutoDetectSide, models: AutoDetectModels): string | null | undefined {
  switch (side.provider) {
    case "deepgram":
      return models.deepgram;
    case "parakeet_tdt":
      return side.localModel ?? models.parakeet;
    default:
      return undefined;
  }
}

/** Deepgram models as the STT Providers picker names them. */
export const DEEPGRAM_MODEL_LABELS: Record<string, string> = {
  "nova-3": "Nova 3",
  "nova-3-general": "Nova 3",
  "flux-general-en": "Flux",
  "flux-general-multi": "Flux Multilingual",
  "nova-2": "Nova 2",
  nova: "Nova",
  enhanced: "Enhanced",
  base: "Base",
};

/** What a side's provider is called in an Auto-detect message, or null when Auto-detect works for it. */
function autoDetectProviderName(side: AutoDetectSide, models: AutoDetectModels): string | null {
  const model = autoDetectModelFor(side, models);
  if (supportsSTTAutoDetection(side.provider, model)) return null;
  if (side.provider === "parakeet_tdt") return "Parakeet CTC 110M";
  return `Deepgram ${(model && DEEPGRAM_MODEL_LABELS[model]) || model || i18n.t("audio:autoDetect.thisModel")}`;
}

/**
 * Plain-language reason Auto-detect won't work for one side, or null when it
 * will, in the interface language. `label` is what the person calls that side:
 * "You", "Them" or "Room" (already translated by the caller). `advice: false`
 * leaves out the closing advice sentence, for a toast that says it elsewhere.
 */
export function autoDetectProblem(
  side: AutoDetectSide,
  models: AutoDetectModels,
  label: string,
  options: { advice?: boolean } = {},
): string | null {
  const name = autoDetectProviderName(side, models);
  if (name === null) return null;
  const advice =
    options.advice === false
      ? ""
      : i18n.t("audio:autoDetect.adviceDefault");
  return i18n.t("audio:autoDetect.refusal", { name, side: label, advice }).trim();
}

/**
 * The 25 languages NVIDIA's model card lists for parakeet-tdt-0.6b-v3
 * (huggingface.co/nvidia/parakeet-tdt-0.6b-v3): bg hr cs da nl en et fi fr de el
 * hu it lv lt mt pl pt ro sk sl es sv ru uk.
 */
const PARAKEET_V3_LANGUAGES = [
  "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it",
  "lv", "lt", "mt", "pl", "pt", "ro", "sk", "sl", "es", "sv", "ru", "uk",
];

/**
 * The languages Deepgram's Flux Multilingual (v1.5) takes.
 * One list for both sides: `MULTI_LANGUAGES` in src-tauri/src/stt/cloud/deepgram/flux.rs is
 * checked against autoDetectCases.json by a Rust test.
 */
export const FLUX_MULTI_LANGUAGES: string[] = cases.fluxMultiLanguages;

const languageCode = (language: string): string => language.split("-")[0].toLowerCase();

export interface SideLanguageHint {
  /** "warning": the side won't transcribe well. "info": a tip. */
  tone: "warning" | "info";
  text: string;
}

/**
 * What to tell the person about a side's provider and language together
 * (the same hints the STT Providers page shows for the shared language), or
 * null. Auto-detect has its own message, `autoDetectProblem`.
 */
export function sideLanguageHint(
  side: AutoDetectSide,
  language: string,
  models: AutoDetectModels,
): SideLanguageHint | null {
  if (language === AUTO_STT_LANGUAGE) return null;
  const model = autoDetectModelFor(side, models);
  switch (side.provider) {
    case "parakeet_tdt":
      if (language === "vi-VN") {
        return {
          tone: "warning",
          text: i18n.t("audio:sttHint.parakeetVietnamese"),
        };
      }
      if ((model ?? "parakeet-tdt-0.6b-v3-int8").includes("ctc-110m") && !language.toLowerCase().startsWith("en")) {
        return {
          tone: "warning",
          text: i18n.t("audio:sttHint.parakeetCtcEnglish"),
        };
      }
      if (!PARAKEET_V3_LANGUAGES.includes(languageCode(language))) {
        return {
          tone: "warning",
          text: i18n.t("audio:sttHint.parakeetV3", {
            model: model?.startsWith("orukeet") ? "Orukeet" : "Parakeet TDT 0.6B v3",
          }),
        };
      }
      return null;
    case "deepgram": {
      // Every language in the app's list is on Deepgram's Nova-3 language page.
      const inFluxMulti = FLUX_MULTI_LANGUAGES.includes(languageCode(language));
      if (model === "flux-general-en" && languageCode(language) !== "en") {
        return {
          tone: "warning",
          text: inFluxMulti
            ? i18n.t("audio:sttHint.fluxEnglishOnlyMulti")
            : i18n.t("audio:sttHint.fluxEnglishOnly"),
        };
      }
      if (model === "flux-general-multi" && !inFluxMulti) {
        return {
          tone: "warning",
          text: i18n.t("audio:sttHint.fluxMultiNoCover"),
        };
      }
      if (language === "vi-VN") {
        return { tone: "info", text: i18n.t("audio:sttHint.deepgramVietnamese") };
      }
      return null;
    }
    case "cartesia":
      return cartesiaSupportsLanguage(language)
        ? null
        : {
            tone: "warning",
            text: i18n.t("audio:sttHint.cartesia"),
          };
  }
}

/** Languages Cartesia ink-preview transcribes; `SUPPORTED_LANGUAGES` in src-tauri/src/stt/cloud/cartesia.rs. */
const CARTESIA_LANGUAGES = [
  "ar", "bn", "bg", "yue", "cs", "da", "nl", "en", "fi", "fr", "ka",
  "de", "el", "gu", "he", "hi", "hu", "id", "it", "ja", "kn", "ko",
  "ms", "ml", "zh", "mr", "no", "or", "pl", "pt", "pa", "ro", "ru",
  "sk", "es", "sv", "tl", "ta", "te", "th", "tr", "uk", "ur", "vi",
];

/** Whether Cartesia transcribes `language`, an STT_LANGUAGES value such as "fr-FR". */
export function cartesiaSupportsLanguage(language: string): boolean {
  return CARTESIA_LANGUAGES.includes(language.split("-")[0].toLowerCase());
}
