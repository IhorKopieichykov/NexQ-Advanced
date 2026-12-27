// Resets every meeting-scoped Zustand store.
//
// Zustand stores are module singletons *per webview*, and NexQ runs two windows
// (launcher + overlay). Both windows must call this when a new meeting starts,
// otherwise the overlay keeps rendering the previous meeting's transcript, AI
// responses, speakers, bookmarks, etc.
//
// Anything that is per-meeting (not user config) belongs here. The mock for
// `meetingStore` itself is handled by the callers (they set activeMeeting etc.).

import { chooseSpeakerMethod, methodNamesSpeakers } from "../lib/speakerMethod";
import { useConfigStore } from "./configStore";

export async function resetMeetingScopedStores(): Promise<void> {
  const [
    { useTranscriptStore },
    { useStreamStore },
    { useDevLogStore },
    { useCallLogStore },
    { useBookmarkStore },
    { useActionItemStore },
    { useTopicSectionStore },
    { useSpeakerStore },
    { useTranslationStore },
    { useAudioPlayerStore },
    { useQuestionStore },
    { useLiveNotesStore },
    { useLiveBriefStore },
  ] = await Promise.all([
    import("./transcriptStore"),
    import("./streamStore"),
    import("./devLogStore"),
    import("./callLogStore"),
    import("./bookmarkStore"),
    import("./actionItemStore"),
    import("./topicSectionStore"),
    import("./speakerStore"),
    import("./translationStore"),
    import("./audioPlayerStore"),
    import("./questionStore"),
    import("./liveNotesStore"),
    import("./liveBriefStore"),
  ]);

  // Transcript + live streaming AI response
  useTranscriptStore.getState().clearSegments();
  useStreamStore.getState().resetForMeeting();

  // Meeting artifacts / panels
  useDevLogStore.getState().clear();
  useCallLogStore.getState().clearAll();
  useCallLogStore.getState().setOpen(false);
  useBookmarkStore.getState().clearBookmarks();
  useActionItemStore.getState().clearItems();
  useTopicSectionStore.getState().clearSections();
  useQuestionStore.getState().clear();
  useLiveNotesStore.getState().reset();
  useLiveBriefStore.getState().reset();

  // Speaker identity + stats
  useSpeakerStore.getState().reset();

  // Per-segment translations + any recording being replayed
  useTranslationStore.getState().clearTranslations();
  useAudioPlayerStore.getState().reset();
}

/**
 * Whether the people in a room will be told apart: when the Room's engine (or this PC) can, else it is a single
 * Room. Only the room microphone is transcribed, and it is the Them side's engine, so that engine decides
 * (never the You engine).
 */
export function roomVoicesToldApart(): boolean {
  const config = useConfigStore.getState();
  const roomProvider = config.meetingAudioConfig?.them?.stt_provider ?? config.sttProvider;
  const method = chooseSpeakerMethod({
    enabled: config.speakers.enabled,
    localOnly: config.speakers.localOnly,
    provider: roomProvider,
    deepgramModel: config.deepgramConfig.model,
    modelReady: config.speakerModelReady,
  });
  return methodNamesSpeakers(method);
}
