import { memo, useLayoutEffect, useRef, useState } from "react";
import { Check, ChevronLeft, ChevronRight, Copy, Globe, ListMinus, ListPlus, Sparkles, Square } from "lucide-react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import type { FeedAttempt, FeedCard } from "../lib/answerFeed";
import { noRemoteImages } from "../lib/answerMarkdown";
import { pastActionName } from "../lib/actionNames";
import { queueQuestion, runYourAction } from "../lib/autoAnswer";
import { backendTextNow } from "../lib/backendMessage";
import { cancelGeneration, dismissLiveQuestion } from "../lib/ipc";
import { revealSelection, selectedLinesLabel } from "../lib/transcriptSelection";
import type { AIResponse, StreamSource } from "../lib/types";
import { useAIActionsStore } from "../stores/aiActionsStore";
import { useQuestionStore, type TrackedQuestion } from "../stores/questionStore";
import { useStreamStore } from "../stores/streamStore";
import { showToast } from "../stores/toastStore";
import { SourceActivityLines, SourceNotices } from "../sources/SourceActivityLines";
import { SourceChips } from "../sources/SourceChips";
import { useT } from "../i18n";
import { Tooltip } from "../ui/Tooltip";
import { TruncatedText } from "../ui/TruncatedText";
import { ActionTip } from "./ActionTip";
import { AskedBy, AskerDot } from "./AskedBy";
import { CHIP_BASE, CHIP_OFF } from "./chipStyles";
import { ResponseProgress } from "./ResponseProgress";
import { formatDuration } from "./responseFormat";

export interface AnswerCardProps {
  card: FeedCard;
  expanded: boolean;
  /** Set during a meeting: questions can be moved in and out of the queue. */
  meetingId?: string;
  /** Waiting questions are not being answered (Auto-Answer is off). */
  paused: boolean;
  proseStyle: React.CSSProperties;
  onToggle: (key: string, open: boolean) => void;
  onLaunch: (key: string) => void;
}

const STATUS_STYLES = {
  Queued: "text-muted-foreground",
  Generating: "text-primary",
  Answered: "text-success",
  Failed: "text-destructive/80",
  Cancelled: "text-muted-foreground",
} as const;

const ICON_BUTTON = "rounded-lg p-1 text-muted-foreground/60 transition-colors duration-150 hover:bg-accent hover:text-foreground cursor-pointer ui-focus";

/** The attempt a card opens on: the newest one with words, so a failed retry never hides an answer. */
function shownByDefault(attempts: FeedAttempt[]): number {
  for (let i = attempts.length - 1; i >= 0; i--) {
    if (attempts[i].running || attempts[i].response) return i;
  }
  return attempts.length - 1;
}

