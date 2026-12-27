// A demo has no meeting in the backend, so it fills the speaker store itself.

import { useSpeakerStore } from '../stores/speakerStore';
import { FIXED_SPEAKER_COLORS } from '../lib/speakerColors';
import type { SpeakerIdentity } from '../lib/types';

function person(id: string, display_name: string): SpeakerIdentity {
  return {
    id, display_name, source: 'fixed', color: FIXED_SPEAKER_COLORS[id],
    stats: { segment_count: 0, word_count: 0, talk_time_ms: 0, last_spoke_ms: 0 },
  };
}

/** You, and the other side called `name`. */
export function showDemoSpeakers(name: string): void {
  useSpeakerStore.getState().show({ list: [person('you', 'You'), person('them', name)], asking: null, joins: {} });
}

/** One more line of a speaker. */
export function countDemoLine(id: 'you' | 'them', words: number, talkMs: number): void {
  useSpeakerStore.setState(({ speakers }) => {
    const { stats, ...rest } = speakers[id];
    return {
      speakers: {
        ...speakers,
        [id]: {
          ...rest,
          stats: {
            segment_count: stats.segment_count + 1,
            word_count: stats.word_count + words,
            talk_time_ms: stats.talk_time_ms + talkMs,
            last_spoke_ms: Date.now(),
          },
        },
      },
    };
  });
}
