import { useElementSize, NARROW_CARD_PX } from "./useElementSize";
import { HelpCircle, Sparkles, Check, Clock, X, ListPlus, ListMinus } from "lucide-react";
import { queueQuestion, runYourAction } from "../lib/autoAnswer";
import { backendTextNow } from "../lib/backendMessage";
import { dismissLiveQuestion } from "../lib/ipc";
import { useDemoStore } from "../demo/demoStore";
import { useMeetingStore } from "../stores/meetingStore";
import { useAIActionsStore } from "../stores/aiActionsStore";
import { useQuestionStore, type TrackedQuestion } from "../stores/questionStore";
import { showToast } from "../stores/toastStore";
import type { QuestionStatus } from "../lib/types";
import { useT } from "../i18n";
import { Tooltip } from "../ui/Tooltip";
import { ActionTip } from "./ActionTip";
import { TruncatedText } from "../ui/TruncatedText";
import { AskedBy, AskerDot } from "./AskedBy";
import { askerDisplayName, resolveAsker } from "../lib/questionAsker";
import { useSpeakerStore } from "../stores/speakerStore";

export function QuestionPanel() {
  const questionDetection = useAIActionsStore((s) => s.configs.globalDefaults.questionDetection);
  if (!questionDetection) return null;
  return (
    <div className="shrink-0 rounded-xl border border-info/10 bg-info/5 px-4 py-3">
      <QuestionDetector />
    </div>
  );
}

