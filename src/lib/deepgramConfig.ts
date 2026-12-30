import type { DeepgramConfig } from "./types";

/** The Deepgram models a meeting can use (product names; what each is for is in the catalog). */
export const DEEPGRAM_MODELS = [
  { id: "flux-general-multi", label: "Flux Multilingual", costPerMin: 0.0078 },
  { id: "flux-general-en", label: "Flux", costPerMin: 0.0077 },
] as const;

/** Mirrors `DeepgramConfig::default` in src-tauri/src/stt/cloud/deepgram/mod.rs. */
export const DEFAULT_DEEPGRAM_CONFIG: DeepgramConfig = {
  model: "flux-general-multi",
  profanity_filter: false,
  numerals: false,
  keyterms: [],
};

/** A model as the pickers name it; one they don't have is shown as it is. */
export const deepgramModelLabel = (id: string): string => DEEPGRAM_MODELS.find((m) => m.id === id)?.label ?? id;

/** A saved config, complete and with nothing this version doesn't have (its model included). */
export function readDeepgramConfig(saved: Partial<DeepgramConfig> | null | undefined): DeepgramConfig {
  const { model, profanity_filter, numerals, keyterms } = { ...DEFAULT_DEEPGRAM_CONFIG, ...saved };
  const known = DEEPGRAM_MODELS.some((m) => m.id === model);
  return { model: known ? model : DEFAULT_DEEPGRAM_CONFIG.model, profanity_filter, numerals, keyterms };
}
