// "Speakers": one setting for telling the people on the other side apart (Them, or the Room in person;
// You is always You). The voice model on this PC does it, whatever engine transcribes the side.
import type { SpeakersSetting } from "./types";

/** Off until the person turns it on: telling speakers apart is opt-in. */
export const DEFAULT_SPEAKERS: SpeakersSetting = { enabled: false, recognizePeople: false };

/** A saved value read as a setting; `null` when there is none. */
export function readSpeakers(value: unknown): SpeakersSetting | null {
  if (!value || typeof value !== "object") return null;
  const v = value as Partial<SpeakersSetting>;
  return { enabled: v.enabled === true, recognizePeople: v.recognizePeople === true };
}

/**
 * Whether the backend keeps voice signatures and names returning voices: speakers are on and the person
 * turned "Recognize people I've named" on. It never runs while speakers are off.
 */
export function speakerMemoryWanted(speakers: SpeakersSetting): boolean {
  return speakers.enabled && speakers.recognizePeople;
}
