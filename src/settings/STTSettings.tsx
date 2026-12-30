// STT Settings — provider selector with inline model management per provider.
// Badges: always-ready=green, no model/key=red, downloaded-not-active=amber,
//         cloud-key-stored=amber, cloud-tested=green.
// Every control is a SettingRow (or has a Tooltip) so it has hover help; text is in "settings-stt".

import { useState, useEffect, useCallback, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import { useConfigStore } from "../stores/configStore";
import { useMeetingStore } from "../stores/meetingStore";
import { skipYouStt } from "../lib/audioMode";
import {
  AUTO_STT_LANGUAGE,
  sttLanguageName,
  sttLanguageOptions,
  autoDetectProblem,
  cartesiaSupportsLanguage,
  isDeepgramNova3,
  sideLanguage,
  sideLanguageHint,
} from "../lib/sttLanguages";
import {
  setSTTProvider,
  testSTTConnection,
  listLocalSTTEngines,
  deleteApiKey,
} from "../lib/ipc";
import { storeApiKey, getApiKey, hasApiKey } from "../lib/ipc";
import type { STTProviderType, LocalSTTEngineInfo } from "../lib/types";
import { enginesIn, needsModel, STT_GROUPS, sttEngine, type SttEngine } from "../lib/sttEngines";
import { useSttSetupIssues } from "../hooks/useSttSetupIssues";
import {
  CheckCircle,
  XCircle,
  Loader2,
  Eye,
  EyeOff,
  Cloud,
  Wifi,
  HardDrive,
  Trash2,
  Cpu,
  AlertTriangle,
} from "lucide-react";
import { useT } from "../i18n";
import { useSecretStore } from "../lib/secretStore";
import { Button, IconButton, Select, SettingRow, Tooltip } from "../ui";
import { LocalModelManager } from "./LocalModelManager";
import { SettingsSection } from "./SettingsSection";
import { DeepgramAdvancedSettings } from "./SttDeepgramCard";
import { VoiceNoteEngineSetting } from "./VoiceNoteEngineSetting";
import { PauseThresholdSetting } from "./PauseThresholdSetting";

// The presets are tested through this module (and read by the Deepgram card).
export { DEEPGRAM_PRESETS, configMatchesPreset } from "./SttDeepgramCard";

// ── Provider definitions ──
// Names are product names, so they are not translated; descriptions and help are in the catalog.

type ConnectionStatus = "idle" | "testing" | "success" | "error";
type BadgeVariant = "ready" | "warning" | "error";
interface BadgeState { text: string; variant: BadgeVariant }

export function STTSettings() {
  const t = useT("settings-stt");
  const secretStore = useSecretStore();
  const sttProvider = useConfigStore((s) => s.sttProvider);
  const setConfigSTTProvider = useConfigStore((s) => s.setSTTProvider);
  const meetingAudioConfig = useConfigStore((s) => s.meetingAudioConfig);
  const setMeetingAudioConfig = useConfigStore((s) => s.setMeetingAudioConfig);
  const setupIssues = useSttSetupIssues();
  const sttLanguage = useConfigStore((s) => s.sttLanguage);
  const setSTTLanguage = useConfigStore((s) => s.setSTTLanguage);
  const deepgramModel = useConfigStore((s) => s.deepgramConfig.model);
  // Persisted: providers whose key has been saved + tested successfully
  const verifiedCloudProviders = useConfigStore((s) => s.verifiedCloudProviders);
  const setVerifiedCloudProviders = useConfigStore((s) => s.setVerifiedCloudProviders);

  // Starts on the provider "You" actually uses (Audio & Devices can change it).
  const youProvider = meetingAudioConfig?.you.stt_provider;
  const [selectedProvider, setSelectedProvider] =
    useState<STTProviderType>(youProvider ?? sttProvider);
  const selectedProviderRef = useRef(selectedProvider);
  useEffect(() => {
    if (youProvider && youProvider !== selectedProviderRef.current) {
      selectedProviderRef.current = youProvider;
      setSelectedProvider(youProvider);
    }
  }, [youProvider]);
  const [apiKey, setApiKey] = useState("");
  const [showApiKey, setShowApiKey] = useState(false);
  const [hasStoredKey, setHasStoredKey] = useState(false);
  const [credentialStateProvider, setCredentialStateProvider] =
    useState<STTProviderType | null>(null);
  const [credentialStateLoading, setCredentialStateLoading] = useState(false);
  // keyDirty: user has typed a new key that differs from stored — show Save & Test
  const [keyDirty, setKeyDirty] = useState(false);
  const keyDirtyRef = useRef(false);
  keyDirtyRef.current = keyDirty;
  const [connectionStatus, setConnectionStatus] =
    useState<ConnectionStatus>("idle");
  const [statusMessage, setStatusMessage] = useState("");

  const [localEngines, setLocalEngines] = useState<LocalSTTEngineInfo[]>([]);
  const activeParakeetModel = useConfigStore((s) =>
    s.activeModelPerEngine.parakeet_tdt ?? "parakeet-tdt-0.6b-v3-int8"
  );

  // The "You" side as meetings will run it; before the audio setup exists, the picker's choice.
  const youSide = meetingAudioConfig
    ? { provider: meetingAudioConfig.you.stt_provider, localModel: meetingAudioConfig.you.local_model_id }
    : { provider: selectedProvider, localModel: undefined };
  const autoModels = { deepgram: deepgramModel, parakeet: activeParakeetModel };
  const autoDetectionSelected = sttLanguage === AUTO_STT_LANGUAGE;
  const inPerson = useMeetingStore((s) => skipYouStt(s.audioMode));
  // This page picks the "You" provider; the "Them" side is set in Audio & Devices.
  // A side with a language of its own is judged by that one, not the shared one.
  const youAuto = sideLanguage(meetingAudioConfig?.you, sttLanguage) === AUTO_STT_LANGUAGE;
  const themAuto = sideLanguage(meetingAudioConfig?.them, sttLanguage) === AUTO_STT_LANGUAGE;
  // Whatever sets a side to Auto-detect (the shared language or its own) can run into it.
  const autoProblems = [
    inPerson || !youAuto ? null : autoDetectProblem(youSide, autoModels, t("setup.side.you")),
    meetingAudioConfig && themAuto
      ? autoDetectProblem(
          { provider: meetingAudioConfig.them.stt_provider, localModel: meetingAudioConfig.them.local_model_id },
          autoModels,
          inPerson ? t("language.roomSet") : t("language.themSet"),
        )
      : null,
  ].filter((p): p is string => p !== null);
  const showAutoDetectionWarning = autoProblems.length > 0;

  // The hints below follow the language "You" is transcribed in: its own, else the shared one.
  const youLanguage = sideLanguage(meetingAudioConfig?.you, sttLanguage);
  const languageHint = sideLanguageHint(
    {
      provider: selectedProvider,
      localModel: meetingAudioConfig?.you.stt_provider === selectedProvider ? meetingAudioConfig.you.local_model_id : undefined,
    },
    youLanguage,
    autoModels,
  );
  // Sides with a language of their own, which this shared setting doesn't decide.
  const ownLanguageNotes = (
    [
      meetingAudioConfig?.you.language && !inPerson ? { name: t("setup.side.you"), language: meetingAudioConfig.you.language } : null,
      meetingAudioConfig?.them.language
        ? { name: inPerson ? t("setup.side.room") : t("setup.side.them"), language: meetingAudioConfig.them.language }
        : null,
    ].filter((note) => note !== null)
  ).map((note) => t("language.ownNote", { side: note.name, language: sttLanguageName(note.language) }));

  const engine = sttEngine(selectedProvider);
  const needsKey = engine?.group === "cloud";
  const credentialStateReady = credentialStateProvider === selectedProvider;
  const shownApiKey = credentialStateReady ? apiKey : "";
  const shownHasStoredKey = credentialStateReady && hasStoredKey;
  const shownKeyDirty = credentialStateReady && keyDirty;
  const shownConnectionStatus = credentialStateReady ? connectionStatus : "idle";
  const credentialsAreLoading =
    needsKey && (!credentialStateReady || credentialStateLoading);
  // ── Load readiness state ──

  const loadLocalEngines = useCallback(async () => {
    try {
      const data = await listLocalSTTEngines();
      setLocalEngines(data);
    } catch { /* ignore */ }
  }, []);

  useEffect(() => {
    loadLocalEngines();
  }, [loadLocalEngines]);

  // Refresh engine readiness whenever any model download completes
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    listen<{ status: string }>("model_download_progress", (event) => {
      if (event.payload.status === "complete") {
        loadLocalEngines();
      }
    }).then((fn) => { unlisten = fn; });
    return () => { unlisten?.(); };
  }, [loadLocalEngines]);

  // ── Badge & readiness logic ──

  const downloadedModels = (engines: LocalSTTEngineInfo[], id: string) =>
    engines.find((e) => e.engine === id)?.models.filter((m) => m.is_downloaded) ?? [];

  function getBadgeState({ id }: SttEngine): BadgeState {
    if (needsModel(id)) {
      return downloadedModels(localEngines, id).length > 0
        ? { text: t("provider.badge.ready"), variant: "ready" }
        : { text: t("provider.badge.noModel"), variant: "error" };
    }
    // Verified = key was saved+tested successfully (persisted across page navigations)
    return verifiedCloudProviders.includes(id)
      ? { text: t("provider.badge.ready"), variant: "ready" }
      : { text: t("provider.badge.noKey"), variant: "error" };
  }

  // ── Key loading (load stored key display when switching providers) ──

  useEffect(() => {
    let cancelled = false;
    const loadKeyForProvider = async () => {
      setCredentialStateProvider(selectedProvider);
      setCredentialStateLoading(needsKey);
      setApiKey("");
      setKeyDirty(false);
      setShowApiKey(false);
      setHasStoredKey(false);
      setConnectionStatus("idle");
      setStatusMessage("");
      if (!needsKey) return;

      try {
        const keyExists = await hasApiKey(selectedProvider);
        if (cancelled) return;
        setHasStoredKey(keyExists);
        if (keyExists) {
          const stored = await getApiKey(selectedProvider);
          if (cancelled) return;
          if (stored) setApiKey(stored);
        }
      } catch (e) {
        if (!cancelled) console.warn("Failed to load STT API key:", e);
      }
      if (!cancelled) setCredentialStateLoading(false);
    };
    void loadKeyForProvider();
    return () => {
      cancelled = true;
    };
  }, [selectedProvider, needsKey]);

  // ── Handlers ──

  const handleProviderChange = useCallback(
    async (provider: STTProviderType) => {
      if (provider === selectedProviderRef.current) return;
      selectedProviderRef.current = provider;
      setSelectedProvider(provider);
      setCredentialStateProvider(provider);
      setCredentialStateLoading(!needsModel(provider));
      setApiKey("");
      setShowApiKey(false);
      setHasStoredKey(false);
      setKeyDirty(false);
      setConnectionStatus("idle");
      setStatusMessage("");
      try {
        await setSTTProvider(provider);
        setConfigSTTProvider(provider);
        // Sync meetingAudioConfig so useAudioConfigSync hot-swaps the live capture.
        if (meetingAudioConfig && meetingAudioConfig.you.stt_provider !== provider) {
          const model = useConfigStore.getState().activeModelPerEngine[provider];
          setMeetingAudioConfig({
            ...meetingAudioConfig,
            you: { ...meetingAudioConfig.you, stt_provider: provider, local_model_id: model },
          });
        }
      } catch (e) {
        console.error("Failed to set STT provider:", e);
      }
    },
    [setConfigSTTProvider, meetingAudioConfig, setMeetingAudioConfig]
  );

  const updateVerifiedProvider = useCallback((provider: STTProviderType, verified: boolean) => {
    const current = useConfigStore.getState().verifiedCloudProviders;
    const updated = verified
      ? Array.from(new Set([...current, provider]))
      : current.filter((value) => value !== provider);
    setVerifiedCloudProviders(updated);
  }, [setVerifiedCloudProviders]);

  /** Save & Test: test key first, only persist on success. */
  const handleSaveAndTest = useCallback(async () => {
    if (!apiKey.trim() || !needsKey) return;

    const provider = selectedProvider;
    const isStillSelected = () => selectedProviderRef.current === provider;
    setConnectionStatus("testing");
    setStatusMessage(t("apiKey.status.testing"));

    try {
      // Temporarily store so the backend can read it during test
      await storeApiKey(provider, apiKey.trim());

      const success = await testSTTConnection(provider);
      if (success) {
        updateVerifiedProvider(provider, true);
        if (isStillSelected()) {
          setHasStoredKey(true);
          setKeyDirty(false);
          setConnectionStatus("success");
          setStatusMessage(t("apiKey.messages.success"));
        }
      } else {
        // Remove the key we temporarily stored — test failed
        await deleteApiKey(provider).catch(() => {});
        updateVerifiedProvider(provider, false);
        if (isStillSelected()) {
          setHasStoredKey(false);
          setConnectionStatus("error");
          setStatusMessage(t("apiKey.messages.keyNotSaved"));
        }
      }
    } catch (e) {
      await deleteApiKey(provider).catch(() => {});
      updateVerifiedProvider(provider, false);
      if (isStillSelected()) {
        setHasStoredKey(false);
        setConnectionStatus("error");
        setStatusMessage(t("apiKey.messages.testFailed", { error: String(e) }));
      }
    }
  }, [apiKey, selectedProvider, needsKey, updateVerifiedProvider, t]);

  const handleClearApiKey = useCallback(async () => {
    const provider = selectedProvider;
    try { await deleteApiKey(provider); } catch { /* ok */ }
    updateVerifiedProvider(provider, false);
    if (selectedProviderRef.current === provider) {
      setApiKey("");
      setHasStoredKey(false);
      setKeyDirty(false);
      setConnectionStatus("idle");
      setStatusMessage("");
    }
  }, [selectedProvider, updateVerifiedProvider]);

  /** Test Connection — only for local/always-ready providers; cloud uses handleSaveAndTest. */
  const handleTestConnection = useCallback(async () => {
    setConnectionStatus("testing");
    setStatusMessage(t("connection.testing"));

    try {
      if (needsModel(selectedProvider)) {
        const engines = await listLocalSTTEngines();
        setLocalEngines(engines);
        const downloaded = downloadedModels(engines, selectedProvider);
        if (downloaded.length === 0) {
          setConnectionStatus("error");
          setStatusMessage(t("connection.noModel"));
          return;
        }
        setConnectionStatus("success");
        setStatusMessage(t("connection.readyModels", { count: downloaded.length }));
        return;
      }

      const success = await testSTTConnection(selectedProvider);
      setConnectionStatus(success ? "success" : "error");
      setStatusMessage(success ? t("connection.ready") : t("connection.failed"));
    } catch (e) {
      setConnectionStatus("error");
      setStatusMessage(t("apiKey.messages.testFailed", { error: String(e) }));
    }
  }, [selectedProvider, t]);

  const showSaveTest = shownKeyDirty || (!shownHasStoredKey && shownApiKey.trim() !== "");

  return (
    <div className="space-y-6">
      {/* A side whose saved engine cannot run is kept as chosen: it needs a model or another choice */}
      {(setupIssues.you || setupIssues.them) && meetingAudioConfig && (
        <div role="alert" className="flex items-start gap-2 rounded-lg border border-amber-500/30 bg-amber-500/5 px-3 py-2.5">
          <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-amber-500" aria-hidden />
          <div className="text-xs leading-relaxed text-amber-200/80">
            <p>
              <span className="font-semibold text-amber-400">{t("setup.title")}</span> {t("setup.body")}
            </p>
            <ul className="mt-1 list-disc pl-4">
              {(["you", "them"] as const).map((side) => {
                const issue = setupIssues[side];
                if (!issue) return null;
                return (
                  <li key={side}>
                    {t("setup.item", {
                      side: t(`setup.side.${side}`),
                      provider: sttEngine(meetingAudioConfig[side].stt_provider)?.label,
                      issue: t("setup.reason.model"),
                    })}
                  </li>
                );
              })}
            </ul>
          </div>
        </div>
      )}

      {/* Provider selection, grouped by where the audio goes */}
      <SettingsSection title={t("provider.title")} description={t("provider.description")}>
        {STT_GROUPS.map((group) => (
          <SettingRow
            key={group}
            layout="stacked"
            label={t(`provider.groups.${group}.label`)}
            description={t(`provider.groups.${group}.note`)}
            help={{ term: "onPcVsOnline", title: t(`provider.groups.${group}.label`), body: t(`provider.groups.${group}.help`) }}
          >
            <div className="grid grid-cols-2 gap-2">
              {enginesIn(group).map((e) => (
                <ProviderCard
                  key={e.id}
                  engine={e}
                  description={t(`provider.${e.id}.description`)}
                  help={t(`provider.${e.id}.help`)}
                  isSelected={selectedProvider === e.id}
                  badge={getBadgeState(e)}
                  onClick={() => handleProviderChange(e.id)}
                />
              ))}
            </div>
          </SettingRow>
        ))}
      </SettingsSection>

      {/* Inline Model Panel — shown when the selected provider needs models */}
      {engine && needsModel(engine.id) && (
        <SettingsSection
          title={t("models.title", { provider: engine.label })}
          description={t("models.description")}
          action={<HardDrive className="h-4 w-4 text-primary/80" aria-hidden />}
        >
          <LocalModelManager engineFilter={engine.id} />
        </SettingsSection>
      )}

      {/* API Key — cloud providers only. Save & Test flow: test first, persist only on success. */}
      {engine && needsKey && (
        <SettingsSection>
          <SettingRow
            layout="stacked"
            label={t("apiKey.label")}
            help={{ body: t("apiKey.help", secretStore), defaultValue: t("apiKey.default") }}
          >
            {({ controlId }) => (
              <div>
                <div className="flex gap-2">
                  <div className="relative flex-1">
                    <input
                      id={controlId}
                      type={showApiKey ? "text" : "password"}
                      disabled={credentialsAreLoading}
                      value={shownApiKey}
                      onChange={(e) => {
                        setApiKey(e.target.value);
                        setKeyDirty(true);
                        setConnectionStatus("idle");
                        setStatusMessage("");
                      }}
                      placeholder={
                        credentialsAreLoading
                          ? t("apiKey.placeholder.loading")
                          : shownHasStoredKey && !shownKeyDirty
                            ? t("apiKey.placeholder.stored")
                            : t("apiKey.placeholder.enter", { provider: engine.label })
                      }
                      className={`${FIELD} pr-10`}
                    />
                    <Tooltip content={t("apiKey.showHelp")}>
                      <IconButton
                        onClick={() => setShowApiKey(!showApiKey)}
                        className="absolute right-1 top-1/2 -translate-y-1/2"
                        aria-label={showApiKey ? t("apiKey.hide") : t("apiKey.show")}
                        aria-pressed={showApiKey}
                      >
                        {showApiKey ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
                      </IconButton>
                    </Tooltip>
                  </div>

                  {/* Save & Test — shown whenever user has typed a key */}
                  {showSaveTest && (
                    <Tooltip content={t("apiKey.saveTestHelp")}>
                      <Button
                        variant="primary"
                        onClick={handleSaveAndTest}
                        disabled={!shownApiKey.trim() || shownConnectionStatus === "testing" || credentialsAreLoading}
                      >
                        {shownConnectionStatus === "testing" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Wifi className="h-3.5 w-3.5" />}
                        {t("apiKey.saveTest")}
                      </Button>
                    </Tooltip>
                  )}

                  {/* Clear — only if key is stored and verified, and user hasn't started typing a new one */}
                  {shownHasStoredKey && !shownKeyDirty && (
                    <Tooltip content={t("apiKey.clearHelp")}>
                      <Button variant="quiet" onClick={handleClearApiKey} className="text-destructive">
                        <Trash2 className="h-3.5 w-3.5" />
                        {t("apiKey.clear")}
                      </Button>
                    </Tooltip>
                  )}
                </div>

                {/* Status feedback */}
                <div className="mt-2 min-h-[18px]" role="status" aria-live="polite">
                  {credentialsAreLoading && <p className="text-xs text-muted-foreground">{t("apiKey.status.loading")}</p>}
                  {!credentialsAreLoading && shownConnectionStatus === "success" && (
                    <div className="flex items-center gap-1.5 text-xs text-success">
                      <CheckCircle className="h-3 w-3" aria-hidden />
                      {statusMessage}
                    </div>
                  )}
                  {!credentialsAreLoading && shownConnectionStatus === "testing" && (
                    <p className="text-xs text-muted-foreground">{t("apiKey.status.testing")}</p>
                  )}
                  {!credentialsAreLoading && shownConnectionStatus === "error" && (
                    <div className="flex items-center gap-1.5 text-xs text-destructive">
                      <XCircle className="h-3 w-3" aria-hidden />
                      {statusMessage}
                    </div>
                  )}
                  {!credentialsAreLoading && shownConnectionStatus === "idle" && shownHasStoredKey && !shownKeyDirty && (
                    <p className="text-xs text-success/70">{t("apiKey.status.verified")}</p>
                  )}
                  {!credentialsAreLoading && shownConnectionStatus === "idle" && !shownHasStoredKey && (
                    <p className="text-xs text-muted-foreground">
                      {t("apiKey.status.enterThenTest")}
                    </p>
                  )}
                </div>
              </div>
            )}
          </SettingRow>
        </SettingsSection>
      )}

      {/* Universal Pause Detection */}
      <PauseThresholdSetting />

      {/* Deepgram Advanced Settings — shown when Deepgram is selected */}
      {selectedProvider === "deepgram" && <DeepgramAdvancedSettings />}

      {/* Language Selection */}
      <SettingsSection>
        <SettingRow
          layout="stacked"
          label={t("language.label")}
          help={{ body: t("language.help"), defaultValue: sttLanguageName("en-US") }}
        >
          <div>
            <Select
              filterable
              label={t("language.label")}
              value={sttLanguage}
              onChange={setSTTLanguage}
              describedBy={autoDetectionSelected || showAutoDetectionWarning ? "provider-stt-auto-description" : undefined}
              options={sttLanguageOptions()}
            />
            {(autoDetectionSelected || showAutoDetectionWarning) && (
              <div
                id="provider-stt-auto-description"
                className={`mt-2 space-y-1 text-xs ${showAutoDetectionWarning ? "text-warning" : "text-muted-foreground"}`}
              >
                {showAutoDetectionWarning ? (
                  autoProblems.map((problem) => <p key={problem}>{problem}</p>)
                ) : (
                  <p>
                    {selectedProvider === "deepgram" && isDeepgramNova3(deepgramModel) ? t("language.autoNova3") : t("language.autoOther")}
                  </p>
                )}
              </div>
            )}
            {ownLanguageNotes.map((note) => (
              <p key={note} className="mt-2 text-xs text-muted-foreground">
                {note}
              </p>
            ))}
            {languageHint && (
              <p className={`mt-2 text-xs ${languageHint.tone === "warning" ? "text-warning" : "text-muted-foreground"}`}>{languageHint.text}</p>
            )}
            {selectedProvider === "cartesia" && (youLanguage === AUTO_STT_LANGUAGE || cartesiaSupportsLanguage(youLanguage)) && (
              <p className="mt-2 text-xs text-muted-foreground">{t("language.cartesia")}</p>
            )}
          </div>
        </SettingRow>
      </SettingsSection>

      {/* Test Connection — only for local/always-ready providers; cloud uses Save & Test in the key section */}
      {!needsKey && (
        <SettingsSection title={t("connection.title")}>
          <SettingRow
            label={t("connection.label")}
            description={
              <span role="status">
                {connectionStatus === "success" ? (
                  <span className="inline-flex items-center gap-1 text-success">
                    <CheckCircle className="h-3.5 w-3.5" aria-hidden />
                    {statusMessage}
                  </span>
                ) : connectionStatus === "error" ? (
                  <span className="inline-flex items-center gap-1 text-destructive">
                    <XCircle className="h-3.5 w-3.5" aria-hidden />
                    {statusMessage}
                  </span>
                ) : (
                  t("connection.description")
                )}
              </span>
            }
            help={{ body: t("connection.help") }}
          >
            <Button variant="quiet" onClick={handleTestConnection} disabled={connectionStatus === "testing"}>
              {connectionStatus === "testing" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Wifi className="h-3.5 w-3.5" />}
              {t("connection.button")}
            </Button>
          </SettingRow>
        </SettingsSection>
      )}

      <VoiceNoteEngineSetting
        refreshKey={[hasStoredKey, verifiedCloudProviders.join(), localEngines.flatMap((e) => e.models.filter((m) => m.is_downloaded).map((m) => m.id)).join()].join("|")}
      />
    </div>
  );
}

