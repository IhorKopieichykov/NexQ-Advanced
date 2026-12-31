// Shared service status bar used in both Dashboard and Meeting Overlay footers.
// Shows LLM, You STT, and Them STT with provider + model, lighting up when active.
// During recording: STT chips are interactive (click to swap provider), with mute toggles.

import { useState, useEffect, useLayoutEffect, useRef, useCallback } from "react";
import {
  Brain, Mic, MicOff, Volume2, VolumeX, Zap, Cpu,
  ChevronUp, CheckCircle, Globe, Monitor, HardDrive, Cloud, ArrowUpCircle,
} from "lucide-react";
import { storedProviderConfig, useConfigStore } from "../stores/configStore";
import { currentAnswer, isAnswering, useStreamStore } from "../stores/streamStore";
import { useMeetingStore } from "../stores/meetingStore";
import { useSpeakerStore } from "../stores/speakerStore";
import { useAudioLevel } from "../hooks/useAudioLevel";
import { hasApiKey, listLocalSTTEngines } from "../lib/ipc";
import type { STTProviderType, LLMProviderType, PartyAudioConfig } from "../lib/types";
import { enginesIn, needsModel, STT_GROUPS, sttEngine, sttGroupMenuLabel, type SttEngine, type SttGroupId } from "../lib/sttEngines";
import { FRESH_INSTALL_ENGINE, FRESH_INSTALL_MODEL } from "../lib/freshInstall";
import { showToast } from "../stores/toastStore";
import { useSttSetupIssues } from "../hooks/useSttSetupIssues";
import { modelReady, sttSetupBlockMessage, sttSetupShort, type SttSetupIssue } from "../lib/sttSetup";
import { LLM_LABELS } from "../lib/llmLabels";
import { useUpdaterStore } from "../stores/updaterStore";
import { useAgentStore } from "../stores/agentStore";
import { AgentStatusChip } from "./AgentStatusChip";
import { isOutdated } from "../lib/agentUsage";
import { ProviderLogo } from "./icons/ProviderLogos";
import { StreamLatency } from "./StreamLatency";
import { CLI_AGENTS, cliAgentInfo, cliTierLabel, isCliAgent } from "../lib/cliAgents";
import { openUpdateDialog } from "../hooks/useUpdater";
import { SideLanguagePicker } from "../overlay/SideLanguagePicker";
import { ThemSourcePicker } from "../overlay/ThemSourcePicker";
import { AnchoredBox } from "../ui/Popover";
import { Tooltip } from "../ui/Tooltip";
import { usePickerKeys } from "./usePickerKeys";
import { useElementSize } from "../overlay/useElementSize";
import { useT } from "../i18n";
import { TruncatedText } from "../ui/TruncatedText";

/** Green stays on this computer, blue goes online. */
const groupColor = (id: SttGroupId) => (id === "device" ? "text-emerald-400" : "text-blue-400");

function GroupIcon({ id, className }: { id: SttGroupId; className: string }) {
  const Icon = id === "device" ? Cpu : Cloud;
  return <Icon className={className} />;
}

// ── LLM provider options for quick-swap ──
const LLM_PROVIDER_OPTIONS: {
  value: LLMProviderType;
  label: string;
  IconComponent: React.ComponentType<{ className?: string }>;
  requiresKey: boolean;
  isLocal: boolean;
}[] = [
  { value: "ollama", label: "Ollama", IconComponent: Monitor, requiresKey: false, isLocal: true },
  { value: "lm_studio", label: "LM Studio", IconComponent: Monitor, requiresKey: false, isLocal: true },
  { value: "openai", label: "OpenAI", IconComponent: Cloud, requiresKey: true, isLocal: false },
  { value: "anthropic", label: "Anthropic", IconComponent: Cloud, requiresKey: true, isLocal: false },
  { value: "groq", label: "Groq", IconComponent: Zap, requiresKey: true, isLocal: false },
  { value: "gemini", label: "Gemini", IconComponent: Cloud, requiresKey: true, isLocal: false },
  { value: "openrouter", label: "OpenRouter", IconComponent: Globe, requiresKey: true, isLocal: false },
  { value: "custom", get label() { return LLM_LABELS.custom; }, IconComponent: HardDrive, requiresKey: false, isLocal: false },
];

function formatModel(model: string): string {
  if (!model) return "—";
  const afterSlash = model.split("/").pop() || model;
  return afterSlash.split(":")[0] || afterSlash;
}

function formatSttModel(modelId: string): string {
  if (!modelId) return "";
  return modelId
    .replace(/^sherpa-onnx-nemo-/, "")
    .replace(/^sherpa-onnx-/, "")
    .replace(/^parakeet-/, "")
    .replace(/-\d{4}-\d{2}-\d{2}$/, "")  // Strip date suffix
    .replace(/-int8$/, "")
    .split("-").map(w => w.charAt(0).toUpperCase() + w.slice(1)).join(" ");
}

/** "Deepgram / Flux": the engine with its model, when it has one. */
function engineLabel(stt: { provider: string; model: string }): string {
  return stt.model ? `${stt.provider} / ${stt.model}` : stt.provider;
}

