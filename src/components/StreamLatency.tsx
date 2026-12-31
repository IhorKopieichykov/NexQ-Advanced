// Footer latency indicator: a live "Thinking 2.3 s" / "Writing 3.1 s" timer
// while an answer streams (the first of them, when there are several), then the last answer's time ("1.2 s") with its
// time to first words in the tooltip.

import { useEffect, useState } from "react";
import { Zap } from "lucide-react";
import { currentAnswer, isAnswering, useStreamStore } from "../stores/streamStore";
import { formatDuration, lastAnswerTooltip } from "../lib/agentUsage";
import { Tooltip } from "../ui";
import { useFormat, useT } from "../i18n";

/** Re-render every `ms` while `active`; returns the current time. */
function useNow(active: boolean, ms = 100): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), ms);
    return () => window.clearInterval(timer);
  }, [active, ms]);
  return now;
}

/** `null` when there is nothing to show (no answer yet). */
export function StreamLatency({ divider }: { divider?: React.ReactNode }) {
  const t = useT("app");
  const fmt = useFormat();
  const isStreaming = useStreamStore(isAnswering);
  const startedAt = useStreamStore((s) => currentAnswer(s)?.startedAt);
  const writing = useStreamStore((s) => currentAnswer(s)?.phase === "writing");
  const last = useStreamStore((s) => s.lastAnswer);
  const now = useNow(isStreaming);

  let text: string;
  let title: string | undefined;
  if (isStreaming && startedAt !== undefined) {
    const seconds = fmt.number(Math.max(0, now - startedAt) / 1000, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
    text = t(writing ? "streamLatency.writing" : "streamLatency.thinking", { seconds });
  } else if (last) {
    text = formatDuration(last.latencyMs);
    title = lastAnswerTooltip(last.latencyMs, last.firstTokenMs);
  } else {
    return null;
  }

  return (
    <>
      {divider}
      <Tooltip content={title ?? ""} disabled={!title}>
        <div className="flex items-center gap-1" data-testid="stream-latency">
          <Zap className={`h-3 w-3 ${isStreaming ? "text-primary animate-pulse" : "text-muted-foreground/60"}`} />
          <span
            className={`text-xs tabular-nums font-medium ${isStreaming ? "text-primary" : "text-muted-foreground"}`}
            aria-live="off"
          >
            {text}
          </span>
        </div>
      </Tooltip>
    </>
  );
}