export const AnswerCard = memo(function AnswerCard({
  card, expanded, meetingId, paused, proseStyle, onToggle, onLaunch,
}: AnswerCardProps) {
  const t = useT("overlay");
  const actions = useAIActionsStore((s) => s.configs.actions);
  const { question, status, attempts } = card;
  const modeName = pastActionName(actions, card.mode, t);
  const title = question?.text ?? (card.text ? `${modeName}: ${card.text}` : modeName);
  const running = attempts.find((a) => a.running);

  // A pick among the attempts lasts until the next attempt.
  const [pick, setPick] = useState<{ index: number; count: number } | null>(null);
  const index = pick?.count === attempts.length ? pick.index : shownByDefault(attempts);
  const shown = attempts[index];
  const last = attempts[attempts.length - 1];

  const statusText = () => {
    switch (status) {
      case "Queued":
        return paused ? t("questions.paused") : t("questions.queuedAt", { position: card.queuePosition ?? 1 });
      case "Generating": return t("questions.generating");
      case "Answered": return t("questions.answered");
      case "Failed": return t("questions.failed");
      case "Cancelled": return t("questions.cancelled");
      default: return null;
    }
  };

  const launch = (asked: TrackedQuestion) => {
    onLaunch(card.key);
    useQuestionStore.getState().markSubmitted(asked.id);
    runYourAction("Assist", asked.text, undefined, undefined, asked.id).catch(() => {
      showToast(t("questions.generateFailed"), "error");
    });
  };
  const toggleQueue = (asked: TrackedQuestion) => {
    if (!meetingId) return;
    const failed = () => showToast(t("questions.queueFailed"), "error");
    if (status === "Queued") {
      void dismissLiveQuestion(meetingId, asked.id).catch(failed);
    } else {
      useQuestionStore.getState().markSubmitted(asked.id);
      void queueQuestion(meetingId, asked, true).catch(failed);
    }
  };
  const stop = () => {
    cancelGeneration(running?.requestId).catch(() => showToast(t("modeButtons.cancelFailed"), "error"));
  };
  const queueLabel = t(status === "Queued" ? "questions.removeFromQueue" : "questions.addToQueue");

  return (
    <article
      data-feed-key={card.key}
      data-feed-reading={expanded && shown?.response && !shown.running ? true : undefined}
      className={`snap-start flex max-h-[var(--feed-height,none)] shrink-0 flex-col overflow-hidden rounded-xl border question-card-enter ${
        status === "Generating" ? "border-primary/30 bg-primary/5" : question ? "border-info/10 bg-info/5" : "border-border/20 bg-card/20"
      }`}
    >
      <header className="flex shrink-0 cursor-pointer items-start gap-2 px-3 py-2 hover:bg-accent/20" onClick={() => onToggle(card.key, !expanded)}>
        {question && !expanded && <span className="mt-1 shrink-0"><AskerDot speakerKey={question.speakerKey} /></span>}
        <div className="min-w-0 flex-1">
          {question && expanded && <AskedBy speakerKey={question.speakerKey} />}
          <button type="button" aria-expanded={expanded} className="block w-full min-w-0 text-left text-sm font-medium leading-relaxed text-foreground/90 ui-focus">
            {expanded
              ? <span className="block whitespace-pre-wrap break-words">{title}</span>
              : <TruncatedText text={title} className="block" />}
          </button>
        </div>
        {status && <span className={`shrink-0 text-xs leading-6 ${STATUS_STYLES[status]}`}>{statusText()}</span>}
        <div className="flex shrink-0 items-center gap-0.5" onClick={(e) => e.stopPropagation()}>
          {running && (
            <Tooltip content={t("questions.stop")}>
              <button type="button" onClick={stop} aria-label={t("questions.stop")} className={ICON_BUTTON}>
                <Square className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            </Tooltip>
          )}
          {question && status !== "Generating" && (
            <Tooltip content={<ActionTip name={t("questions.assist")} help={t("questions.help.assist")} />}>
              <button type="button" onClick={() => launch(question)} aria-label={t("questions.assist")} className={ICON_BUTTON}>
                <Sparkles className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            </Tooltip>
          )}
          {question && meetingId && status !== "Generating" && status !== "Answered" && (
            <Tooltip content={queueLabel}>
              <button type="button" onClick={() => toggleQueue(question)} aria-label={queueLabel} className={ICON_BUTTON}>
                {status === "Queued"
                  ? <ListMinus className="h-3.5 w-3.5" aria-hidden="true" />
                  : <ListPlus className="h-3.5 w-3.5" aria-hidden="true" />}
              </button>
            </Tooltip>
          )}
        </div>
      </header>

      {expanded && shown && (
        <>
          {/* The progress line names the action while the answer is on its way. */}
          {(!shown.running || attempts.length > 1) && (
            <div className="flex shrink-0 items-center gap-2 border-t border-border/10 px-3 py-1">
              <AnswerMeta response={shown.response} modeName={modeName} />
              {attempts.length > 1 && (
                <div className="flex shrink-0 items-center text-meta tabular-nums text-muted-foreground/60">
                  <button type="button" disabled={index === 0} aria-label={t("aiResponse.previousAttempt")} className={`${ICON_BUTTON} disabled:opacity-30`} onClick={() => setPick({ index: index - 1, count: attempts.length })}>
                    <ChevronLeft className="h-3 w-3" aria-hidden="true" />
                  </button>
                  {index + 1}/{attempts.length}
                  <button type="button" disabled={index === attempts.length - 1} aria-label={t("aiResponse.nextAttempt")} className={`${ICON_BUTTON} disabled:opacity-30`} onClick={() => setPick({ index: index + 1, count: attempts.length })}>
                    <ChevronRight className="h-3 w-3" aria-hidden="true" />
                  </button>
                </div>
              )}
              {shown.response && <CopyButton content={shown.response.content} />}
            </div>
          )}
          <AnswerBody live={!!shown.running}>
            {shown.running ? <LiveAnswer requestId={shown.requestId} proseStyle={proseStyle} /> : (
              <div className="space-y-2.5">
                <AttemptOutcome attempt={shown} />
                {shown !== last && <AttemptOutcome attempt={last} />}
                {shown.response && <FinishedAnswer response={shown.response} proseStyle={proseStyle} />}
              </div>
            )}
          </AnswerBody>
        </>
      )}
    </article>
  );
});