/** The engine of one side with the model it runs here; a cloud engine shows no model. */
function sideEngine(party: PartyAudioConfig | undefined, activeModels: Record<string, string>): { provider: string; model: string } {
  if (!party) return { provider: "—", model: "" };
  const id = party.stt_provider;
  const model = needsModel(id) ? party.local_model_id || activeModels[id] || FRESH_INSTALL_MODEL : "";
  return { provider: sttEngine(id)?.label ?? id, model: formatSttModel(model) };
}

/**
 * Unified service status bar for both Dashboard footer and Meeting overlay footer.
 * Reads directly from Zustand stores so it reacts to settings changes immediately.
 *
 * `compact` — used in the meeting overlay (less padding, tighter spacing)
 *
 * During an active recording, STT chips become interactive:
 * - Click to open an upward dropdown to switch STT provider
 * - Mute toggle button to silence each audio source
 */
export function ServiceStatusBar({ compact = false }: { compact?: boolean }) {
  const t = useT("overlay");
  // Config (reactive)
  const llmProvider = useConfigStore((s) => s.llmProvider);
  const llmModel = useConfigStore((s) => s.llmModel);
  const meetingAudioConfig = useConfigStore((s) => s.meetingAudioConfig);
  const activeModelPerEngine = useConfigStore((s) => s.activeModelPerEngine);
  const setMeetingAudioConfig = useConfigStore((s) => s.setMeetingAudioConfig);

  // Active state
  const isRecording = useMeetingStore((s) => s.isRecording);
  const audioMode = useMeetingStore((s) => s.audioMode);
  // People shown: one joined into another is not counted.
  const speakerCount = useSpeakerStore((s) => s.speakerOrder.filter((id) => !s.speakers[id]?.joined_into).length);
  const isStreaming = useStreamStore(isAnswering);
  const streamProvider = useStreamStore((s) => currentAnswer(s)?.meta?.provider);
  const streamModel = useStreamStore((s) => currentAnswer(s)?.meta?.model);
  const { micLevel, systemLevel } = useAudioLevel();
  const setupIssues = useSttSetupIssues();

  // Mute state (session-only, not persisted)
  const mutedYou = useConfigStore((s) => s.mutedYou);
  const mutedThem = useConfigStore((s) => s.mutedThem);
  const toggleMuteYou = useConfigStore((s) => s.toggleMuteYou);
  const toggleMuteThem = useConfigStore((s) => s.toggleMuteThem);

  // Picker state (LLM or STT)
  const [pickerOpen, setPickerOpen] = useState<"llm" | "you" | "them" | null>(null);
  const activateLLMProvider = useConfigStore((s) => s.activateLLMProvider);

  // ── Derive display values ──
  // While an answer streams, name what serves it (it can be a fallback);
  // otherwise the active provider. The stream store keeps the last stream's
  // provider until the meeting ends, so it must not outlive the stream.
  const shownProvider = streamProvider || llmProvider;
  const shownModel = streamModel || llmModel;
  const llmProviderLabel = LLM_LABELS[shownProvider] || shownProvider;
  const llmModelLabel = formatModel(shownModel);

  const youSttProvider = meetingAudioConfig?.you.stt_provider ?? FRESH_INSTALL_ENGINE;
  const youStt = sideEngine(meetingAudioConfig?.you, activeModelPerEngine);
  const youActive = isRecording && !mutedYou && micLevel > 0.02;

  const themSttProvider = meetingAudioConfig?.them.stt_provider ?? FRESH_INSTALL_ENGINE;
  const themStt = sideEngine(meetingAudioConfig?.them, activeModelPerEngine);
  const themActive = isRecording && !mutedThem && systemLevel > 0.02;

  // ── Provider change handler ──
  // Updates meetingAudioConfig; useAudioConfigSync automatically restarts capture.
  const handleProviderChange = useCallback((party: "you" | "them", provider: STTProviderType) => {
    if (!meetingAudioConfig) return;
    const updates: Partial<PartyAudioConfig> = { stt_provider: provider };
    if (needsModel(provider)) updates.local_model_id = activeModelPerEngine[provider] ?? FRESH_INSTALL_MODEL;
    setMeetingAudioConfig({
      ...meetingAudioConfig,
      [party]: { ...meetingAudioConfig[party], ...updates },
    });
    setPickerOpen(null);
  }, [meetingAudioConfig, activeModelPerEngine, setMeetingAudioConfig]);

  // The meeting footer is one row that can never overlap, whatever the names are. It starts with
  // everything and gives up one thing at a time while the row overflows (measured, not by width):
  // 1 model names, 2 the YOU / THEM words, 3 STT names (icon and dot only), 4 the LLM name is cut
  // with an ellipsis. Every chip keeps its full name in a tooltip.
  const [barRef, bar] = useElementSize<HTMLDivElement>();
  const elRef = useRef<HTMLDivElement | null>(null);
  const setBar = useCallback(
    (el: HTMLDivElement | null) => {
      elRef.current = el;
      barRef(el);
    },
    [barRef],
  );
  const narrow = compact && bar.w > 0 && bar.w < 640;
  const [level, setLevel] = useState(0);
  const sig = [llmProviderLabel, llmModelLabel, youStt.provider, youStt.model, themStt.provider, themStt.model, isRecording, audioMode, bar.w].join("|");
  const lastSig = useRef(sig);
  useLayoutEffect(() => {
    if (!compact) return;
    if (lastSig.current !== sig) {
      lastSig.current = sig;
      if (level !== 0) {
        setLevel(0);
        return;
      }
    }
    const el = elRef.current;
    if (el && level < 4 && el.scrollWidth > el.clientWidth + 1) setLevel(level + 1);
  });
  const hideModel = compact && level >= 1;
  const hideLabel = compact && level >= 2;
  const iconOnly = compact && level >= 3;
  const llmShrinks = compact && level >= 4;

  return (
    <div
      ref={setBar}
      className={`flex items-center ${compact ? "flex-nowrap gap-1 overflow-hidden" : "flex-wrap gap-2.5"} ${narrow ? "px-2 py-2" : compact ? "px-3 py-2" : "px-5 py-2.5"}`}
    >
      {/* LLM — always interactive */}
      <div className={`relative ${compact ? (llmShrinks ? "min-w-0 shrink" : "shrink-0") : ""}`}>
        {isCliAgent(llmProvider) ? (
          <AgentStatusChip
            kind={llmProvider}
            compact={compact}
            pickerOpen={pickerOpen === "llm"}
            onClick={() => setPickerOpen(pickerOpen === "llm" ? null : "llm")}
          />
        ) : (
          <STTChip
            icon={<Brain className="h-3.5 w-3.5" />}
            provider={llmProviderLabel}
            model={llmModelLabel}
            active={isStreaming}
            color="blue"
            label=""
            muted={false}
            interactive={true}
            pickerOpen={pickerOpen === "llm"}
            onClick={() => setPickerOpen(pickerOpen === "llm" ? null : "llm")}
            tooltip={t("statusBar.llmTooltip", { provider: llmProviderLabel, model: llmModelLabel })}
            hideModel={hideModel}
          />
        )}
        {pickerOpen === "llm" && (
          <LLMPickerDropdown
            currentProvider={llmProvider}
            currentModel={llmModel}
            onApply={async (provider, model) => {
              try {
                await activateLLMProvider(provider as LLMProviderType, { model });
              } catch (e) {
                console.warn("[ServiceStatusBar] Failed to switch LLM:", e);
                showToast(t("statusBar.switchFailed", { error: e instanceof Error ? e.message : String(e) }), "error");
              }
              setPickerOpen(null);
            }}
            onClose={() => setPickerOpen(null)}
          />
        )}
      </div>

      {!narrow && <Divider />}

      {audioMode === "in_person" ? (
        /* In-Person mode: single Room STT indicator + speaker count */
        <div className="flex items-center gap-2">
          <div className="relative">
            <STTChip
              icon={<Mic className="h-3.5 w-3.5" />}
              provider={themStt.provider}
              model={themStt.model}
              active={themActive || youActive}
              color="purple"
              label={t("audio:party.room")}
              muted={mutedThem}
              interactive={isRecording}
              pickerOpen={pickerOpen === "them"}
              onClick={() => setPickerOpen(pickerOpen === "them" ? null : "them")}
              tooltip={t("statusBar.roomTooltip", { engine: engineLabel(themStt) })}
              needsSetup={setupIssues.them}
              hideModel={hideModel}
                hideLabel={hideLabel}
                iconOnly={iconOnly}
            />
            {pickerOpen === "them" && (
              <STTPickerDropdown
                currentProvider={themSttProvider}
                onSelect={(p) => handleProviderChange("them", p)}
                onClose={() => setPickerOpen(null)}
              />
            )}
          </div>
          {isRecording && compact && <SideLanguagePicker side="them" />}
          <span className="text-xs text-muted-foreground/60">
            {speakerCount > 0 ? t("statusBar.speakersDetected", { count: speakerCount }) : ""}
          </span>
        </div>
      ) : (
        <>
          {/* Online mode: You STT — interactive during recording */}
          <div className={`flex items-center gap-1 ${compact ? "shrink-0" : ""}`}>
            <div className={`relative ${compact ? "shrink-0" : ""}`}>
              <STTChip
                icon={<Mic className="h-3.5 w-3.5" />}
                provider={youStt.provider}
                model={youStt.model}
                active={youActive}
                color="sky"
                label={t("audio:party.you")}
                muted={mutedYou}
                interactive={isRecording}
                pickerOpen={pickerOpen === "you"}
                onClick={() => setPickerOpen(pickerOpen === "you" ? null : "you")}
                tooltip={t("statusBar.youTooltip", { engine: engineLabel(youStt) })}
                needsSetup={setupIssues.you}
                hideModel={hideModel}
                hideLabel={hideLabel}
                iconOnly={iconOnly}
              />
              {pickerOpen === "you" && (
                <STTPickerDropdown
                  currentProvider={youSttProvider}
                  onSelect={(p) => handleProviderChange("you", p)}
                  onClose={() => setPickerOpen(null)}
                />
              )}
            </div>
            {isRecording && !narrow && (
              <MuteButton type="mic" muted={mutedYou} onToggle={toggleMuteYou} label={t("audio:party.you")} />
            )}
            {isRecording && compact && <SideLanguagePicker side="you" />}
          </div>

          {!narrow && <Divider />}

          {/* Online mode: Them STT — interactive during recording */}
          <div className={`flex items-center gap-1 ${compact ? "shrink-0" : ""}`}>
            <div className={`relative ${compact ? "shrink-0" : ""}`}>
              <STTChip
                icon={<Volume2 className="h-3.5 w-3.5" />}
                provider={themStt.provider}
                model={themStt.model}
                active={themActive}
                color="amber"
                label={t("audio:party.them")}
                muted={mutedThem}
                interactive={isRecording}
                pickerOpen={pickerOpen === "them"}
                onClick={() => setPickerOpen(pickerOpen === "them" ? null : "them")}
                tooltip={t("statusBar.themTooltip", { engine: engineLabel(themStt) })}
                needsSetup={setupIssues.them}
                hideModel={hideModel}
                hideLabel={hideLabel}
                iconOnly={iconOnly}
          />
          {pickerOpen === "them" && (
            <STTPickerDropdown
              currentProvider={themSttProvider}
              onSelect={(p) => handleProviderChange("them", p)}
              onClose={() => setPickerOpen(null)}
            />
          )}
            </div>
            {isRecording && !narrow && (
              <MuteButton type="speaker" muted={mutedThem} onToggle={toggleMuteThem} label={t("audio:party.them")} />
            )}
            {isRecording && compact && <ThemSourcePicker />}
            {isRecording && compact && <SideLanguagePicker side="them" />}
          </div>
        </>
      )}

      {/* Latency: live timer while an answer streams, then the last answer's time */}
      <StreamLatency divider={narrow ? <span /> : <Divider />} />

      {/* Update ready — launcher footer only (the updater runs in the launcher) */}
      {!compact && <UpdatePill />}
    </div>
  );
}

