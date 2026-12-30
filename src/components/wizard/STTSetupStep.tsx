// Wizard Step 3: speech to text. Leads with "On this PC (recommended)": the Parakeet download, right here.
// Online engines come below, each saying where the audio goes. Nothing is downloaded or sent anywhere
// until the person clicks; skipping this step keeps "needs setup" and the Start button says why.

import { useState, useEffect } from "react";
import { useConfigStore } from "../../stores/configStore";
import { hasApiKey } from "../../lib/ipc";
import type { STTProviderType, MeetingAudioConfig } from "../../lib/types";
import { useT } from "../../i18n";
import { HelpTip } from "../../ui";
import { cn } from "../../lib/utils";
import { Globe, Cloud, CheckCircle, AlertCircle } from "lucide-react";
import { LocalSpeechCard } from "./LocalSpeechCard";
import { radioArrowKeys } from "./radioKeys";
import { enginesIn, sttEngine, type SttEngine } from "../../lib/sttEngines";

export function STTSetupStep() {
  const t = useT("wizard");
  const meetingAudioConfig = useConfigStore((s) => s.meetingAudioConfig);
  const setMeetingAudioConfig = useConfigStore((s) => s.setMeetingAudioConfig);

  const [keyStatus, setKeyStatus] = useState<Record<string, boolean>>({});
  const [keysChecked, setKeysChecked] = useState(false);

  // Which API keys are saved (read from the system credential store; nothing is sent anywhere)
  useEffect(() => {
    let gone = false;
    async function check() {
      const status: Record<string, boolean> = {};
      for (const { id } of enginesIn("cloud")) status[id] = await hasApiKey(id).catch(() => false);
      if (gone) return;
      setKeyStatus(status);
      setKeysChecked(true);
    }
    void check();
    return () => {
      gone = true;
    };
  }, []);

  // A choice is saved when it is made, not when the step opens: opening the step changes nothing.
  const choose = (side: "you" | "them", provider: STTProviderType) => {
    const current = useConfigStore.getState().meetingAudioConfig;
    if (!current) return;
    const party = current[side];
    const updated: MeetingAudioConfig = {
      ...current,
      [side]: { ...party, stt_provider: provider, local_model_id: undefined },
    };
    setMeetingAudioConfig(updated);
  };

  const youSTT = meetingAudioConfig?.you.stt_provider;
  const themSTT = meetingAudioConfig?.them.stt_provider;

  return (
    <div className="flex flex-col items-center">
      <div className="mb-8 text-center">
        <div className="mx-auto mb-4 flex h-14 w-14 items-center justify-center rounded-2xl bg-primary/10 shadow-md shadow-primary/10">
          <Globe className="h-7 w-7 text-primary" aria-hidden="true" />
        </div>
        <h2 className="text-2xl font-bold text-foreground">{t("stt.title")}</h2>
        <p className="mt-2 text-sm leading-relaxed text-muted-foreground">{t("stt.intro")}</p>
      </div>

      <div className="w-full max-w-lg space-y-6">
        <LocalSpeechCard />

        <div>
          <div className="mb-1 flex items-center">
            <h3 className="text-sm font-semibold text-foreground">{t("stt.online.heading")}</h3>
            <HelpTip label={t("stt.online.heading")} body={t("stt.online.headingHelp")} className="ml-0.5" />
          </div>
          <p className="mb-4 text-xs leading-relaxed text-muted-foreground">{t("stt.online.blurb")}</p>

          <ProviderGroup
            id="stt-you"
            side="you"
            sideLabel={t("stt.online.you")}
            badgeClass="bg-primary/10 text-primary"
            selected={youSTT}
            keyStatus={keyStatus}
            checked={keysChecked}
            onSelect={(p) => choose("you", p)}
          />
          <div className="mt-6" />
          <ProviderGroup
            id="stt-them"
            side="them"
            sideLabel={t("stt.online.them")}
            badgeClass="bg-muted text-muted-foreground"
            selected={themSTT}
            keyStatus={keyStatus}
            checked={keysChecked}
            onSelect={(p) => choose("them", p)}
          />
        </div>
      </div>
    </div>
  );
}