const FIELD =
  "w-full rounded-lg border border-border/50 bg-background px-3.5 py-2.5 text-sm text-foreground placeholder:text-muted-foreground/50 focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary/20 disabled:opacity-60";

// ── Provider Card ──

function ProviderCard({
  engine,
  description,
  help,
  isSelected,
  badge,
  onClick,
}: {
  engine: SttEngine;
  description: string;
  help: string;
  isSelected: boolean;
  badge: BadgeState;
  onClick: () => void;
}) {
  return (
    <Tooltip content={help}>
      <button
        type="button"
        onClick={onClick}
        aria-pressed={isSelected}
        className={`ui-focus relative flex flex-col items-start rounded-xl border p-3 text-left outline-none transition-all duration-150 ${
          isSelected
            ? "border-primary bg-primary/10 ring-1 ring-primary/20 shadow-sm"
            : "border-border/40 bg-card/30 hover:border-border/70 hover:bg-accent/60"
        }`}
      >
        <div className="mb-1 flex w-full items-start justify-between gap-1">
          <div className="flex min-w-0 items-center gap-1.5">
            <ProviderIcon group={engine.group} isSelected={isSelected} />
            <span className={`text-xs font-medium leading-tight ${isSelected ? "text-primary" : "text-foreground"}`}>{engine.label}</span>
          </div>
          <ProviderBadge text={badge.text} variant={badge.variant} />
        </div>
        <span className="text-meta leading-snug text-muted-foreground/70">{description}</span>
      </button>
    </Tooltip>
  );
}

// ── Provider Badge ──

function ProviderBadge({ text, variant }: { text: string; variant: BadgeVariant }) {
  const styles: Record<BadgeVariant, string> = {
    ready: "bg-success/20 text-success border-success/20",
    warning: "bg-warning/20 text-warning border-warning/20",
    error: "bg-destructive/20 text-destructive border-destructive/20",
  };
  return (
    <span
      className={`inline-flex shrink-0 items-center rounded-full border px-1.5 py-0.5 text-[8px] font-semibold tracking-wide ${styles[variant]}`}
    >
      {text}
    </span>
  );
}

// ── Provider icon helper ──

function ProviderIcon({ group, isSelected }: { group: SttEngine["group"]; isSelected?: boolean }) {
  const Icon = group === "device" ? Cpu : Cloud;
  return <Icon className={`h-3.5 w-3.5 shrink-0 ${isSelected ? "text-primary" : "text-muted-foreground"}`} aria-hidden />;
}