// ── Update Pill ────────────────────────────────────────────────────

export function UpdatePill() {
  const t = useT("overlay");
  const phase = useUpdaterStore((s) => s.phase);
  const version = useUpdaterStore((s) => s.version);

  if (phase !== "ready" || !version) return null;

  return (
    <>
      <Divider />
      <button
        onClick={openUpdateDialog}
        aria-label={t("statusBar.updateAria", { version })}
        className="flex items-center gap-1.5 rounded-full border border-primary/25 bg-primary/10 px-2.5 py-0.5 text-xs font-medium text-primary transition-colors hover:bg-primary/15"
      >
        <ArrowUpCircle className="h-3 w-3" />
        <span>{t("statusBar.updateReady", { version })}</span>
        <span className="text-primary/50">—</span>
        <span className="font-semibold">{t("statusBar.whatsNew")}</span>
      </button>
    </>
  );
}

// ── Color Map ──────────────────────────────────────────────────────

const COLOR_MAP = {
  blue: {
    active: "text-info",
    dot: "bg-info",
    bg: "bg-info/10",
    border: "border-info/20",
    glow: "shadow-info/20",
  },
  sky: {
    active: "text-info",
    dot: "bg-info",
    bg: "bg-info/10",
    border: "border-info/20",
    glow: "shadow-info/20",
  },
  amber: {
    active: "text-warning",
    dot: "bg-warning",
    bg: "bg-warning/10",
    border: "border-warning/20",
    glow: "shadow-warning/20",
  },
  purple: {
    active: "text-purple-400",
    dot: "bg-purple-400",
    bg: "bg-purple-400/10",
    border: "border-purple-400/20",
    glow: "shadow-purple-400/20",
  },
} as const;

