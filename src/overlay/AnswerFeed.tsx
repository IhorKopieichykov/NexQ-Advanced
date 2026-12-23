import { useCallback, useEffect, useMemo, useState } from "react";
import { ArrowDown, Sparkles } from "lucide-react";
import { Trans } from "react-i18next";
import { buildFeed, type FeedCard } from "../lib/answerFeed";
import { useDemoStore } from "../demo/demoStore";
import { useAIActionsStore } from "../stores/aiActionsStore";
import { useConfigStore } from "../stores/configStore";
import { useMeetingStore } from "../stores/meetingStore";
import { useQuestionStore } from "../stores/questionStore";
import { useStreamStore } from "../stores/streamStore";
import { useT } from "../i18n";
import { AnswerCard } from "./AnswerCard";
import { useFeedScroll } from "./useFeedScroll";

function useFeed(): FeedCard[] {
  const questions = useQuestionStore((s) => s.questions);
  const withdrawn = useQuestionStore((s) => s.withdrawn);
  const answers = useQuestionStore((s) => s.answers);
  const queue = useQuestionStore((s) => s.queue);
  const requests = useStreamStore((s) => s.requests);
  const responses = useStreamStore((s) => s.responseHistory);
  const isStreaming = useStreamStore((s) => s.isStreaming);
  const streamRequestId = useStreamStore((s) => s.streamRequestId);
  const pendingRequestId = useStreamStore((s) => s.pendingRequestId);
  const currentMode = useStreamStore((s) => s.currentMode);
  return useMemo(
    () => buildFeed({
      // The store lists the newest first: cards of the same millisecond keep the order asked.
      questions: [...questions].reverse().concat(withdrawn), requests, answers, queue, responses,
      isStreaming, streamRequestId, pendingRequestId, currentMode,
    }),
    [questions, withdrawn, requests, answers, queue, responses, isStreaming, streamRequestId, pendingRequestId, currentMode],
  );
}

/** Which cards are open: the ones opened for you, and what you opened or closed yourself. */
function useExpanded(cards: FeedCard[]) {
  const [opened, setOpened] = useState<Set<string>>(() => {
    const newest = [...cards].reverse().find((c) => c.attempts.length > 0);
    return new Set(newest ? [newest.key] : []);
  });
  const [chosen, setChosen] = useState<Record<string, boolean>>({});

  const running = cards.find((c) => c.status === "Generating")?.key;
  useEffect(() => {
    if (running) setOpened((keys) => new Set(keys).add(running));
  }, [running]);

  const isExpanded = (key: string) => chosen[key] ?? opened.has(key);
  const setExpanded = useCallback((key: string, open: boolean) => setChosen((c) => ({ ...c, [key]: open })), []);
  /** Goes to a card: the ones opened for you before it close. */
  const moveTo = useCallback((key: string) => {
    setOpened(new Set([key]));
    setChosen(({ [key]: _, ...rest }) => rest);
  }, []);
  const showOnly = useCallback((key: string) => {
    setOpened(new Set([key]));
    setChosen({});
  }, []);
  return { isExpanded, setExpanded, moveTo, showOnly };
}

export function AnswerFeed({ proseStyle }: { proseStyle: React.CSSProperties }) {
  const t = useT("overlay");
  const cards = useFeed();
  const activeMeetingId = useMeetingStore((s) => s.activeMeeting?.id);
  const isDemo = useDemoStore((s) => s.isDemoActive);
  const { questionDetection, autoTrigger } = useAIActionsStore((s) => s.configs.globalDefaults);
  const assistKey = useConfigStore((s) => s.hotkeys.mode_assist);
  const error = useStreamStore((s) => (s.requests.some((r) => r.error) ? null : s.error));
  const { isExpanded, setExpanded, moveTo, showOnly } = useExpanded(cards);

  const running = cards.find((c) => c.status === "Generating");
  // An answer the queue started is the only one the user did not ask for.
  const automatic = useQuestionStore((s) =>
    !!s.queue?.active?.automatic && !!running?.attempts.some((a) => a.requestId === s.queue?.active?.request_id));
  const words = useStreamStore((s) => s.isStreaming && s.currentContent.length > 0);
  // A launched card only has to be open: the feed goes to it when its answer starts.
  const launch = useCallback((key: string) => setExpanded(key, true), [setExpanded]);
  const scroll = useFeedScroll({
    running: running?.key,
    requestId: running?.attempts.find((a) => a.running)?.requestId,
    asked: !automatic,
    words,
    latest: [...cards].reverse().find((c) => c.attempts.length > 0)?.key,
    moveTo,
    showOnly,
  });

  const queued = cards.filter((c) => c.status === "Queued").length;
  const label = scroll.unseen > 0
    ? t("aiResponse.newAnswers", { count: scroll.unseen })
    : scroll.above ? t("aiResponse.goToLatest") : null;
  const jump = label && [label, queued > 0 ? t("aiResponse.moreQueued", { count: queued }) : null].filter(Boolean).join(" · ");

  return (
    <div className="absolute inset-0">
      <div
        ref={scroll.listRef}
        onScroll={scroll.onScroll}
        onWheel={scroll.onWheel}
        onKeyDown={scroll.onKeyDown}
        onPointerDown={scroll.onPointerDown}
        className="absolute inset-0 overflow-y-auto"
        role="feed"
        aria-label={t("aiResponse.contentLabel")}
      >
        {cards.length === 0 && !error ? (
          <div className="flex h-full flex-col items-center justify-center gap-2 text-xs text-muted-foreground/50">
            <Sparkles className="h-5 w-5 text-primary/30" aria-hidden="true" />
            {questionDetection && <p>{t("questions.listening")}</p>}
            {assistKey && (
              <p>
                <Trans
                  i18nKey="aiResponse.emptyHint"
                  ns="overlay"
                  values={{ key: assistKey }}
                  components={{ k: <kbd className="mx-0.5 rounded border border-border/30 bg-secondary/30 px-1.5 py-0.5 font-mono text-meta text-foreground/70" /> }}
                />
              </p>
            )}
          </div>
        ) : (
          <div ref={scroll.observeContent} className="flex flex-col gap-1.5">
            {cards.map((card) => (
              <AnswerCard
                key={card.key}
                card={card}
                expanded={isExpanded(card.key)}
                meetingId={isDemo ? undefined : activeMeetingId}
                paused={!(questionDetection && autoTrigger)}
                proseStyle={proseStyle}
                onToggle={setExpanded}
                onLaunch={launch}
              />
            ))}
            {error && <p className="text-xs text-destructive/70">{error}</p>}
          </div>
        )}
        <div ref={scroll.spacerRef} aria-hidden="true" />
      </div>
      {jump && (
        <button
          type="button"
          onClick={scroll.goToLatest}
          className="absolute bottom-1.5 left-1/2 z-10 flex -translate-x-1/2 items-center gap-1.5 whitespace-nowrap rounded-full border border-border/30 bg-popover px-3 py-1 text-meta font-medium text-popover-foreground shadow-md cursor-pointer ui-focus"
        >
          <ArrowDown className="h-3 w-3" aria-hidden="true" />
          {jump}
        </button>
      )}
    </div>
  );
}
