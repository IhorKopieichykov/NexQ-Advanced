import { useEffect } from "react";
import i18n from "../i18n";
import { aiIsSetUp } from "../lib/meetingAiCheck";
import { LLM_LABELS } from "../lib/llmLabels";
import { useAIActionsStore } from "../stores/aiActionsStore";
import { useConfigStore } from "../stores/configStore";
import { useMeetingStore } from "../stores/meetingStore";
import { useQuestionStore } from "../stores/questionStore";
import { useToastStore, type ToastAction } from "../stores/toastStore";

export const MODELS_NOT_SET_UP_KEY = "meeting-models-not-set-up";
export const CLASSIFIER_DOWN_KEY = "meeting-classifier-down";

const openTab = (tab: "classifier" | "llm") => () => useMeetingStore.getState().openSettings(tab);
const classifierSettings = (): ToastAction => ({ label: i18n.t("app:meeting.openClassifierSettings"), onClick: openTab("classifier") });
const aiSettings = (): ToastAction => ({ label: i18n.t("app:meeting.openAiSettings"), onClick: openTab("llm") });

/** Shows a notice while `show` is true. One the user closed comes back only when its reason does. */
function useStickyNotice(key: string, show: boolean, message: () => string, action: () => ToastAction, reason: string) {
  useEffect(() => {
    if (!show) return;
    const { setStickyToast, dismissByKey } = useToastStore.getState();
    setStickyToast(key, message(), "warning", action());
    return () => dismissByKey(key);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, show, reason]);
}

/**
 * What the running meeting's models lack, for the window on screen: a model that isn't set up, and a
 * classifier that stopped answering. Each notice goes away with its reason, and with the meeting.
 */
export function useMeetingModelNotices(meetingId: string | null): void {
  // Without Question Detection the classifier has nothing to do.
  const detection = useAIActionsStore((s) => s.configs.globalDefaults.questionDetection);
  const noClassifier = useConfigStore((s) => !s.classifier.model.trim()) && detection;
  const noAi = !useConfigStore(aiIsSetUp);
  const down = useQuestionStore((s) => s.queue?.classifier_down ?? false);

  const missing = noClassifier && noAi ? "Both" : noClassifier ? "Classifier" : "Ai";
  useStickyNotice(
    MODELS_NOT_SET_UP_KEY,
    !!meetingId && (noClassifier || noAi),
    () => i18n.t(`app:meeting.notSetUp${missing}`),
    () => {
      if (!noClassifier) return aiSettings();
      return noAi ? { ...classifierSettings(), secondary: aiSettings() } : classifierSettings();
    },
    missing,
  );
  useStickyNotice(
    CLASSIFIER_DOWN_KEY,
    !!meetingId && down,
    () => i18n.t("app:meeting.classifierDown", { provider: LLM_LABELS[useConfigStore.getState().classifier.provider] }),
    classifierSettings,
    "down",
  );
}