// ── STT Chip (interactive during recording) ─────────────────────────

function STTChip({
  icon,
  provider,
  model,
  active,
  color,
  label,
  muted,
  interactive,
  pickerOpen,
  onClick,
  tooltip,
  hideModel = false,
  hideLabel = false,
  iconOnly = false,
  needsSetup,
}: {
  /** The saved engine cannot run: shown as "Needs setup" instead of the model. */
  needsSetup?: SttSetupIssue;
  hideModel?: boolean;
  hideLabel?: boolean;
  iconOnly?: boolean;
  icon: React.ReactNode;
  provider: string;
  model: string;
  active: boolean;
  color: keyof typeof COLOR_MAP;
  label: string;
  muted: boolean;
  interactive: boolean;
  pickerOpen: boolean;
  onClick: () => void;
  tooltip: string;
}) {
  const t = useT("overlay");
  const c = COLOR_MAP[color];
  const setupText = needsSetup
    ? { tooltip, short: sttSetupShort(), reason: needsSetup.short, action: sttSetupBlockMessage() }
    : null;

  const Root = interactive ? "button" : "div";
  const chip = (
    <Root
      {...(interactive ? { type: "button" as const, "aria-haspopup": "dialog" as const, "aria-expanded": pickerOpen } : {})}
      aria-label={setupText ? t("statusBar.needsSetupAria", setupText) : tooltip}
      className={`flex min-w-0 items-center gap-1.5 rounded-full px-2.5 py-1 text-left transition-all duration-200 ui-focus ${hideModel || iconOnly ? "overflow-hidden" : ""} ${
        muted
          ? "bg-destructive/5 border border-destructive/10"
          : active
            ? `${c.bg} border ${c.border} shadow-sm ${c.glow}`
            : "bg-secondary/30 border border-transparent"
      } ${interactive ? "cursor-pointer hover:brightness-110" : ""}`}
      onClick={interactive ? onClick : undefined}
    >
      {/* Status dot */}
      <span className="relative flex h-2 w-2 shrink-0">
        {active && !muted && (
          <span className={`absolute inline-flex h-full w-full animate-pulse rounded-full ${c.dot} opacity-40`} />
        )}
        <span className={`relative inline-flex h-2 w-2 rounded-full transition-colors duration-200 ${
          muted ? "bg-destructive/50" : needsSetup ? "bg-warning" : active ? c.dot : "bg-muted-foreground/30"
        }`} />
      </span>

      {/* Icon */}
      <span className={`shrink-0 transition-colors duration-200 ${
        muted ? "text-destructive/60" : active ? c.active : "text-muted-foreground/60"
      }`}>
        {icon}
      </span>

      {/* Text */}
      <span className={`flex items-center gap-1 min-w-0 ${iconOnly ? "hidden" : ""}`}>
        {label && !hideLabel && (
          <span className={`shrink-0 text-meta font-semibold uppercase tracking-wide transition-colors duration-200 ${
            muted ? "text-destructive/50" : active ? c.active : "text-muted-foreground/60"
          }`}>
            {label}
          </span>
        )}
        <TruncatedText text={provider} className={`text-xs font-medium max-w-[100px] transition-colors duration-200 ${
 muted ?"text-destructive/50 line-through" : active ?"text-foreground/90" :"text-muted-foreground/70"
 }`} />
        {needsSetup && !muted && (
          <TruncatedText text={sttSetupShort()} className="text-meta font-semibold max-w-[90px] text-warning" />
        )}
        {model && !muted && !hideModel && !needsSetup && (
          <TruncatedText text={model} className={`text-meta max-w-[70px] transition-colors duration-200 ${
 active ?"text-foreground/60" :"text-muted-foreground/60"
 }`} />
        )}
      </span>

      {/* Chevron — visible only when interactive */}
      {interactive && !iconOnly && (
        <ChevronUp className={`h-2.5 w-2.5 shrink-0 transition-all duration-200 ${
          pickerOpen ? "text-foreground/60 rotate-0" : "text-muted-foreground/50 rotate-180"
        }`} />
      )}
    </Root>
  );
  return <Tooltip content={setupText ? t("statusBar.needsSetupTip", setupText) : tooltip}>{chip}</Tooltip>;
}

