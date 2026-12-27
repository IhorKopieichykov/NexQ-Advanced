import { create } from "zustand";
import { editLiveTranscript } from "../lib/liveTranscript";
import { getSpeakerColor } from "../lib/speakerColors";
import type { LiveSpeakers, SpeakerIdentity } from "../lib/types";

/**
 * The people of the running meeting as this window shows them. The backend owns them: a name typed here
 * goes there and comes back in the next update (see lib/liveTranscript.ts).
 */
interface SpeakerState {
  speakers: Record<string, SpeakerIdentity>;
  /** Everyone but the people behind Them, in the order they appeared. */
  speakerOrder: string[];
  /** The new voice the user is asked to name. */
  pendingNaming: string | null;
  /** People all of whose lines are another person's: from -> into, by speaker id. */
  joins: Record<string, string>;

  /** Take over what the backend sent. */
  show: (speakers: LiveSpeakers) => void;
  renameSpeaker: (speakerId: string, newName: string) => void;
  /** Yes to "John?". */
  confirmSuggestion: (speakerId: string) => void;
  /** No to "John?". */
  rejectSuggestion: (speakerId: string) => void;
  dismissNaming: () => void;

  getSpeakerColor: (speakerId: string) => string;
  /** The people of the stats and filters. One whose lines went to another person is left out. */
  getAllSpeakers: () => SpeakerIdentity[];
  /** The people behind Them, told apart by their lines' tags. */
  getRemoteSpeakers: () => SpeakerIdentity[];

  reset: () => void;
}

const nobody = { speakers: {}, speakerOrder: [], pendingNaming: null, joins: {} };

export const useSpeakerStore = create<SpeakerState>((set, get) => ({
  ...nobody,

  show: ({ list, asking, joins }) =>
    set({
      speakers: Object.fromEntries(list.map((speaker) => [speaker.id, speaker])),
      speakerOrder: list.filter((speaker) => speaker.source !== "remote_tag").map((speaker) => speaker.id),
      pendingNaming: asking,
      joins,
    }),

  renameSpeaker: (key, name) => editLiveTranscript({ kind: "rename", key, name }),
  confirmSuggestion: (key) => editLiveTranscript({ kind: "confirm", key }),
  rejectSuggestion: (key) => editLiveTranscript({ kind: "reject", key }),
  dismissNaming: () => editLiveTranscript({ kind: "stop_asking" }),

  getSpeakerColor: (speakerId) => {
    const state = get();
    const speaker = state.speakers[speakerId];
    if (speaker?.color) return speaker.color;
    const orderIndex = state.speakerOrder.indexOf(speakerId);
    return getSpeakerColor(speakerId, orderIndex >= 0 ? orderIndex : 0);
  },

  getAllSpeakers: () => {
    const { speakers, speakerOrder } = get();
    return speakerOrder
      .filter((id) => id in speakers && !speakers[id].joined_into)
      .map((id) => speakers[id]);
  },

  getRemoteSpeakers: () => {
    return Object.values(get().speakers).filter((s) => s.source === "remote_tag" && !s.joined_into);
  },

  reset: () => set(nobody),
}));
