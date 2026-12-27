// Who a transcript line can be given to while a meeting runs. The change itself is the backend's
// (`editLiveTranscript`); people go by their key: `them:S2` behind a call, `speaker_1` in a room, and
// `them:X1` / `manual_X1` for someone the user made.

import type { SpeakerIdentity, TranscriptSegment } from "./types";
import { REMOTE_SPEAKER_COLORS, SPEAKER_COLORS } from "./speakerColors";
import { remoteKeyOf } from "./speakerLabels";

export type LineKind = "remote" | "person";

/** The people the lines of a kind can go to. */
export interface LinePerson {
  key: string;
  /** The name as saved (English default or as typed): show it with speakerDisplayName. */
  name: string;
  color: string;
}

const MANUAL_REMOTE_KEY = /^them:X\d+$/;
const MANUAL_PERSON_KEY = /^manual_X\d+$/;

/** Whether `key` is a person made by hand for single lines. */
export function isManualPersonKey(key: string): boolean {
  return MANUAL_REMOTE_KEY.test(key) || MANUAL_PERSON_KEY.test(key);
}

/**
 * What kind of line this is for changing its speaker: a line from the other side of an online call
 * ("remote", tagged or not), or one of a diarized person in a room ("person"). Lines of "you", of the
 * "room", and those still waiting for their speaker ("__pending") cannot be changed: null.
 */
export function lineKindOf(segment: Pick<TranscriptSegment, "speaker" | "speaker_id">): LineKind | null {
  if (segment.speaker === "User") return null;
  const id = segment.speaker_id ?? "them";
  if (id === "you" || id === "room" || id === "__pending") return null;
  return id === "them" ? "remote" : "person";
}

/** The person a line belongs to now (`them:S2`, `speaker_1`), or null for an untagged line of the other side. */
export function personKeyOfLine(segment: TranscriptSegment): string | null {
  const kind = lineKindOf(segment);
  if (kind === "remote") return remoteKeyOf({ ...segment, speaker_id: segment.speaker_id ?? "them" });
  return kind === "person" ? (segment.speaker_id ?? null) : null;
}

/** The other people of this meeting that lines of `kind` can go to (a remote voice, or a diarized person). */
export function peopleForKind(kind: LineKind, speakers: Record<string, SpeakerIdentity>): LinePerson[] {
  const source = kind === "remote" ? "remote_tag" : "diarization";
  const color = (kind === "remote" ? REMOTE_SPEAKER_COLORS : SPEAKER_COLORS)[0];
  return Object.values(speakers)
    // A person all of whose lines went to someone else is not a choice any more (Undo brings it back).
    .filter((s) => s.source === source && !s.joined_into)
    .map((s) => ({ key: s.id, name: s.display_name, color: s.color ?? color }));
}

/**
 * Who a name typed for a line means: the person already called that (case and edge spaces ignored,
 * compared with the names as shown), else nobody (a new person is made).
 */
export function findPersonByName(
  typed: string,
  people: LinePerson[],
  shownName: (person: LinePerson) => string,
): LinePerson | null {
  const wanted = typed.trim().toLowerCase();
  if (!wanted) return null;
  return people.find((p) => shownName(p).trim().toLowerCase() === wanted) ?? null;
}

/** The people whose joins lead from `key` to who it is shown as, in order (the last one is the one Undo takes back). */
export function joinedOnTheWay(key: string, joins: Record<string, string>): string[] {
  const way: string[] = [];
  for (let at = key; joins[at] && !way.includes(at); at = joins[at]) way.push(at);
  return way;
}

/** Whether a person made by hand still has a line (one nobody was left with is not saved with the meeting). */
export function manualPersonInUse(key: string, segments: TranscriptSegment[]): boolean {
  if (MANUAL_REMOTE_KEY.test(key)) {
    const tag = key.slice("them:".length);
    return segments.some((s) => s.speaker_tag === tag && (s.speaker_id ?? "them") === "them");
  }
  return segments.some((s) => s.speaker_id === key);
}

/** The speakers to save with a meeting: all of them, except a person made by hand that no line has. */
export function speakersToSave<T extends { id: string }>(speakers: T[], segments: TranscriptSegment[]): T[] {
  return speakers.filter((s) => !isManualPersonKey(s.id) || manualPersonInUse(s.id, segments));
}
