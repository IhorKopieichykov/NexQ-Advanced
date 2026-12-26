// The classifier's settings: defaults, ranges and reading what was saved.

import type { ClassifierConfig } from "./types";

export const CLASSIFIER_WINDOW_SECONDS = { min: 15, max: 300, step: 5 } as const;
export const CLASSIFIER_TIMEOUT_SECONDS = { min: 1, max: 30, step: 1 } as const;

/** Mirrors `ClassifierSettings::default` in the backend. */
export const DEFAULT_CLASSIFIER_CONFIG: ClassifierConfig = {
  provider: "lm_studio",
  model: "",
  window_seconds: 60,
  timeout_seconds: 2,
  prompt: null,
  examples: null,
};

function inRange(value: unknown, range: { min: number; max: number }, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value) ? Math.min(range.max, Math.max(range.min, Math.round(value))) : fallback;
}

const ownText = (value: unknown): string | null => (typeof value === "string" && value.trim() ? value : null);

/** A saved setting with every field present; anything missing or unknown is the default. */
export function normalizeClassifierConfig(saved: unknown): ClassifierConfig {
  const value = (saved && typeof saved === "object" ? saved : {}) as Partial<ClassifierConfig>;
  const fallback = DEFAULT_CLASSIFIER_CONFIG;
  return {
    provider: value.provider === "ollama" || value.provider === "lm_studio" ? value.provider : fallback.provider,
    model: typeof value.model === "string" ? value.model : fallback.model,
    window_seconds: inRange(value.window_seconds, CLASSIFIER_WINDOW_SECONDS, fallback.window_seconds),
    timeout_seconds: inRange(value.timeout_seconds, CLASSIFIER_TIMEOUT_SECONDS, fallback.timeout_seconds),
    prompt: ownText(value.prompt),
    examples: ownText(value.examples),
  };
}
