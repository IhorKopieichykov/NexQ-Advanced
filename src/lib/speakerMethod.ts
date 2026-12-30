// How speakers are told apart on the Them side (the Room, in person). One setting, `speakers {enabled,
// localOnly}`, and one rule for who does the work. You is always You, so there is only this one side.
//
//   Best available (default): the side's speech engine does it when it can (Deepgram Nova: diarize=true),
//   otherwise this PC does it with the small voice model. "Only on this PC": this PC always does it.
//   It never falls back to an online service on its own, and the two never run on the same side at once
//   (no fusion: there is no measured gain to justify the extra work, see FUSE_WITH_DEEPGRAM in Rust).

import type { STTProviderType } from "./types";
import { isDeepgramNova } from "./speakers";

/**
 * The voice model may be used on this PC. One constant to turn the "this PC" method off everywhere
 * (the model is CAM++ trained on VoxCeleb; its terms are in the card). When false only the speech
 * engine's own method is offered.
 */
export const LOCAL_SPEAKERS_AVAILABLE = true;

export type SpeakerMethod =
  /** Speakers are off. */
  | { kind: "off" }
  /** The engine tells voices apart (Deepgram Nova). */
  | { kind: "provider" }
  /** This PC does, and its model is on this PC. */
  | { kind: "this_pc" }
  /** This PC would do it, but the voice model has not been downloaded. */
  | { kind: "needs_model" }
  /** Nothing can: "this PC" is off. */
  | { kind: "unavailable" };

export interface SpeakerMethodInput {
  enabled: boolean;
  localOnly: boolean;
  /** The speech engine on the Them / Room side. */
  provider: STTProviderType | null | undefined;
  /** The Deepgram model, when the engine is Deepgram. */
  deepgramModel?: string;
  /** The voice model is on this PC. */
  modelReady: boolean;
  /** Defaults to LOCAL_SPEAKERS_AVAILABLE; a parameter so the off case can be tested. */
  localAvailable?: boolean;
}

/** Who tells the speakers apart on the Them / Room side. Pure: the same inputs, the same answer. */
export function chooseSpeakerMethod(input: SpeakerMethodInput): SpeakerMethod {
  const { enabled, localOnly, provider, deepgramModel, modelReady, localAvailable = LOCAL_SPEAKERS_AVAILABLE } = input;
  if (!enabled) return { kind: "off" };
  if (provider === "deepgram" && isDeepgramNova(deepgramModel) && !localOnly) return { kind: "provider" };
  if (!localAvailable) return { kind: "unavailable" };
  return modelReady ? { kind: "this_pc" } : { kind: "needs_model" };
}

/** Whether the meeting will have named speakers on this side (the speaker store starts empty for them). */
export function methodNamesSpeakers(method: SpeakerMethod): boolean {
  return method.kind === "provider" || method.kind === "this_pc";
}