// ── Mute Button ─────────────────────────────────────────────────────

function MuteButton({
  type,
  muted,
  onToggle,
  label,
}: {
  type: "mic" | "speaker";
  muted: boolean;
  onToggle: () => void;
  label: string;
}) {
  const t = useT("overlay");
  const name = muted ? t("statusBar.unmute", { who: label }) : t("statusBar.mute", { who: label });
  return (
    <Tooltip content={name}>
    <button
      onClick={onToggle}
      className={`shrink-0 rounded-full p-1 transition-all duration-150 cursor-pointer ui-focus ${
        muted
          ? "bg-red-500/10 text-red-400 hover:bg-red-500/20"
          : "text-muted-foreground/60 hover:text-foreground/70 hover:bg-accent/40"
      }`}
      aria-label={name}
    >
      {type === "mic"
        ? (muted ? <MicOff className="h-3 w-3" /> : <Mic className="h-3 w-3" />)
        : (muted ? <VolumeX className="h-3 w-3" /> : <Volume2 className="h-3 w-3" />)
      }
    </button>
    </Tooltip>
  );
}

// ── STT Provider Picker Dropdown (opens upward from footer) ─────────

function STTPickerDropdown({
  currentProvider,
  onSelect,
  onClose,
}: {
  currentProvider: STTProviderType;
  onSelect: (provider: STTProviderType) => void;
  onClose: () => void;
}) {
  const t = useT("overlay");
  const ref = useRef<HTMLDivElement>(null);
  usePickerKeys(ref);
  const [available, setAvailable] = useState<SttEngine[]>([]);
  const [loading, setLoading] = useState(true);

  // What can run now is looked up when the dropdown opens: a downloaded model, a saved key.
  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const cloud = enginesIn("cloud");
        const [local, hasKey] = await Promise.all([
          listLocalSTTEngines(),
          Promise.all(cloud.map((e) => hasApiKey(e.id).catch(() => false))),
        ]);
        if (cancelled) return;
        const hasModel = (e: SttEngine) => local.length > 0 && modelReady(local, e.id);
        setAvailable([...enginesIn("device").filter(hasModel), ...cloud.filter((_, i) => hasKey[i])]);
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => { cancelled = true; };
  }, []);

  // Click outside to close
  useEffect(() => {
    function handler(e: MouseEvent) {
      if (ref.current && !ref.current.contains(e.target as Node)) onClose();
    }
    document.addEventListener("mousedown", handler);
    return () => document.removeEventListener("mousedown", handler);
  }, [onClose]);

  // Escape to close
  useEffect(() => {
    function handler(e: KeyboardEvent) {
      if (e.key === "Escape") onClose();
    }
    document.addEventListener("keydown", handler);
    return () => document.removeEventListener("keydown", handler);
  }, [onClose]);

  const groups = STT_GROUPS.map((id) => ({ id, engines: available.filter((e) => e.group === id) })).filter((g) => g.engines.length > 0);

  return (
    <AnchoredBox
      boxRef={ref}
      className="min-w-[200px] rounded-xl border border-border/30 bg-popover shadow-2xl z-50 overflow-hidden"
    >
      {loading ? (
        <div className="px-4 py-3 text-xs text-muted-foreground">{t("statusBar.loadingProviders")}</div>
      ) : (
        <>
          {groups.map((group, i) => (
            <div key={group.id} className={i > 0 ? "border-t border-border/20" : ""}>
              <div className="flex items-center gap-1.5 bg-muted/20 px-3 py-1.5 border-b border-border/20">
                <GroupIcon id={group.id} className={`h-2.5 w-2.5 ${groupColor(group.id)}`} />
                <span className="text-meta font-semibold uppercase tracking-wider text-muted-foreground/70">
                  {sttGroupMenuLabel(group.id)}
                </span>
              </div>
              {group.engines.map((engine) => {
                const selected = currentProvider === engine.id;
                return (
                  <button
                    key={engine.id}
                    onClick={() => onSelect(engine.id)}
                    className={`flex w-full items-center gap-2.5 px-3 py-2 text-xs transition-colors cursor-pointer ${
                      selected ? "bg-primary/10 text-primary" : "text-foreground/80 hover:bg-accent/40"
                    }`}
                  >
                    <GroupIcon id={group.id} className={`h-3.5 w-3.5 shrink-0 ${selected ? "text-primary" : groupColor(group.id)}`} />
                    <span className="flex-1 text-left font-medium">{engine.label}</span>
                    {selected && <CheckCircle className="h-3 w-3 shrink-0 text-primary" />}
                  </button>
                );
              })}
            </div>
          ))}

          {groups.length === 0 && (
            <p className="px-4 py-3 text-meta text-muted-foreground/60">
              {t("statusBar.noProviders")}
            </p>
          )}
        </>
      )}
    </AnchoredBox>
  );
}

