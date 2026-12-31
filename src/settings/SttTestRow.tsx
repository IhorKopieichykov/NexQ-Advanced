// "Test speech": the person talks into the microphone and sees what the chosen speech-to-text
// writes, before a meeting. Either side's engine can be heard, always with the user's microphone.

import { useEffect, useRef, useState } from "react";
import { Mic, Square } from "lucide-react";
import { useT } from "../i18n";
import { meterFill } from "../lib/audioLevels";
import { backendTextNow } from "../lib/backendMessage";
import { deepgramModelLabel } from "../lib/deepgramConfig";
import { freshInstallAudioConfig, FRESH_INSTALL_MODEL } from "../lib/freshInstall";
import { stopSttTest, testStt } from "../lib/ipc";
import { plainError } from "../lib/plainError";
import { sideLanguage, sttLanguageName } from "../lib/sttLanguages";
import { needsModel, sttEngine } from "../lib/sttEngines";
import type { SttSide } from "../lib/sttSetup";
import type { LocalSTTEngineInfo, PartyAudioConfig, SttTestEvent } from "../lib/types";
import { useConfigStore } from "../stores/configStore";
import { useMeetingStore } from "../stores/meetingStore";
import { Button, ConfirmDialog, Segmented, SettingRow } from "../ui";
import { Stopwatch, TextBox } from "./testParts";

/** The backend ends a test after this long (`LIMIT` in stt_test_commands.rs). */
const LIMIT_MINUTES = 2;
/** A microphone this long without a sound gets a hint. */
const SILENCE_MS = 5000;

interface Test {
  phase: "preparing" | "listening" | "reconnecting" | "finishing" | "ended";
  startedAt: number;
  lines: { id: string; text: string }[];
  level: number;
  /** The microphone has given a sound. */
  heard: boolean;
  /** It has listened (it did not fail before). */
  listened: boolean;
  warning?: string;
  error?: string;
  limitReached?: boolean;
}

const NEW_TEST: Omit<Test, "startedAt"> = { phase: "preparing", lines: [], level: 0, heard: false, listened: false };

function withEvent(test: Test, event: SttTestEvent): Test {
  switch (event.kind) {
    case "listening":
    case "reconnecting":
      // After Stop only the last words matter.
      return test.phase === "finishing" ? test : { ...test, phase: event.kind, listened: true };
    case "level":
      return { ...test, level: event.level, heard: test.heard || event.sound };
    case "warning":
      return { ...test, warning: backendTextNow(event.warning) };
    case "line": {
      const { id, text } = event;
      if (!text) return { ...test, lines: test.lines.filter((line) => line.id !== id) };
      const known = test.lines.some((line) => line.id === id);
      const lines = known ? test.lines.map((line) => (line.id === id ? { id, text } : line)) : [...test.lines, { id, text }];
      return { ...test, lines };
    }
  }
}

/** The model a side runs, as the pickers name it. */
function modelName(party: PartyAudioConfig, engines: LocalSTTEngineInfo[], deepgramModel: string): string {
  const engine = sttEngine(party.stt_provider)?.label ?? party.stt_provider;
  if (party.stt_provider === "deepgram") return `${engine} ${deepgramModelLabel(deepgramModel)}`;
  if (!needsModel(party.stt_provider)) return engine;
  const id = party.local_model_id ?? FRESH_INSTALL_MODEL;
  return engines.flatMap((e) => e.models).find((m) => m.id === id)?.name ?? engine;
}