export function QuestionDetector() {
  const t = useT("overlay");
  const questions = useQuestionStore((s) => s.questions);
  const queue = useQuestionStore((s) => s.queue);
  const meetingId = useMeetingStore((s) => s.activeMeeting?.id);
  const isDemo = useDemoStore((s) => s.isDemoActive);
  const answers = useQuestionStore((s) => s.answers);
  const canQueue = !!meetingId && !isDemo;
  const lastAnswerOf = (id: string) => [...answers].reverse().find((answer) => answer.question_id === id);
  const statusOf = (id: string): QuestionStatus | undefined => {
    if (queue?.active?.question_id === id) return "Generating";
    if (queue?.questions.some((entry) => entry.question_id === id)) return "Queued";
    return lastAnswerOf(id)?.status;
  };
  const failureOf = (id: string) => {
    const error = statusOf(id) === "Failed" ? lastAnswerOf(id)?.error : null;
    return error ? backendTextNow(error) : null;
  };
  const statusLabel = (status: QuestionStatus | undefined) => {
    switch (status) {
      case "Queued": return t("questions.queued");
      case "Generating": return t("questions.generating");
      case "Answered": return t("questions.answered");
      case "Failed": return t("questions.failed");
      case "Cancelled": return t("questions.cancelled");
      default: return t("questions.assist");
    }
  };

  const handleAssist = (question: TrackedQuestion) => {
    if (statusOf(question.id) === "Generating") return;
    runYourAction("Assist", question.text, undefined, undefined, question.id).catch(() => {
      showToast(t("questions.generateFailed"), "error");
    });
  };

  const handleDismiss = (question: TrackedQuestion, event: React.MouseEvent) => {
    event.stopPropagation();
    useQuestionStore.getState().dismiss(question.id);
  };

  // In a meeting a question stays listed: it only moves in and out of the queue.
  const handleQueue = (question: TrackedQuestion, event: React.MouseEvent) => {
    event.stopPropagation();
    if (!meetingId) return;
    const failed = () => showToast(t("questions.queueFailed"), "error");
    if (statusOf(question.id) === "Queued") {
      void dismissLiveQuestion(meetingId, question.id).catch(failed);
    } else {
      useQuestionStore.getState().markSubmitted(question.id);
      void queueQuestion(meetingId, question, true).catch(failed);
    }
  };
  const queueButton = (question: TrackedQuestion, className: string, icon: string) => {
    const status = statusOf(question.id);
    if (status === "Generating" || status === "Answered") return null;
    const label = t(status === "Queued" ? "questions.removeFromQueue" : "questions.addToQueue");
    const Icon = status === "Queued" ? ListMinus : ListPlus;
    return (
      <Tooltip content={label}>
        <button
          onClick={(e) => handleQueue(question, e)}
          onKeyDown={(e) => e.stopPropagation()}
          aria-label={label}
          className={className}
        >
          <Icon className={icon} aria-hidden="true" />
        </button>
      </Tooltip>
    );
  };

  const latest = questions[0];
  const latestStatus = latest && statusOf(latest.id);
  const answered = latestStatus === "Answered";
  const speakers = useSpeakerStore((s) => s.speakers);
  const latestAsker = resolveAsker(latest?.speakerKey, speakers);
  const asked = latestAsker ? t("questions.askedBy", { name: askerDisplayName(latestAsker, t) }) : null;
  const previousQuestions = questions.slice(1).filter((question, index) => {
    const status = statusOf(question.id);
    return index < 3 || (status !== undefined && status !== "Answered");
  });

  // A narrow card (a narrow dock column) puts the Assist button on its own line.
  const [cardRef, card] = useElementSize<HTMLDivElement>();
  const narrow = card.w > 0 && card.w < NARROW_CARD_PX;

  return (
    <div className="flex flex-col gap-2.5" role="region" aria-label={t("questions.region")}>
      {/* Latest question — prominent card */}
      <div
        ref={cardRef}
        className={`group flex items-start gap-3 rounded-lg transition-all duration-200 ${narrow ? "flex-wrap" : ""} ${
          latest ? "cursor-pointer hover:bg-info/10 question-card-enter" : ""
        }`}
        onClick={() => latest && handleAssist(latest)}
        onKeyDown={(e) => { if (latest && (e.key === "Enter" || e.key === " ")) { e.preventDefault(); handleAssist(latest); } }}
        role={latest ? "button" : undefined}
        tabIndex={latest ? 0 : undefined}
        aria-label={latest ? t(answered ? "questions.cardAnswered" : "questions.cardAssist", { text: asked ? `${asked}: ${latest.text}` : latest.text }) : undefined}
      >
        <div className="relative mt-0.5 shrink-0" aria-hidden="true">
          <HelpCircle className={`h-5 w-5 transition-colors ${latest ? "text-info" : "text-muted-foreground/50"}`} />
          {latest && !answered && (
            <span className="absolute -top-0.5 -right-0.5 h-2 w-2 rounded-full bg-info animate-pulse" />
          )}
          {answered && (
            <span className="absolute -top-0.5 -right-0.5 flex h-3 w-3 items-center justify-center rounded-full bg-success">
              <Check className="h-2 w-2 text-white" />
            </span>
          )}
        </div>

        <div className="flex-1 min-w-0">
          {latest ? (
            <>
              <AskedBy speakerKey={latest.speakerKey} />
              <p className="text-sm leading-relaxed font-medium text-foreground/90">
                &ldquo;{latest.text}&rdquo;
              </p>
              {failureOf(latest.id) && (
                <p className="mt-0.5 text-xs text-destructive/70">{failureOf(latest.id)}</p>
              )}
            </>
          ) : (
            <p className="text-xs text-muted-foreground/50">
              {t("questions.listening")}
            </p>
          )}
        </div>

        {latest && (
          <div className={`flex shrink-0 items-center gap-1 ${narrow ? "basis-full justify-end" : ""}`}>
            <Tooltip content={<ActionTip name={t("questions.assist")} help={t("questions.help.assist")} />}>
              <button
                onClick={(e) => { e.stopPropagation(); handleAssist(latest); }}
                disabled={latestStatus === "Generating"}
                aria-label={latestStatus === "Generating" ? statusLabel(latestStatus) : t("questions.getAssistance")}
                className={`flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-semibold transition-all duration-150 cursor-pointer ${
                  answered
                    ? "bg-success/10 border border-success/20 text-success"
                    : "bg-info/10 border border-info/20 text-info hover:bg-info/20"
                }`}
              >
                {answered ? (
                  <><Check className="h-3.5 w-3.5" aria-hidden="true" />{t("questions.answered")}</>
                ) : (
                  <><Sparkles className="h-3.5 w-3.5" aria-hidden="true" />{statusLabel(latestStatus)}</>
                )}
              </button>
            </Tooltip>
            {canQueue ? queueButton(
              latest,
              "rounded-lg p-1.5 text-muted-foreground/60 transition-all duration-150 hover:bg-info/10 hover:text-info cursor-pointer",
              "h-3.5 w-3.5",
            ) : (
              <Tooltip content={<ActionTip name={t("questions.dismiss")} help={t("questions.help.dismiss")} />}>
                <button
                  onClick={(e) => handleDismiss(latest, e)}
                  aria-label={t("questions.dismiss")}
                  className="rounded-lg p-1.5 text-muted-foreground/30 opacity-0 transition-all duration-150 hover:bg-destructive/10 hover:text-destructive group-hover:opacity-100 cursor-pointer"
                >
                  <X className="h-3.5 w-3.5" aria-hidden="true" />
                </button>
              </Tooltip>
            )}
          </div>
        )}
      </div>

      {/* Previous questions — compact list */}
      {previousQuestions.length > 0 && (
        <div className="flex max-h-32 flex-col gap-1 overflow-y-auto">
          {previousQuestions.map((q) => {
            const status = statusOf(q.id);
            const complete = status === "Answered";
            return (
              <div
                key={q.id}
                className={`group/q flex items-center gap-2 rounded-lg px-2.5 py-1.5 text-left transition-all duration-150 question-card-enter ${
                  complete
                    ? "bg-success/5 border border-success/10"
                    : "bg-card/20 hover:bg-card/40 hover:border-border/20 cursor-pointer"
                }`}
                onClick={() => handleAssist(q)}
                role="button"
                tabIndex={0}
                onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); handleAssist(q); } }}
              >
                <div className="shrink-0">
                  {complete ? (
                    <div className="flex h-4 w-4 items-center justify-center rounded-full bg-success/20">
                      <Check className="h-2.5 w-2.5 text-success" />
                    </div>
                  ) : (
                    <div className="flex h-4 w-4 items-center justify-center rounded-full bg-muted/30">
                      <Clock className="h-2.5 w-2.5 text-muted-foreground/60" />
                    </div>
                  )}
                </div>

                <AskerDot speakerKey={q.speakerKey} />
                <TruncatedText text={q.text} className={`flex-1 text-xs leading-snug transition-colors ${
 complete
 ?"text-success/70 font-medium"
 :"text-muted-foreground/60 group-hover/q:text-foreground/80"
 }`} />

                {status && (failureOf(q.id) ? (
                  <Tooltip content={failureOf(q.id)}>
                    <span className="shrink-0 text-xs text-destructive/70">{statusLabel(status)}</span>
                  </Tooltip>
                ) : (
                  <span className="shrink-0 text-xs text-muted-foreground">{statusLabel(status)}</span>
                ))}
                {!status && (
                  <Sparkles className="h-3 w-3 shrink-0 text-info/0 group-hover/q:text-info/60 transition-colors" />
                )}
                {canQueue ? queueButton(
                  q,
                  "rounded p-0.5 text-muted-foreground/50 transition-all duration-150 hover:bg-info/10 hover:text-info cursor-pointer",
                  "h-3 w-3",
                ) : (
                  <Tooltip content={t("questions.dismiss")}>
                    <button
                      onClick={(e) => handleDismiss(q, e)}
                      aria-label={t("questions.dismiss")}
                      className="rounded p-0.5 text-muted-foreground/0 opacity-0 transition-all duration-150 hover:bg-destructive/10 hover:text-destructive group-hover/q:opacity-100 group-hover/q:text-muted-foreground/30 cursor-pointer"
                    >
                      <X className="h-3 w-3" aria-hidden="true" />
                    </button>
                  </Tooltip>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
