// A fresh install (no saved config at all) starts on this PC: Parakeet TDT 0.6B v3 (int8) on both
// sides. Nothing is downloaded or sent anywhere by this: both sides show "needs setup" (sttSetup.ts)
// until the model is downloaded, or the person picks another engine. A saved config never changes.
import { sttEngine } from "./sttEngines";
import type { MeetingAudioConfig, PartyAudioConfig, STTProviderType } from "./types";

export const FRESH_INSTALL_ENGINE = "parakeet_tdt" as const;
/** 466 MB, 25 languages. */
export const FRESH_INSTALL_MODEL = "parakeet-tdt-0.6b-v3-int8";

/** The saved values that show a config exists. All absent: nothing was ever saved. */
export interface SavedMarkers {
  meetingAudioConfig: unknown;
  micDeviceId: unknown;
  systemDeviceId: unknown;
  sttProvider: unknown;
  llmProvider: unknown;
  firstRunCompleted: unknown;
}

/**
 * True when nothing marks a config as saved by some version. Older configs that lack
 * `meetingAudioConfig` (they have an AI provider, devices or a finished first run) are not fresh.
 */
export function isFreshInstall(saved: SavedMarkers): boolean {
  return (
    saved.meetingAudioConfig == null &&
    !saved.micDeviceId &&
    !saved.systemDeviceId &&
    saved.sttProvider == null &&
    saved.llmProvider == null &&
    saved.firstRunCompleted !== true
  );
}

/** Both sides on Parakeet; You on the default microphone, Them on the system sound. */
export function freshInstallAudioConfig(devices: { micDeviceId?: string | null; systemDeviceId?: string | null; recordingEnabled?: boolean } = {}): MeetingAudioConfig {
  return {
    you: {
      role: "You",
      device_id: devices.micDeviceId || "default",
      is_input_device: true,
      stt_provider: FRESH_INSTALL_ENGINE,
      local_model_id: FRESH_INSTALL_MODEL,
    },
    them: {
      role: "Them",
      device_id: devices.systemDeviceId || "default",
      is_input_device: false,
      stt_provider: FRESH_INSTALL_ENGINE,
      local_model_id: FRESH_INSTALL_MODEL,
    },
    recording_enabled: devices.recordingEnabled ?? false,
  };
}

/**
 * A config saved with devices but no audio config (the oldest layout). It keeps the saved devices, and the saved
 * top-level engine when this version has it; else both sides start on this PC (Parakeet). Never an online engine
 * the person did not pick.
 */
export function legacyDeviceAudioConfig(saved: {
  micDeviceId?: string | null;
  systemDeviceId?: string | null;
  sttProvider?: string | null;
  recordingEnabled?: boolean | null;
}): MeetingAudioConfig {
  const base = freshInstallAudioConfig({
    micDeviceId: saved.micDeviceId,
    systemDeviceId: saved.systemDeviceId,
    recordingEnabled: saved.recordingEnabled ?? false,
  });
  const engine = sttEngine(saved.sttProvider);
  if (!engine) return base;
  const local_model_id = engine.group === "device" ? FRESH_INSTALL_MODEL : undefined;
  const side = (party: PartyAudioConfig): PartyAudioConfig => ({ ...party, stt_provider: engine.id, local_model_id });
  return { ...base, you: side(base.you), them: side(base.them) };
}

/**
 * A config saved by an older version can name an engine this one no longer has. On either side, and as the saved
 * top-level provider, it becomes the engine a fresh install starts on (Parakeet on this PC; "needs setup" until its
 * model is downloaded). Everything else in the config stays. `changed` says whether anything moved, so the caller
 * saves and tells once.
 */
export function withoutRemovedEngines(saved: {
  meetingAudioConfig: MeetingAudioConfig | null;
  sttProvider: STTProviderType | undefined;
}): { meetingAudioConfig: MeetingAudioConfig | null; sttProvider: STTProviderType | undefined; changed: boolean } {
  let changed = false;
  const side = (party: PartyAudioConfig): PartyAudioConfig => {
    if (!party || sttEngine(party.stt_provider)) return party;
    changed = true;
    return { ...party, stt_provider: FRESH_INSTALL_ENGINE, local_model_id: FRESH_INSTALL_MODEL };
  };
  const audio = saved.meetingAudioConfig;
  const meetingAudioConfig = audio && { ...audio, you: side(audio.you), them: side(audio.them) };
  let sttProvider = saved.sttProvider;
  if (sttProvider && !sttEngine(sttProvider)) {
    sttProvider = FRESH_INSTALL_ENGINE;
    changed = true;
  }
  return { meetingAudioConfig: changed ? meetingAudioConfig : audio, sttProvider, changed };
}
