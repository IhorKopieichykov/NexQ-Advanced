// What each side of a meeting does with the Vocabulary, in a form the page can print ("Them: Deepgram
// Flux, 37 keyterms"). Pure: the page passes the saved providers and the usage the backend counted.

import type { STTProviderType, VocabularyUsage } from "./types";
import { sttEngine } from "./sttEngines";
import { DEEPGRAM_MAX_KEYTERMS } from "./vocabulary";

/** One side's line: a translation key under "vocabulary:used.*" and its values. */
export interface SideUse {
  key:
    | "used.deepgram"
    | "used.noList"
    | "used.notTranscribed";
  values: Record<string, string | number>;
}

/**
 * What a side's engine does with the list. `usage` is what the backend counted for the list being
 * looked at (null while it loads or when it can't be read).
 */
export function sideUse(provider: STTProviderType, usage: VocabularyUsage | null): SideUse {
  const engine = sttEngine(provider)?.label ?? provider;
  if (provider === "deepgram") {
    return { key: "used.deepgram", values: { engine, count: usage?.deepgram ?? 0, max: DEEPGRAM_MAX_KEYTERMS } };
  }
  return { key: "used.noList", values: { engine } };
}

/** The two lines of "Used now". In an in-person meeting only the room is transcribed, by Them's engine. */
export function usedNow(
  config: { you: { stt_provider: STTProviderType }; them: { stt_provider: STTProviderType } } | null,
  usage: VocabularyUsage | null,
  /** The meeting store's mode, through `skipYouStt` (the saved setup does not carry it). */
  inPerson = false,
): { side: "you" | "them" | "room"; use: SideUse }[] {
  // Before the saved setup has loaded there is nothing to say about the engines.
  if (!config) return [];
  return [
    { side: "you", use: inPerson ? { key: "used.notTranscribed", values: {} } : sideUse(config.you.stt_provider, usage) },
    { side: inPerson ? "room" : "them", use: sideUse(config.them.stt_provider, usage) },
  ];
}