function ProviderGroup({
  id,
  side,
  sideLabel,
  badgeClass,
  selected,
  keyStatus,
  checked,
  onSelect,
}: {
  id: string;
  side: "you" | "them";
  sideLabel: string;
  badgeClass: string;
  selected: STTProviderType | undefined;
  keyStatus: Record<string, boolean>;
  checked: boolean;
  onSelect: (p: STTProviderType) => void;
}) {
  const t = useT("wizard");
  const labelId = `${id}-label`;
  const engines = enginesIn("cloud");
  const hasSelection = engines.some((e) => e.id === selected);
  return (
    <div>
      <p id={labelId} className="mb-3 flex items-center gap-2.5 text-sm font-medium text-foreground">
        <span className={cn("rounded-lg px-2 py-1 text-meta font-semibold uppercase tracking-wide", badgeClass)}>{side === "you" ? t("stt.online.youBadge") : t("stt.online.themBadge")}</span>
        {sideLabel}
      </p>
      <div role="radiogroup" aria-labelledby={labelId} onKeyDown={radioArrowKeys} className="grid grid-cols-1 gap-2">
        {engines.map((e, i) => (
          <ProviderRow
            key={e.id}
            engine={e}
            selected={selected === e.id}
            tabStop={selected === e.id || (i === 0 && !hasSelection)}
            hasKey={keyStatus[e.id] ?? false}
            onSelect={() => onSelect(e.id)}
          />
        ))}
      </div>
      <MissingKeyNote provider={selected} keyStatus={keyStatus} checked={checked} />
    </div>
  );
}

/** One plain line when the chosen online engine needs an API key that is not saved yet. */
function MissingKeyNote({ provider, keyStatus, checked }: { provider: STTProviderType | undefined; keyStatus: Record<string, boolean>; checked: boolean }) {
  const t = useT("wizard");
  const engine = sttEngine(provider);
  if (!checked || engine?.group !== "cloud" || keyStatus[engine.id]) return null;
  return (
    <p role="status" className="mt-2 text-xs leading-relaxed text-amber-700 dark:text-warning">
      {t("stt.online.needsKey", { name: engine.label })}
    </p>
  );
}

function ProviderRow({
  engine,
  selected,
  tabStop,
  hasKey,
  onSelect,
}: {
  engine: SttEngine;
  selected: boolean;
  tabStop: boolean;
  hasKey: boolean;
  onSelect: () => void;
}) {
  const t = useT("wizard");
  return (
    <div
      data-help-row=""
      className={cn(
        "flex items-start gap-1 rounded-xl border pr-1 transition-all duration-150",
        selected ? "border-primary bg-primary/5 shadow-sm ring-1 ring-primary/20" : "border-border/40 hover:border-border/60 hover:bg-accent/20",
      )}
    >
      <button
        type="button"
        role="radio"
        aria-checked={selected}
        tabIndex={tabStop ? 0 : -1}
        onClick={onSelect}
        className="ui-focus flex min-w-0 flex-1 items-center gap-3.5 rounded-xl px-4 py-3.5 text-left outline-none"
      >
        <span className={selected ? "text-primary" : "text-muted-foreground"}><Cloud className="h-4 w-4" /></span>
        <span className="min-w-0 flex-1">
          <span className="flex flex-wrap items-center gap-2">
            <span className="text-sm font-medium text-foreground">{engine.label}</span>
            {hasKey ? (
              <CheckCircle role="img" aria-label={t("stt.online.keyOk")} className="h-3 w-3 text-success" />
            ) : (
              <AlertCircle role="img" aria-label={t("stt.online.keyMissing")} className="h-3 w-3 text-amber-700 dark:text-warning" />
            )}
          </span>
          <span className="block text-xs text-muted-foreground">{t(`stt.online.provider.${engine.id}.audio`)}</span>
        </span>
      </button>
      <HelpTip label={engine.label} body={t(`stt.online.provider.${engine.id}.help`)} className="mt-3" />
    </div>
  );
}