/** The card's own scroll. A live answer stays on its newest words until you scroll up. */
function AnswerBody({ live, children }: { live: boolean; children: React.ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const stuck = useRef(true);
  const length = useStreamStore((s) => (live ? s.currentContent.length : 0));
  useLayoutEffect(() => {
    if (live && stuck.current && ref.current) ref.current.scrollTop = ref.current.scrollHeight;
  }, [live, length]);
  return (
    <div
      ref={ref}
      className="min-h-0 overflow-y-auto px-3 pb-2"
      onScroll={(e) => {
        const el = e.currentTarget;
        stuck.current = el.scrollHeight - el.scrollTop - el.clientHeight < 30;
      }}
    >
      {children}
    </div>
  );
}

function Markdown({ content }: { content: string }) {
  return (
    <ReactMarkdown remarkPlugins={[remarkGfm]} components={noRemoteImages}>
      {content}
    </ReactMarkdown>
  );
}

const PROSE = "prose prose-sm prose-invert max-w-none leading-relaxed";

/** The answer on its way: progress, then the words as they arrive. */
function LiveAnswer({ requestId, proseStyle }: { requestId?: string; proseStyle: React.CSSProperties }) {
  const streaming = useStreamStore((s) => s.isStreaming && (!requestId || s.streamRequestId === requestId));
  const sending = useStreamStore((s) => !s.isStreaming && s.pendingRequestId === requestId);
  const content = useStreamStore((s) => (streaming ? s.currentContent : ""));
  const activity = useStreamStore((s) => s.currentActivity);
  const notices = useStreamStore((s) => s.currentNotices);
  if (!streaming && !sending) return null;
  return (
    <div className="space-y-2.5" aria-atomic="false">
      <ResponseProgress />
      <SourceActivityLines lines={activity.map((a) => a.label)} />
      <SourceNotices notices={notices} />
      {content && (
        <div className={PROSE} style={proseStyle}>
          <Markdown content={content} />
          <span className="inline-block h-3 w-0.5 animate-pulse bg-primary/60 ml-0.5" />
        </div>
      )}
    </div>
  );
}

function FinishedAnswer({ response, proseStyle }: { response: AIResponse; proseStyle: React.CSSProperties }) {
  return (
    <>
      <SourceNotices notices={response.source_notices ?? []} />
      <div className={PROSE} style={proseStyle}>
        <Markdown content={response.content} />
      </div>
      <SourcesList sources={response.sources} />
      <SourceChips chips={response.source_chips ?? []} />
    </>
  );
}

/** Says that an answer is only part of one, or none, and why. */
function AttemptOutcome({ attempt }: { attempt: FeedAttempt }) {
  const t = useT("overlay");
  if (attempt.status === "Cancelled") {
    return <p className="text-xs text-muted-foreground">{t("questions.cancelled")}</p>;
  }
  if (attempt.status !== "Failed") return null;
  const reason = typeof attempt.error === "string" ? attempt.error : attempt.error ? backendTextNow(attempt.error) : "";
  return (
    <p className="text-xs text-destructive/70">
      {t("questions.failed")}
      {reason ? `: ${reason}` : ""}
    </p>
  );
}

/** Mode badge, the picked lines and timing ("1.2 s · first words 0.6 s"). */
function AnswerMeta({ response, modeName }: { response?: AIResponse; modeName: string }) {
  const t = useT("overlay");
  const total = response ? response.total_ms || response.latency_ms : null;
  const details = [
    response?.scope_label,
    total ? formatDuration(total) : null,
    response?.first_token_ms != null ? t("aiResponse.firstWords", { time: formatDuration(response.first_token_ms) }) : null,
  ].filter(Boolean).join(" · ");
  return (
    <div className="flex min-w-0 flex-1 items-center gap-2">
      <span className="shrink-0 rounded-full bg-primary/10 px-2.5 py-0.5 text-meta font-medium text-primary/80">{modeName}</span>
      {response?.about && (
        // What the answer was about: the lines picked in the transcript. Press to see them again.
        <Tooltip content={t("aiResponse.showLines")}>
          <button type="button" onClick={() => revealSelection(response.about!.segmentIds)} className={`${CHIP_BASE} ${CHIP_OFF} shrink-0`}>
            {t("aiResponse.about", { lines: selectedLinesLabel(response.about.count) })}
          </button>
        </Tooltip>
      )}
      {details && <TruncatedText text={details} className="min-w-0 text-meta tabular-nums text-muted-foreground/45" />}
    </div>
  );
}

function CopyButton({ content }: { content: string }) {
  const t = useT("overlay");
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(content);
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch {
      // Clipboard access may fail in some contexts
    }
  };
  const Icon = copied ? Check : Copy;
  return (
    <Tooltip content={t("aiResponse.copy")}>
      <button type="button" onClick={copy} aria-label={t("aiResponse.copy")} className={`${ICON_BUTTON} shrink-0 ${copied ? "text-success" : ""}`}>
        <Icon className="h-3.5 w-3.5" aria-hidden="true" />
      </button>
    </Tooltip>
  );
}

function SourcesList({ sources }: { sources?: StreamSource[] }) {
  if (!sources || sources.length === 0) return null;
  return (
    <div className="flex flex-wrap items-center gap-1.5 border-t border-border/10 pt-2">
      <Globe className="h-3 w-3 shrink-0 text-muted-foreground/40" aria-hidden="true" />
      {sources.map((source, idx) => (
        <TruncatedText
          as="a"
          key={`${source.url}-${idx}`}
          text={source.title}
          href={source.url}
          target="_blank"
          rel="noopener noreferrer"
          aria-label={source.url}
          className="max-w-[14rem] rounded-full bg-accent/30 px-2 py-0.5 text-meta text-muted-foreground/70 hover:bg-accent/50 hover:text-foreground/80 transition-colors"
        />
      ))}
    </div>
  );
}