export function SttTestRow({ engines }: { engines: LocalSTTEngineInfo[] }) {
  const t = useT("settings-stt");
  const config = useConfigStore((s) => s.meetingAudioConfig) ?? freshInstallAudioConfig();
  const sharedLanguage = useConfigStore((s) => s.sttLanguage);
  const deepgramModel = useConfigStore((s) => s.deepgramConfig.model);
  const inMeeting = useMeetingStore((s) => s.activeMeeting !== null || s.meetingStarting);

  const describe = (side: SttSide) => {
    const party = config[side];
    return {
      party,
      model: modelName(party, engines, deepgramModel),
      language: sttLanguageName(sideLanguage(party, sharedLanguage)),
    };
  };
  const sides = { you: describe("you"), them: describe("them") };
  const differ = sides.you.model !== sides.them.model || sides.you.language !== sides.them.language;
  const [picked, setPicked] = useState<SttSide>("you");
  const side = differ ? picked : "you";
  const { party, model, language } = sides[side];
  // "You" may listen to an output (a virtual cable): nobody can talk into that one.
  const mic = config.you.is_input_device ? config.you.device_id : "default";
  const micName = mic && mic !== "default" ? mic : t("audio:device.defaultMic");
  const paid = !needsModel(party.stt_provider);

  const [asking, setAsking] = useState(false);
  const [test, setTest] = useState<Test | null>(null);
  // Only the newest run may write.
  const runId = useRef(0);
  /** The run the backend is still busy with; it takes one at a time. */
  const running = useRef<Promise<unknown> | null>(null);

  function stopRun() {
    if (running.current) stopSttTest().catch((e) => console.warn("[SttTestRow] Failed to stop the test:", e));
  }

  // Another side, model, language or microphone: the test and its text are about the old one.
  const target = [side, party.stt_provider, party.local_model_id, model, language, mic].join("|");
  useEffect(
    () => () => {
      runId.current += 1;
      stopRun();
      setTest(null);
      setAsking(false);
    },
    [target],
  );

  async function start() {
    setAsking(false);
    const id = ++runId.current;
    const update = (change: (test: Test) => Test) => {
      if (id === runId.current) setTest((prev) => prev && change(prev));
    };
    setTest({ ...NEW_TEST, startedAt: performance.now() });
    await running.current;
    if (id !== runId.current) return;
    const run = testStt(party, mic, (event) => update((prev) => withEvent(prev, event))).then(
      (result) => update((prev) => ({ ...prev, phase: "ended", limitReached: result.limit_reached })),
      (e) => update((prev) => ({ ...prev, phase: "ended", error: plainError(e) })),
    );
    running.current = run;
    await run;
    if (running.current === run) running.current = null;
  }

  function stop() {
    stopRun();
    setTest((prev) => prev && { ...prev, phase: "finishing" });
  }

  const isRunning = test !== null && test.phase !== "ended";

  return (
    <SettingRow label={t("speechTest.label")} description={t("speechTest.description")} help={{ body: t("speechTest.help") }} layout="stacked">
      <div className="flex flex-col items-start gap-2">
        {differ && (
          <Segmented
            label={t("speechTest.side")}
            value={side}
            onChange={setPicked}
            options={(["you", "them"] as const).map((value) => ({
              value,
              label: t("speechTest.sideModel", { side: t(`setup.side.${value}`), model: sides[value].model }),
            }))}
          />
        )}
        <p className="text-xs text-muted-foreground">{t("speechTest.using", { model, language, microphone: micName })}</p>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            onClick={isRunning ? stop : () => (paid ? setAsking(true) : void start())}
            disabled={isRunning ? test.phase === "finishing" : inMeeting}
          >
            {isRunning ? <Square className="h-3.5 w-3.5" /> : <Mic className="h-3.5 w-3.5" />}
            {isRunning ? t("speechTest.stop") : t("speechTest.button")}
          </Button>
          {isRunning && <Stopwatch startedAt={test.startedAt} />}
          {test && test.phase !== "ended" && (
            <span role="status" className="text-xs text-foreground">
              {t(`speechTest.phase.${test.phase}`)}
            </span>
          )}
          {inMeeting && !isRunning && <span className="text-xs text-muted-foreground">{t("speechTest.inMeeting")}</span>}
        </div>
        {test && <Outcome test={test} />}
        {paid && (
          <ConfirmDialog
            open={asking}
            title={t("speechTest.paid.title")}
            body={t("speechTest.paid.body", { model, count: LIMIT_MINUTES })}
            confirmLabel={t("speechTest.paid.start")}
            onConfirm={() => void start()}
            onCancel={() => setAsking(false)}
          />
        )}
      </div>
    </SettingRow>
  );
}

function Outcome({ test }: { test: Test }) {
  const t = useT("settings-stt");
  const listening = test.phase === "listening" || test.phase === "reconnecting";
  const [quiet, setQuiet] = useState(false);
  useEffect(() => {
    if (!listening || test.heard) return;
    const timer = window.setTimeout(() => setQuiet(true), SILENCE_MS);
    return () => {
      window.clearTimeout(timer);
      setQuiet(false);
    };
  }, [listening, test.heard]);

  const text = test.lines.map((line) => line.text).join("\n");
  const ended = test.phase === "ended" && !test.error && test.listened;
  const silent = !test.heard && !text && (quiet || ended);
  return (
    <div className="flex w-full flex-col gap-2">
      {listening && (
        <div className="flex items-center gap-2 text-xs text-muted-foreground">
          <span>{t("speechTest.level")}</span>
          <div
            role="meter"
            aria-label={t("speechTest.level")}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={Math.round(meterFill(test.level) * 100)}
            className="h-1.5 w-40 overflow-hidden rounded-full bg-muted"
          >
            <div className="h-full rounded-full bg-primary transition-[width] duration-100" style={{ width: `${meterFill(test.level) * 100}%` }} />
          </div>
        </div>
      )}
      {test.error && (
        <p role="alert" className="break-words text-xs text-destructive">
          {test.error}
        </p>
      )}
      {test.warning && (
        <p role="status" className="text-xs text-warning">
          {test.warning}
        </p>
      )}
      {silent && (
        <p role="alert" className="text-xs text-warning">
          {t("speechTest.silent")}
        </p>
      )}
      {text && <TextBox label={t("speechTest.text")} text={text} />}
      {ended && test.heard && !text && (
        <p role="alert" className="text-xs text-destructive">
          {t("speechTest.noWords")}
        </p>
      )}
      {test.limitReached && (
        <p role="status" className="text-xs text-muted-foreground">
          {t("speechTest.limitReached", { count: LIMIT_MINUTES })}
        </p>
      )}
    </div>
  );
}
