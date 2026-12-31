import { useCallback, useEffect, useMemo, useState } from "react";
import { ArrowDown, Sparkles } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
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
import { useFeedScroll, type RunningAnswer } from "./useFeedScroll";

function useFeed(): FeedCard[] {
  const questions = useQuestionStore((s) => s.questions);
  const answers = useQuestionStore((s) => s.answers);
  const queue = useQuestionStore((s) => s.queue);
  const requests = useStreamStore((s) => s.requests);
  const responses = useStreamStore((s) => s.responseHistory);
  const running = useStreamStore((s) => s.running);
  const sent = useStreamStore(useShallow((s) => s.running.filter((id) => s.live[id].phase === "sending")));
  return useMemo(
    () => buildFeed({ questions, requests, answers, queue, responses, running, sent }),
    [questions, requests, answers, queue, responses, running, sent],
  );
}

/** The answers on their way, in the order of their cards. */
function useRunningAnswers(cards: FeedCard[]): RunningAnswer[] {
  const written = useStreamStore(useShallow((s) => s.running.filter((id) => s.live[id].firstTokenAt !== null)));
  return useMemo(
    () => cards.flatMap(({ key, attempts }) => attempts.flatMap(({ running, requestId, automatic }) =>
      running && requestId ? [{ key, requestId, asked: !automatic, words: written.includes(requestId) }] : [])),
    [cards, written],
  );
}

/** Which cards are open. Answers open for you; only you close them. */
function useExpanded(cards: FeedCard[]) {
  const [opened, setOpened] = useState<Set<string>>(() => {
    const newest = [...cards].reverse().find((c) => c.attempts.length > 0);
    return new Set(newest ? [newest.key] : []);
  });
  const [chosen, setChosen] = useState<Record<string, boolean>>({});

  useEffect(() => {
    const running = cards.filter((c) => c.status === "Generating").map((c) => c.key);
    setOpened((keys) => (running.every((key) => keys.has(key)) ? keys : new Set([...keys, ...running])));
  }, [cards]);

  const isExpanded = (key: string) => chosen[key] ?? opened.has(key);
  const setExpanded = useCallback((key: string, open: boolean) => setChosen((c) => ({ ...c, [key]: open })), []);
  return { isExpanded, setExpanded };
}

export function AnswerFeed({ proseStyle }: { proseStyle: React.CSSProperties }) {
  const t = useT("overlay");
  const cards = useFeed();
  const activeMeetingId = useMeetingStore((s) => s.activeMeeting?.id);
  const isDemo = useDemoStore((s) => s.isDemoActive);
  const { questionDetection, autoTrigger } = useAIActionsStore((s) => s.configs.globalDefaults);
  const assistKey = useConfigStore((s) => s.hotkeys.mode_assist);
  const { isExpanded, setExpanded } = useExpanded(cards);
  // A launched card only has to be open: the feed goes to it when its answer starts.
  const launch = useCallback((key: string) => setExpanded(key, true), [setExpanded]);
  const scroll = useFeedScroll({
    running: useRunningAnswers(cards),
    latest: [...cards].reverse().find((c) => c.attempts.length > 0)?.key,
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
        // The list keeps its own place, alike in every webview.
        className="absolute inset-0 overflow-y-auto [overflow-anchor:none]"
        role="feed"
        aria-label={t("aiResponse.contentLabel")}
      >
        {cards.length === 0 ? (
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
