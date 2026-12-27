// The speakers of a running meeting, as the backend would send them to the window.

import { showsMeeting } from "../lib/liveTranscript";
import { useSpeakerStore } from "../stores/speakerStore";
import { FIXED_SPEAKER_COLORS, getSpeakerColor } from "../lib/speakerColors";
import { defaultRemoteSpeakerName, remoteSpeakerColor } from "../lib/speakerLabels";
import type { SpeakerIdentity, SpeakerSource } from "../lib/types";

const FIXED: Record<string, [string, SpeakerSource]> = { you: ["You", "fixed"], them: ["Them", "fixed"], room: ["Room", "room"] };

function person(key: string, order: number): SpeakerIdentity {
  const stats = { segment_count: 0, word_count: 0, talk_time_ms: 0, last_spoke_ms: 0 };
  if (FIXED[key]) return { id: key, display_name: FIXED[key][0], source: FIXED[key][1], color: FIXED_SPEAKER_COLORS[key], stats };
  if (key.startsWith("them:")) {
    const tag = key.slice("them:".length);
    return { id: key, display_name: defaultRemoteSpeakerName(tag), source: "remote_tag", color: remoteSpeakerColor(tag), stats };
  }
  const number = Number(/\d+/.exec(key)?.[0] ?? order) + 1;
  return { id: key, display_name: `Speaker ${number}`, source: "diarization", color: getSpeakerColor(key, order), stats };
}

const list = () => Object.values(useSpeakerStore.getState().speakers);

function show(people: SpeakerIdentity[]): void {
  const { pendingNaming, joins } = useSpeakerStore.getState();
  useSpeakerStore.getState().show({ list: people, asking: pendingNaming, joins });
}

/** These people of meeting "m", by speaker id, and no others. */
export function showPeople(...keys: string[]): void {
  showsMeeting("m");
  useSpeakerStore.getState().reset();
  addPeople(...keys);
}

export function addPeople(...keys: string[]): void {
  const known = list().filter((p) => !keys.includes(p.id));
  show([...known, ...keys.map((key, i) => person(key, known.length + i))]);
}

export function changePerson(key: string, change: Partial<SpeakerIdentity>): void {
  show(list().map((p) => (p.id === key ? { ...p, ...change } : p)));
}
