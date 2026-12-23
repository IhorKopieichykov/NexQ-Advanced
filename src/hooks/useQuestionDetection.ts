import { useCallback, useEffect, useRef } from "react";
import { onLiveQuestionQueue, onQuestionDetected, onTranscriptFinal, onTranscriptUpdate } from "../lib/events";
import { decideTurnStep } from "../lib/autoAnswer";
import { dismissLiveQuestion, enqueueLiveQuestion, setLiveQuestionAuto } from "../lib/ipc";
import { resolveScope, DEFAULT_CONTEXT_SCOPE } from "../lib/contextScope";
import { actionLabel } from "../lib/userAction";
import { askerKeyOf, resolveAsker } from "../lib/questionAsker";
import { AUTO_TRIGGER_DELAY_MS, lastSentence, looksLikeQuestion } from "../lib/questionText";
import { remoteSpeakerId } from "../lib/speakerLabels";
import { logToFile } from "../lib/logger";
import type { DetectedQuestion, TranscriptUpdateEvent } from "../lib/types";
import { useMeetingStore } from "../stores/meetingStore";
import { useConfigStore } from "../stores/configStore";
import { useStreamStore } from "../stores/streamStore";
import { useTranscriptStore } from "../stores/transcriptStore";
import { useAIActionsStore } from "../stores/aiActionsStore";
import { useQuestionStore, type AutoAnswerRef, type TrackedQuestion } from "../stores/questionStore";
import { useSpeakerStore } from "../stores/speakerStore";

const isOtherParty = (speaker: string) => speaker === "Them" || speaker === "Interviewer";

