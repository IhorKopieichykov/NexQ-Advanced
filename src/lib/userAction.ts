// A user-invoked AI action (button, shortcut, Ask, detected question): the
// picked transcript scope is resolved and sent, the right panel shows
// "Sending…" at once, and a non-sticky scope goes back to the default.
// Background generations (summary, action items, bookmarks) call
// generateAssist directly and never carry a scope.

import { generateAssist, runLiveAction } from "./ipc";
import { resolveScope, DEFAULT_CONTEXT_SCOPE } from "./contextScope";
import { actionNameForMode } from "./actionNames";
import i18n from "../i18n";
import type { GenerateAssistOptions, ImageAttachment, SelectionAbout, SourceToggles } from "./types";
import { useConfigStore } from "../stores/configStore";
import { useStreamStore } from "../stores/streamStore";
import { useAIActionsStore } from "../stores/aiActionsStore";
import { useDemoStore } from "../demo/demoStore";
import { useMeetingStore } from "../stores/meetingStore";
import { useQuestionStore } from "../stores/questionStore";
import { useSpeakerStore } from "../stores/speakerStore";
import { resolveAsker } from "./questionAsker";

/** The name the action row shows for `mode` ("F/U", a custom action's name...), in the interface language. */
export function actionLabel(mode: string): string {
  return actionNameForMode(useAIActionsStore.getState().configs.actions, mode, i18n.t.bind(i18n));
}

/**
 * Resolves once the answer has finished (or was stopped); rejects when it
 * couldn't start (the code "ai.generationRunning" when another answer is running). `requestId` lets the
 * caller name the request, to stop exactly this one later.
 */
export async function runUserAction(
  mode: string,
  customQuestion?: string,
  opts: {
    requestId?: string;
    questionId?: string;
    images?: ImageAttachment[];
    /**
     * The Notes / Tools pills when the user asks. Only an answer the user asked
     * for passes this; an automatic answer (Auto-Answer) never does.
     */
    sources?: SourceToggles;
    /** Transcript lines the user picked for this request (the question is then what they typed about them). */
    about?: SelectionAbout;
  } = {},
): Promise<void> {
  const config = useConfigStore.getState();
  const setting = config.contextScope ?? DEFAULT_CONTEXT_SCOPE;
  const stream = useStreamStore.getState();
  const scope = resolveScope(setting, mode, actionLabel(mode), stream.lastUserRequest, Date.now());
  const requestId = opts.requestId ?? crypto.randomUUID();
  const meetingId = useDemoStore.getState().isDemoActive ? undefined : useMeetingStore.getState().activeMeeting?.id;
  const questionId = opts.questionId;
  const tracked = questionId ? useQuestionStore.getState().questions.find((question) => question.id === questionId) : undefined;
  // The slot may still belong to the preceding request.
  const busy = stream.isStreaming || stream.phase === "sending";

  stream.setPending(mode, requestId, opts.sources, opts.about, { questionId, text: customQuestion });
  // A one-off scope is used up by this action (not by a click the running
  // stream will refuse).
  if (!config.contextScopeSticky && setting.kind !== "default" && !busy) {
    config.setContextScope({ ...setting, kind: "default" });
  }

  try {
    const input: GenerateAssistOptions = {
      requestId,
      scope,
      images: opts.images,
      ...(opts.sources ? { sources: opts.sources } : {}),
      ...(opts.about ? { selectedSegmentIds: opts.about.segmentIds } : {}),
      ...(tracked ? { askedBy: resolveAsker(tracked.speakerKey, useSpeakerStore.getState().speakers)?.name ?? null } : {}),
    };
    if (meetingId) {
      await runLiveAction(meetingId, questionId, mode, customQuestion, input);
    } else {
      await generateAssist(mode, customQuestion, input);
    }
  } catch (err) {
    const store = useStreamStore.getState();
    store.clearPending(requestId);
    // The request failed after its stream started, and the backend's error event
    // didn't end it: don't leave the answer panel streaming forever.
    if (store.isStreaming && store.streamRequestId === requestId) {
      store.setError(typeof err === "string" ? err : err instanceof Error ? err.message : "Request failed");
    }
    throw err;
  } finally {
    if (meetingId) useStreamStore.getState().clearPending(requestId);
  }
}
