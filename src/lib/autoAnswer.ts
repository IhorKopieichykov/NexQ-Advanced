// Adapts the detector's turn signals and dispatches live AI actions.
import { useAIActionsStore } from "../stores/aiActionsStore";
import { useConfigStore } from "../stores/configStore";
import { useStreamStore } from "../stores/streamStore";
import { useSpeakerStore } from "../stores/speakerStore";
import { DEFAULT_CONTEXT_SCOPE, resolveScope } from "./contextScope";
import { enqueueLiveQuestion } from "./ipc";
import { resolveAsker } from "./questionAsker";
import { actionLabel, runUserAction } from "./userAction";
import { requestToggles } from "../stores/assistSourcesStore";
import type { ImageAttachment, SelectionAbout, TurnSignal } from "./types";
import { questionWords, useQuestionStore, type AutoAnswerRef, type TrackedQuestion } from "../stores/questionStore";

/** The same words, whatever the punctuation or case ("…first" and "…first?"). */
export function sameQuestion(a: string | null | undefined, b: string | null | undefined): boolean {
  return a != null && b != null && questionWords(a) === questionWords(b);
}

export type TurnStep =
  | { kind: "answer"; question: string; early: boolean }
  | { kind: "confirm" }
  | { kind: "withdraw" }
  | { kind: "none" };

export function decideTurnStep(
  turn: TurnSignal,
  segmentId: string,
  question: string | null,
  current: AutoAnswerRef | null,
): TurnStep {
  const previous = current?.segmentId === segmentId ? current : null;
  if (turn === "resumed") {
    return previous?.early ? { kind: "withdraw" } : { kind: "none" };
  }
  if (!question) return { kind: "none" };
  if (sameQuestion(previous?.question, question)) {
    return turn === "end" && previous?.early ? { kind: "confirm" } : { kind: "none" };
  }
  return { kind: "answer", question, early: turn === "eager_end" };
}

/**
 * Sends a question to the answer queue with the transcript as it is now.
 * `requested`: the user added it, not the detector.
 */
export function queueQuestion(meetingId: string, question: TrackedQuestion, requested = false): Promise<void> {
  const setting = useConfigStore.getState().contextScope ?? DEFAULT_CONTEXT_SCOPE;
  const scope = resolveScope(setting, "Assist", actionLabel("Assist"), useStreamStore.getState().lastUserRequest, Date.now());
  const askedBy = resolveAsker(question.speakerKey, useSpeakerStore.getState().speakers)?.name ?? null;
  return enqueueLiveQuestion(meetingId, question.id, question.text, { scope, askedBy }, requested);
}

/** An automatic answer gives way to manually requested actions. */
export function useAutoAnswerRunning(): boolean {
  return useQuestionStore((s) => s.queue?.active?.automatic === true);
}

export function runYourAction(
  mode: string, question?: string, images?: ImageAttachment[], about?: SelectionAbout, questionId?: string,
): Promise<void> {
  const latest = useAIActionsStore.getState().configs.globalDefaults.questionDetection
    && mode === "Assist" && question === undefined && !about
    ? useQuestionStore.getState().questions[0] : undefined;
  const sources = requestToggles();
  const id = questionId ?? latest?.id;
  const opts = {
    ...(images && images.length > 0 ? { images } : {}),
    ...(sources ? { sources } : {}),
    ...(about ? { about } : {}),
    ...(id ? { questionId: id } : {}),
  };
  const text = question ?? latest?.text;
  return Object.keys(opts).length ? runUserAction(mode, text, opts) : runUserAction(mode, text);
}
