import i18n from "../i18n";
import type { STTProviderType } from "./types";

/**
 * Where an engine runs and what it needs. Every picker groups by this.
 * device: on this computer, with a downloaded model. cloud: an online service that needs a key.
 */
export type SttGroupId = "device" | "cloud";

export interface SttEngine {
  id: STTProviderType;
  /** The engine's own name (not translated). */
  label: string;
  group: SttGroupId;
}

/** Every speech engine, in the order the pickers show them. */
export const STT_ENGINES: readonly SttEngine[] = [
  { id: "parakeet_tdt", label: "Parakeet TDT", group: "device" },
  { id: "deepgram", label: "Deepgram", group: "cloud" },
  { id: "cartesia", label: "Cartesia", group: "cloud" },
];

export const STT_GROUPS: readonly SttGroupId[] = ["device", "cloud"];

export const enginesIn = (group: SttGroupId): readonly SttEngine[] => STT_ENGINES.filter((e) => e.group === group);

/** The heading of a group in the engine pickers ("On this computer", "Cloud"). */
export const sttGroupMenuLabel = (id: SttGroupId): string => i18n.t(`audio:group.${id}.menu`);

/** The engine of a saved id; undefined for one this version doesn't have. */
export const sttEngine = (id: string | null | undefined): SttEngine | undefined => STT_ENGINES.find((e) => e.id === id);

/** The engine needs a downloaded model on this computer. */
export const needsModel = (id: string): boolean => sttEngine(id)?.group === "device";