/** Questions are detected for the live meeting even when the panel is hidden. */
export function useQuestionDetection(meetingId: string | null) {
  const segments = useTranscriptStore((s) => s.segments);
  const questions = useQuestionStore((s) => s.questions);
  const { questionDetection, autoTrigger } = useAIActionsStore((s) => s.configs.globalDefaults);
  const automatic = questionDetection && autoTrigger;
  const wasEnabled = useRef(false);
  const initialized = useRef(false);
  const operations = useRef(Promise.resolve());
  const turnQuestions = useRef(new Map<string, AutoAnswerRef>());
  const revisions = useRef(new Map<string, number>());
  const turnLines = useRef(new Set<string>());

  // Readiness decisions keep their order across IPC. Enqueue never waits for the model.
  const send = useCallback((work: () => Promise<void>) => {
    operations.current = operations.current.then(work).catch((error: unknown) => {
      logToFile("warn", "auto-answer", error instanceof Error ? error.message : "Question queue request failed");
    });
  }, []);

  useEffect(() => {
    if (!meetingId) return;
    const listener = onLiveQuestionQueue((queue) => {
      if (queue.meeting_id !== meetingId || useMeetingStore.getState().activeMeeting?.id !== meetingId) return;
      useQuestionStore.getState().setQueue(queue);
    });
    send(() => listener.then(() => {}));
    return () => { void listener.then((unlisten) => unlisten()); };
  }, [meetingId, send]);

  useEffect(() => {
    if (!meetingId) return;
    if (automatic && !wasEnabled.current && initialized.current) {
      useQuestionStore.getState().skipVisibleQuestions();
    }
    initialized.current = true;
    wasEnabled.current ||= automatic;
    send(() => setLiveQuestionAuto(meetingId, automatic));
  }, [automatic, meetingId, send]);

  const submit = useCallback((question: TrackedQuestion) => {
    if (!meetingId || !wasEnabled.current || !useQuestionStore.getState().markSubmitted(question.id)) return;
    const setting = useConfigStore.getState().contextScope ?? DEFAULT_CONTEXT_SCOPE;
    const scope = resolveScope(setting, "Assist", actionLabel("Assist"), useStreamStore.getState().lastUserRequest, Date.now());
    const askedBy = resolveAsker(question.speakerKey, useSpeakerStore.getState().speakers)?.name ?? null;
    send(() => enqueueLiveQuestion(meetingId, question.id, question.text, { scope, askedBy }));
  }, [meetingId, send]);

  useEffect(() => {
    if (!meetingId || !questionDetection) return;
    const detected = onQuestionDetected((event) => {
      if (useMeetingStore.getState().activeMeeting?.id === meetingId && isOtherParty(event.source)) {
        useQuestionStore.getState().addQuestion({ ...event, speakerKey: event.speaker_tag ? remoteSpeakerId(event.speaker_tag) : null });
      }
    });
    const onLine = ({ segment }: TranscriptUpdateEvent) => {
      if (!segment.turn || !isOtherParty(segment.speaker) || useMeetingStore.getState().activeMeeting?.id !== meetingId) return;
      turnLines.current.add(segment.id);
      const store = useQuestionStore.getState();
      const last = lastSentence(segment.text);
      const question = last && looksLikeQuestion(last) ? last : null;
      const previous = turnQuestions.current.get(segment.id);
      const decision = decideTurnStep(segment.turn, segment.id, question, previous ?? null);
      if (decision.kind === "none") return;
      if (decision.kind === "confirm" && previous) {
        turnQuestions.current.set(segment.id, { ...previous, early: false });
        return;
      }
      if (decision.kind === "withdraw" && previous) {
        turnQuestions.current.delete(segment.id);
        revisions.current.set(segment.id, (revisions.current.get(segment.id) ?? 0) + 1);
        store.dismiss(previous.id);
        send(() => dismissLiveQuestion(meetingId, previous.id, true));
      }
      if (decision.kind !== "answer") return;
      const stored = useTranscriptStore.getState().segments.find((line) => line.id === segment.id) ?? segment;
      const tracked = store.addQuestion({
        text: decision.question, confidence: 0.9, timestamp_ms: segment.timestamp_ms,
        source: segment.speaker, speakerKey: askerKeyOf(stored),
      }, segment.id, revisions.current.get(segment.id));
      turnQuestions.current.set(segment.id, {
        id: tracked.id, segmentId: segment.id, question: decision.question, early: decision.early,
      });
      submit(tracked);
    };
    const updates = onTranscriptUpdate(onLine);
    const finals = onTranscriptFinal(onLine);
    return () => {
      void detected.then((unlisten) => unlisten());
      void updates.then((unlisten) => unlisten());
      void finals.then((unlisten) => unlisten());
    };
  }, [meetingId, questionDetection, send, submit]);

  useEffect(() => {
    if (!questionDetection) return;
    const store = useQuestionStore.getState();
    for (const segment of segments) {
      if (!segment.is_final || !isOtherParty(segment.speaker) || segment.turn ||
          turnLines.current.has(segment.id) || !store.checkLine(segment.id, segment.text)) continue;
      const sentence = lastSentence(segment.text);
      if (sentence && looksLikeQuestion(sentence)) {
        const question: DetectedQuestion = {
          text: sentence, confidence: 0.8, timestamp_ms: segment.timestamp_ms,
          source: segment.speaker, speakerKey: askerKeyOf(segment),
        };
        store.addQuestion(question, segment.id);
      }
    }
  }, [questionDetection, segments]);

  // Keep the existing quiet wait for non-turn providers.
  let otherParty;
  for (let index = segments.length - 1; index >= 0; index--) {
    if (isOtherParty(segments[index].speaker)) {
      otherParty = segments[index];
      break;
    }
  }
  const activity = otherParty ? `${otherParty.id}:${otherParty.text.length}` : "";
  useEffect(() => {
    if (!questionDetection || !wasEnabled.current) return;
    const store = useQuestionStore.getState();
    const waiting = questions.filter((question) => {
      return !(question.segmentId && turnLines.current.has(question.segmentId)) && !store.wasSubmitted(question.id);
    });
    if (waiting.length === 0) return;
    // The detector presents newest first. Admit the waiting final questions
    // oldest first once the same quiet window has elapsed.
    const timer = setTimeout(() => waiting.reverse().forEach(submit), AUTO_TRIGGER_DELAY_MS);
    return () => clearTimeout(timer);
  }, [activity, automatic, questions, questionDetection, submit]);
}
