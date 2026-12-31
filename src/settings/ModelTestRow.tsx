// "Test Model": sends one real request to the chosen model and shows what was sent, what came back and how long it took.

import { useEffect, useRef, useState, type ReactNode } from "react";
import { Loader2, MessageSquare, Square, Timer } from "lucide-react";
import { useFormat, useT } from "../i18n";
import { cancelModelTest } from "../lib/ipc";
import { plainError } from "../lib/plainError";
import type { ModelTestEvent, ModelTestResult } from "../lib/types";
import { Button, ConfirmDialog, SettingRow } from "../ui";

interface Test {
  status: "running" | "done" | "stopped" | "failed";
  startedAt: number;
  /** Known once it ended. */
  totalMs?: number;
  request?: { system: string; user: string };
  reply: string;
  result?: ModelTestResult;
  error?: string;
}

/** How often the stopwatch moves. */
const TICK_MS = 100;

export function ModelTestRow({
  target,
  help,
  inputLabel,
  sample,
  disabled,
  paid,
  run,
  verdict,
}: {
  /** What is tested. When it changes, the running test stops and the old result goes. */
  target: string;
  help: string;
  /** What is typed in the box: a question or a sentence. */
  inputLabel: string;
  sample: string;
  disabled?: boolean;
  /** Asks first: the request goes to a provider that may charge for it. */
  paid?: { provider: string; model: string };
  run: (text: string, onEvent: (event: ModelTestEvent) => void) => Promise<ModelTestResult>;
  /** What the result means, under the reply. */
  verdict?: (result: ModelTestResult) => ReactNode;
}) {
  const t = useT("settings-llm");
  const [text, setText] = useState(sample);
  const [asking, setAsking] = useState(false);
  const [test, setTest] = useState<Test | null>(null);
  // Only the newest run may write; a stopped one still gets its last events.
  const runId = useRef(0);
  const running = useRef(false);

  function stopRun() {
    runId.current += 1;
    if (!running.current) return;
    running.current = false;
    cancelModelTest().catch((e) => console.warn("[ModelTestRow] Failed to stop the test:", e));
  }

  useEffect(
    () => () => {
      stopRun();
      setTest(null);
      setAsking(false);
    },
    [target],
  );

  async function start() {
    setAsking(false);
    const id = ++runId.current;
    const startedAt = performance.now();
    running.current = true;
    const update = (change: (test: Test) => Partial<Test>) => {
      if (id === runId.current) setTest((prev) => prev && { ...prev, ...change(prev) });
    };
    setTest({ status: "running", startedAt, reply: "" });
    try {
      const result = await run(text.trim(), (event) =>
        update((prev) =>
          event.kind === "request"
            ? { request: { system: event.system, user: event.user } }
            : { reply: prev.reply + event.text },
        ),
      );
      update(() => ({ status: "done", result, totalMs: result.total_ms }));
    } catch (e) {
      update(() => ({ status: "failed", error: plainError(e), totalMs: performance.now() - startedAt }));
    } finally {
      if (id === runId.current) running.current = false;
    }
  }

  function stop() {
    stopRun();
    setTest((prev) => prev && { ...prev, status: "stopped", totalMs: performance.now() - prev.startedAt });
  }

  const isRunning = test?.status === "running";

  return (
    <SettingRow label={t("modelTest.label")} description={t("modelTest.description")} help={{ body: help }} layout="stacked">
      {({ describedBy }) => (
        <div className="flex flex-col items-start gap-2">
          <textarea
            value={text}
            onChange={(e) => setText(e.target.value)}
            rows={2}
            maxLength={2000}
            aria-label={inputLabel}
            aria-describedby={describedBy}
            className="w-full rounded-lg border border-border/50 bg-background px-3.5 py-2.5 text-sm text-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary/20"
          />
          <div className="flex flex-wrap items-center gap-2">
            <Button
              onClick={isRunning ? stop : () => (paid ? setAsking(true) : void start())}
              disabled={!isRunning && (disabled || !text.trim())}
            >
              {isRunning ? <Square className="h-3.5 w-3.5" /> : <MessageSquare className="h-3.5 w-3.5" />}
              {isRunning ? t("modelTest.stop") : t("modelTest.button")}
            </Button>
            {test && <TestTime test={test} />}
          </div>
          {test && <TestOutcome test={test} verdict={verdict} />}
          {paid && (
            <ConfirmDialog
              open={asking}
              title={t("modelTest.paid.title")}
              body={t("modelTest.paid.body", paid)}
              confirmLabel={t("modelTest.paid.send")}
              onConfirm={() => void start()}
              onCancel={() => setAsking(false)}
            />
          )}
        </div>
      )}
    </SettingRow>
  );
}

/** The stopwatch while the test runs, then how long it took. */
function TestTime({ test }: { test: Test }) {
  const t = useT("settings-llm");
  const fmt = useFormat();
  const [now, setNow] = useState(test.startedAt);
  const isRunning = test.status === "running";

  useEffect(() => {
    if (!isRunning) return;
    const timer = window.setInterval(() => setNow(performance.now()), TICK_MS);
    return () => window.clearInterval(timer);
  }, [isRunning, test.startedAt]);

  const seconds = (ms: number, digits: number) =>
    t("classifier.seconds", {
      value: fmt.number(Math.max(0, ms) / 1000, { minimumFractionDigits: digits, maximumFractionDigits: digits }),
    });

  if (isRunning) {
    return (
      <span role="timer" className="flex items-center gap-1 text-xs tabular-nums text-muted-foreground">
        <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden />
        {seconds(now - test.startedAt, 1)}
      </span>
    );
  }
  const total = seconds(test.totalMs ?? 0, 2);
  const first = test.result?.first_token_ms;
  return (
    <span role="status" className="flex items-center gap-1 text-xs tabular-nums text-foreground">
      <Timer className="h-3.5 w-3.5 text-muted-foreground" aria-hidden />
      {test.status === "stopped"
        ? t("modelTest.stoppedAfter", { total })
        : first == null
          ? t("modelTest.total", { total })
          : t("modelTest.firstAndTotal", { first: seconds(first, 2), total })}
    </span>
  );
}

function TestOutcome({ test, verdict }: { test: Test; verdict?: (result: ModelTestResult) => ReactNode }) {
  const t = useT("settings-llm");
  return (
    <div className="flex w-full flex-col gap-2">
      {test.error && (
        <p role="alert" className="break-words text-xs text-destructive">
          {test.error}
        </p>
      )}
      {test.reply && <TextBox label={t("modelTest.answer")} text={test.reply} />}
      {test.status === "done" && !test.reply.trim() && (
        <p role="alert" className="text-xs text-destructive">
          {t("modelTest.noText")}
        </p>
      )}
      {test.result && verdict?.(test.result)}
      {test.request && (
        <details className="text-xs text-muted-foreground">
          <summary className="cursor-pointer select-none hover:text-foreground">{t("modelTest.request")}</summary>
          <div className="mt-2 flex flex-col gap-2">
            <TextBox label={t("modelTest.system")} text={test.request.system} />
            <TextBox label={t("modelTest.user")} text={test.request.user} />
          </div>
        </details>
      )}
    </div>
  );
}

/** A text of the model or for it, as it is. */
function TextBox({ label, text }: { label: string; text: string }) {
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
