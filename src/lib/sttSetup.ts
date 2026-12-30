// Whether each side's saved speech engine can run right now, and what is missing.
//
// Loading a config never changes a side's engine: a choice that cannot run is kept and
// shown as "needs setup", and the meeting does not start on it (see startMeetingFlow).
// Nothing here ever picks another engine, least of all an online one.
import i18n, { formatList } from "../i18n";
import { needsModel } from "./sttEngines";
import type { AudioMode, LocalSTTEngineInfo, MeetingAudioConfig, PartyAudioConfig } from "./types";

export type SttSide = "you" | "them";

export interface SttSetupIssue {
  side: SttSide;
  /** Short, for a chip tooltip or a settings badge. */
  short: string;
}

export type SttSetupIssues = Partial<Record<SttSide, SttSetupIssue>>;

/** What the person is told when Start is refused. */
export const sttSetupBlockMessage = (): string => i18n.t("audio:setup.block");
export const sttSetupShort = (): string => i18n.t("audio:setup.short");

const sideName = (side: SttSide): string => i18n.t(`audio:party.${side}`);

/** Whether an engine's model is on this computer. `null` engines (not loaded yet) never raise an issue. */
export function modelReady(engines: LocalSTTEngineInfo[] | null, engine: string): boolean {
  if (!engines || engines.length === 0) return true;
  const info = engines.find((e) => e.engine === engine);
  if (!info) return false;
  return info.models.some((m) => m.is_downloaded);
}

/** The engine's model is not on this computer yet: the one reason a side can't run. */
function issueFor(side: SttSide, party: PartyAudioConfig, engines: LocalSTTEngineInfo[] | null): SttSetupIssue | null {
  if (!needsModel(party.stt_provider) || modelReady(engines, party.stt_provider)) return null;
  return { side, short: i18n.t("audio:setup.model") };
}

/**
 * The sides that cannot run as saved. In-person meetings use one side only (the room), so
 * You is not checked there.
 */
export function sttSetupIssues(
  config: MeetingAudioConfig | null | undefined,
  engines: LocalSTTEngineInfo[] | null,
  audioMode: AudioMode = "online",
): SttSetupIssues {
  if (!config) return {};
  const issues: SttSetupIssues = {};
  if (audioMode !== "in_person") {
    const you = issueFor("you", config.you, engines);
    if (you) issues.you = you;
  }
  const them = issueFor("them", config.them, engines);
  if (them) issues.them = them;
  return issues;
}

/** The refusal shown at Start, naming the sides that need setup. */
export function sttSetupBlockText(issues: SttSetupIssues, audioMode: AudioMode = "online"): string {
  const sides = (Object.keys(issues) as SttSide[]).map((s) => (audioMode === "in_person" ? i18n.t("audio:party.room") : sideName(s)));
  if (sides.length === 0) return sttSetupBlockMessage();
  return i18n.t("audio:setup.blockFor", { who: formatList(sides), message: sttSetupBlockMessage() });
}

/** Error thrown by startMeetingFlow when a side cannot run; it has already told the person. */
export class SttSetupBlockedError extends Error {
  readonly issues: SttSetupIssues;
  constructor(issues: SttSetupIssues, audioMode: AudioMode = "online") {
    super(sttSetupBlockText(issues, audioMode));
    this.name = "SttSetupBlockedError";
    this.issues = issues;
  }
}
