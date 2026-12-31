// What the tests in Settings share: the model test and the speech test.

import { useEffect, useState } from "react";
import { Loader2 } from "lucide-react";
import { useFormat, useT } from "../i18n";

/** How often the stopwatch moves. */
const TICK_MS = 100;

/** Milliseconds as "1.2 s". */
export function useSeconds(): (ms: number, digits: number) => string {
  const t = useT("settings-llm");
  const fmt = useFormat();
  return (ms, digits) =>
    t("classifier.seconds", {
      value: fmt.number(Math.max(0, ms) / 1000, { minimumFractionDigits: digits, maximumFractionDigits: digits }),
    });
}

/** Runs from `startedAt` (`performance.now()`) for as long as it is shown. */
export function Stopwatch({ startedAt }: { startedAt: number }) {
  const seconds = useSeconds();
  const [now, setNow] = useState(startedAt);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(performance.now()), TICK_MS);
    return () => window.clearInterval(timer);
  }, [startedAt]);
  return (
    <span role="timer" className="flex items-center gap-1 text-xs tabular-nums text-muted-foreground">
      <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden />
      {seconds(now - startedAt, 1)}
    </span>
  );
}

/** A text of the model or for it, as it is. */
export function TextBox({ label, text }: { label: string; text: string }) {
  return (
    <div>
      <p className="mb-1 text-xs text-muted-foreground">{label}</p>
      {/* Focusable: a long text is scrolled with the keyboard too. */}
      <pre
        tabIndex={0}
        role="region"
        aria-label={label}
        className="max-h-60 overflow-y-auto whitespace-pre-wrap break-words rounded-lg border border-border/30 bg-muted/30 p-3 font-mono text-xs text-foreground"
      >
        {text}
      </pre>
    </div>
  );
}