// ── LLM Provider + Model Picker (single interaction, opens upward) ───
// Shows verified providers, loads models inline when provider is picked.
// User selects provider → models load → user picks model → dropdown closes.

const EMBEDDING_PATTERNS = [
  "embed", "all-minilm", "nomic-embed", "bge-",
  "text-embedding", "snowflake-arctic", "jina-embedding",
];

function LLMPickerDropdown({
  currentProvider,
  currentModel,
  onApply,
  onClose,
}: {
  currentProvider: string;
  currentModel: string;
  onApply: (provider: string, model: string) => void;
  onClose: () => void;
}) {
  const t = useT("overlay");
  const ref = useRef<HTMLDivElement>(null);
  usePickerKeys(ref);
  const verifiedProviders = useConfigStore((s) => s.verifiedCloudProviders);
  const cliAgentConfigs = useConfigStore((s) => s.cliAgentConfigs);
  const cliAgentModels = useConfigStore((s) => s.cliAgentModels);
  const agentStatuses = useAgentStore((s) => s.statuses);
  const refreshAgentStatus = useAgentStore((s) => s.refreshStatus);
  const customBaseUrl = useConfigStore((s) => s.customLlmBaseUrl);
  const lastModelByProvider = useConfigStore((s) => s.lastModelByProvider);
  // A local server that started after the app answers when the picker opens (never switches anything).
  const [reachable, setReachable] = useState<string[]>([]);
  // The model the custom endpoint is set up with: the active one, else the last one used with it.
  const customModel = currentProvider === "custom" ? currentModel : lastModelByProvider["custom"] ?? "";

  // Look again every time the picker opens: a subscription login or a local server that became
  // ready while the app ran shows up now, not after a restart. These are cheap local checks
  // (no model call).
  useEffect(() => {
    // A subscription status younger than a minute is reused (it was just looked at).
    const checkedAt = useAgentStore.getState().checkedAt;
    for (const { id } of CLI_AGENTS) {
      const at = checkedAt[id];
      if (at == null || Date.now() - at > 60_000) void refreshAgentStatus(id);
    }
    let cancelled = false;
    (async () => {
      const { listModels } = await import("../lib/ipc");
      for (const o of LLM_PROVIDER_OPTIONS) {
        if (!o.isLocal || o.value === "custom") continue;
        try {
          await Promise.race([
            listModels(JSON.stringify({ provider_type: o.value })),
            new Promise((_, no) => setTimeout(() => no(new Error("timeout")), 2500)),
          ]);
          if (!cancelled) setReachable((r) => (r.includes(o.value) ? r : [...r, o.value]));
        } catch {
          /* not running */
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [refreshAgentStatus]);
  const availableAgents = CLI_AGENTS.filter(
    (a) => currentProvider === a.id || (!!agentStatuses[a.id]?.auth?.logged_in && !isOutdated(agentStatuses[a.id])),
  );

  // Internal state: pending provider (may differ from active while browsing)
  const [pendingProvider, setPendingProvider] = useState(currentProvider);
  const [models, setModels] = useState<{ id: string; name: string }[]>([]);
  const [modelsLoading, setModelsLoading] = useState(false);

  // Load models when pending provider changes (a CLI agent has none to pick:
  // Fast / Deep come from its settings)
  useEffect(() => {
    let cancelled = false;
    setModels([]);
    if (isCliAgent(pendingProvider)) {
      setModelsLoading(false);
      return;
    }
    setModelsLoading(true);
    (async () => {
      try {
        const { listModels } = await import("../lib/ipc");
        const modelList = await listModels(await storedProviderConfig(pendingProvider as LLMProviderType));
        if (cancelled) return;
        const chatModels = modelList.filter(
          (m: { id: string }) => !EMBEDDING_PATTERNS.some((p) => m.id.toLowerCase().includes(p))
        );
        const list = chatModels.map((m: { id: string; name?: string }) => ({ id: m.id, name: m.name || m.id }));
        // The endpoint's own model stays offered even when it does not list models.
        if (pendingProvider === "custom" && customModel && !list.some((m) => m.id === customModel)) {
          list.unshift({ id: customModel, name: customModel });
        }
        setModels(list);
      } catch {
        if (!cancelled) setModels(pendingProvider === "custom" && customModel ? [{ id: customModel, name: customModel }] : []);
      } finally {
        if (!cancelled) setModelsLoading(false);
      }
    })();
    return () => { cancelled = true; };
  }, [pendingProvider]);

  // Click outside / Escape to close
  useEffect(() => {
    function handler(e: MouseEvent) {
      if (ref.current && !ref.current.contains(e.target as Node)) onClose();
    }
    document.addEventListener("mousedown", handler);
    return () => document.removeEventListener("mousedown", handler);
  }, [onClose]);

  useEffect(() => {
    function handler(e: KeyboardEvent) { if (e.key === "Escape") onClose(); }
    document.addEventListener("keydown", handler);
    return () => document.removeEventListener("keydown", handler);
  }, [onClose]);

  // Only show verified/ready providers
  // A configured provider stays in the list (the custom endpoint once it has a URL); a local one
  // that answered just now shows up even if it was never verified in Settings.
  const available = LLM_PROVIDER_OPTIONS.filter((o) => {
    if (o.value === "custom") return !!customBaseUrl;
    return verifiedProviders.includes(o.value) || reachable.includes(o.value);
  });
  // Fallback: always include the current active provider
  if (!available.some((o) => o.value === currentProvider)) {
    const opt = LLM_PROVIDER_OPTIONS.find((o) => o.value === currentProvider);
    if (opt) available.unshift(opt);
  }

  const hostOf = (url: string) => {
    try {
      return new URL(url).host;
    } catch {
      return "";
    }
  };
  const statusOf = (v: string): string =>
    currentProvider === v
      ? t("statusBar.active")
      : v === "custom"
        ? hostOf(customBaseUrl)
        : !verifiedProviders.includes(v) && reachable.includes(v)
          ? t("statusBar.running")
          : "";

  const localOpts = available.filter((o) => o.isLocal);
  const cloudOpts = available.filter((o) => !o.isLocal);

  return (
    <AnchoredBox
      boxRef={ref}
      className="min-w-[240px] rounded-xl border border-border/30 bg-popover shadow-2xl z-50 overflow-hidden"
    >
      {/* ── Provider section ── */}
      {localOpts.length > 0 && (
        <div>
          <div className="flex items-center gap-1.5 bg-muted/20 px-3 py-1.5 border-b border-border/20">
            <HardDrive className="h-2.5 w-2.5 text-emerald-400" />
            <span className="text-meta font-semibold uppercase tracking-wider text-muted-foreground/70">{t("statusBar.local")}</span>
          </div>
          {localOpts.map((opt) => {
            const Icon = opt.IconComponent;
            const isPending = pendingProvider === opt.value;
            const isActive = currentProvider === opt.value;
            return (
              <button
                key={opt.value}
                onClick={() => setPendingProvider(opt.value)}
                className={`flex w-full items-center gap-2.5 px-3 py-2 text-xs transition-colors cursor-pointer ${
                  isPending ? "bg-primary/10 text-primary" : "text-foreground/80 hover:bg-accent/40"
                }`}
              >
                <Icon className={`h-3.5 w-3.5 shrink-0 ${isPending ? "text-primary" : "text-emerald-400"}`} />
                <span className="flex-1 text-left font-medium">{opt.label}</span>
                {statusOf(opt.value) && <span className={`text-meta ${isActive ? "text-primary/80" : "text-muted-foreground/70"}`}>{statusOf(opt.value)}</span>}
              </button>
            );
          })}
        </div>
      )}

      {cloudOpts.length > 0 && (
        <div className={localOpts.length > 0 ? "border-t border-border/20" : ""}>
          <div className="flex items-center gap-1.5 bg-muted/20 px-3 py-1.5 border-b border-border/20">
            <Cloud className="h-2.5 w-2.5 text-blue-400" />
            <span className="text-meta font-semibold uppercase tracking-wider text-muted-foreground/70">{t("statusBar.cloud")}</span>
          </div>
          {cloudOpts.map((opt) => {
            const Icon = opt.IconComponent;
            const isPending = pendingProvider === opt.value;
            const isActive = currentProvider === opt.value;
            return (
              <button
                key={opt.value}
                onClick={() => setPendingProvider(opt.value)}
                className={`flex w-full items-center gap-2.5 px-3 py-2 text-xs transition-colors cursor-pointer ${
                  isPending ? "bg-primary/10 text-primary" : "text-foreground/80 hover:bg-accent/40"
                }`}
              >
                <Icon className={`h-3.5 w-3.5 shrink-0 ${isPending ? "text-primary" : "text-blue-400"}`} />
                <span className="flex-1 text-left font-medium">{opt.label}</span>
                {statusOf(opt.value) && <span className={`text-meta ${isActive ? "text-primary/80" : "text-muted-foreground/70"}`}>{statusOf(opt.value)}</span>}
              </button>
            );
          })}
        </div>
      )}

      {availableAgents.length > 0 && (
        <div className={available.length > 0 ? "border-t border-border/20" : ""}>
          <div className="flex items-center gap-1.5 bg-muted/20 px-3 py-1.5 border-b border-border/20">
            <Cpu className="h-2.5 w-2.5 text-muted-foreground" />
            <span className="text-meta font-semibold uppercase tracking-wider text-muted-foreground/70">{t("statusBar.subscription")}</span>
          </div>
          {availableAgents.map((agent) => (
            <button
              key={agent.id}
              onClick={() => setPendingProvider(agent.id)}
              className={`flex w-full items-center gap-2.5 px-3 py-2 text-xs transition-colors cursor-pointer ${
                pendingProvider === agent.id ? "bg-primary/10 text-primary" : "text-foreground/80 hover:bg-accent/40"
              }`}
            >
              <ProviderLogo id={agent.logo} className="h-3.5 w-3.5 shrink-0" />
              <span className="flex-1 text-left font-medium">{agent.name}</span>
              {currentProvider === agent.id && <span className="text-meta text-primary/80">{t("statusBar.active")}</span>}
            </button>
          ))}
        </div>
      )}

      {available.length === 0 && availableAgents.length === 0 && (
        <div className="px-4 py-3 text-meta text-muted-foreground/60">
          {t("statusBar.noVerified")}
        </div>
      )}

      {/* ── CLI agent: no model list, Fast / Deep come from its settings ── */}
      {isCliAgent(pendingProvider) ? (
        <div className="border-t border-border/20">
          <button
            onClick={() => onApply(pendingProvider, cliAgentConfigs[pendingProvider].fast_model)}
            className={`flex w-full items-center gap-2.5 px-3 py-2 text-xs transition-colors cursor-pointer ${
              currentProvider === pendingProvider ? "bg-primary/10 text-primary" : "text-foreground/80 hover:bg-accent/40"
            }`}
          >
            <span className="flex-1 text-left">
              <span className="block font-medium">
                {t(currentProvider === pendingProvider ? "statusBar.using" : "statusBar.use", { name: cliAgentInfo(pendingProvider).name })}
              </span>
              <span className="block text-meta text-muted-foreground">
                {t("statusBar.tiers", {
                  fast: cliTierLabel(
                    pendingProvider,
                    cliAgentConfigs[pendingProvider].fast_model,
                    cliAgentConfigs[pendingProvider].fast_effort,
                    cliAgentModels[pendingProvider],
                  ),
                  deep: cliTierLabel(
                    pendingProvider,
                    cliAgentConfigs[pendingProvider].deep_model,
                    cliAgentConfigs[pendingProvider].deep_effort,
                    cliAgentModels[pendingProvider],
                  ),
                })}
              </span>
            </span>
            {currentProvider === pendingProvider && <CheckCircle className="h-3 w-3 shrink-0 text-primary" />}
          </button>
        </div>
      ) : (
        /* ── Model section (for pending provider) ── */
        <div className="border-t border-border/20">
          <div className="flex items-center gap-1.5 bg-muted/20 px-3 py-1.5 border-b border-border/20">
            <Brain className="h-2.5 w-2.5 text-violet-400" />
            <span className="text-meta font-semibold uppercase tracking-wider text-muted-foreground/70">
              {t("statusBar.modelHeading", { provider: LLM_LABELS[pendingProvider] || pendingProvider })}
            </span>
            {modelsLoading && (
              <span className="text-meta text-muted-foreground/60 animate-pulse ml-auto">{t("statusBar.loadingModels")}</span>
            )}
          </div>
          {models.length > 0 ? (
            <div className="max-h-[160px] overflow-y-auto">
              {models.map((m) => {
                const isCurrentModel = currentProvider === pendingProvider && currentModel === m.id;
                return (
                  <button
                    key={m.id}
                    onClick={() => onApply(pendingProvider, m.id)}
                    className={`flex w-full items-center gap-2.5 px-3 py-1.5 text-xs transition-colors cursor-pointer ${
                      isCurrentModel ? "bg-primary/10 text-primary" : "text-foreground/80 hover:bg-accent/40"
                    }`}
                  >
                    <TruncatedText text={formatModel(m.id)} className="flex-1 text-left font-medium" />
                    {isCurrentModel && <CheckCircle className="h-3 w-3 shrink-0 text-primary" />}
                  </button>
                );
              })}
            </div>
          ) : !modelsLoading ? (
            <div className="px-3 py-2 text-meta text-muted-foreground/60">
              {t("statusBar.noModels")}
            </div>
          ) : null}
        </div>
      )}
    </AnchoredBox>
  );
}

// ── Divider ─────────────────────────────────────────────────────────

function Divider() {
  return <div className="h-4 w-px shrink-0 bg-border/20" />;
}
