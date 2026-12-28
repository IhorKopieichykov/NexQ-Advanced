// Dispatches live AI actions.
import { useAIActionsStore } from "../stores/aiActionsStore";
import { runUserAction } from "./userAction";
import { requestToggles } from "../stores/assistSourcesStore";
import type { ImageAttachment, SelectionAbout } from "./types";
import { latestQuestion, useQuestionStore } from "../stores/questionStore";

/** An automatic answer gives way to manually requested actions. */
export function useAutoAnswerRunning(): boolean {
  return useQuestionStore((s) => s.queue?.active?.automatic === true);
}

export function runYourAction(
  mode: string, question?: string, images?: ImageAttachment[], about?: SelectionAbout, questionId?: string,
): Promise<void> {
  const latest = useAIActionsStore.getState().configs.globalDefaults.questionDetection
    && mode === "Assist" && question === undefined && !about
    ? latestQuestion(useQuestionStore.getState()) : undefined;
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
