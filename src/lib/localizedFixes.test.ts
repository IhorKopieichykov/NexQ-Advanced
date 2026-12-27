import { afterEach, describe, expect, it } from "vitest";
import i18n, { setLanguage } from "../i18n";
import { backendTextNow } from "./backendMessage";
import { getScenarioExportFormat } from "./export";
import { LLM_LABELS } from "./llmLabels";
import { selectedLinesLabel } from "./transcriptSelection";
import { scenarioDisplayName } from "../stores/scenarioStore";
import { DEFAULT_NOTE_TITLE, noteDisplayTitle } from "../talking-points/noteTitle";
import type { ScenarioTemplate } from "./types";

/** The backend could not save `count` lines when the meeting ended. */
const unsaved = (count: number) => backendTextNow({ code: "meeting.linesUnsaved", params: { count }, message: "" });

// Text that used to be typed in English into code a translated window still ran: it now comes from the catalog.
describe("text from the catalog in a translated window", () => {
  afterEach(async () => {
    await setLanguage("en");
  });

  it("says how many transcript lines were not saved, with each language's plural, and no dash", async () => {
    expect(unsaved(1)).toBe("1 transcript line could not be saved. The meeting is still open. Press End again.");
    expect(unsaved(2)).toBe("2 transcript lines could not be saved. The meeting is still open. Press End again.");
    await setLanguage("de");
    expect(unsaved(1)).toContain("1 Transkriptzeile konnte nicht gespeichert werden");
    expect(unsaved(3)).toContain("3 Transkriptzeilen konnten nicht gespeichert werden");
    await setLanguage("ja");
    expect(unsaved(2)).toContain("2行の文字起こしを保存できませんでした");
    await setLanguage("ru");
    for (const n of [1, 2, 5, 21, 22, 25]) expect(unsaved(n)).toContain(`${n}`);
    expect(unsaved(1)).not.toBe(unsaved(2));
    expect(unsaved(2)).not.toBe(unsaved(5));
    await setLanguage("fr");
    expect(unsaved(1)).toContain("1 ligne de la transcription");
    expect(unsaved(1_000_000)).toContain("de lignes");
    for (const lang of ["en", "de", "fr", "ja", "ru"]) {
      await setLanguage(lang);
      expect(unsaved(2)).not.toMatch(/[–—]/);
    }
  });

  it("counts the selected lines with a catalog plural", async () => {
    expect(selectedLinesLabel(1)).toBe("1 selected line");
    expect(selectedLinesLabel(3)).toBe("3 selected lines");
    await setLanguage("es");
    expect(selectedLinesLabel(1)).toBe("1 línea seleccionada");
    expect(selectedLinesLabel(4)).toBe("4 líneas seleccionadas");
    await setLanguage("zh-CN");
    expect(selectedLinesLabel(4)).toBe("已选择 4 行");
    // Russian has four plural forms: 1, 2-4, 5-20 and the fractions.
    await setLanguage("ru");
    const forms = [1, 2, 5, 21, 22, 25].map((n) => selectedLinesLabel(n).replace(String(n), "#"));
    expect(forms[0]).toBe(forms[3]);
    expect(forms[1]).toBe(forms[4]);
    expect(forms[2]).toBe(forms[5]);
    expect(new Set([forms[0], forms[1], forms[2]]).size).toBe(3);
  });

  it("names the scenario export formats in the UI language and keeps the file's own text English", async () => {
    expect(getScenarioExportFormat("lecture")?.label).toBe("Study Notes");
    expect(getScenarioExportFormat("team_meeting")?.label).toBe("Meeting Minutes");
    expect(getScenarioExportFormat("interview")).toBeNull();
    await setLanguage("de");
    expect(getScenarioExportFormat("lecture")?.label).toBe("Lernnotizen");
    expect(getScenarioExportFormat("team_meeting")?.label).toBe("Meeting-Protokoll");
  });

  it("shows a scenario by its display name, not its id", async () => {
    const custom = [{ id: "custom_1", name: "Board review" }] as ScenarioTemplate[];
    expect(scenarioDisplayName("team_meeting", custom)).toBe("Team Meeting");
    expect(scenarioDisplayName("custom_1", custom)).toBe("Board review");
    await setLanguage("de");
    expect(scenarioDisplayName("lecture", custom)).toBe(i18n.t("app:scenarios.builtin.lecture.name"));
    expect(scenarioDisplayName("lecture", custom)).not.toBe("lecture");
  });

  it("shows Custom for the custom AI provider in the UI language", async () => {
    expect(LLM_LABELS.custom).toBe("Custom");
    expect(LLM_LABELS.openai).toBe("OpenAI");
    await setLanguage("de");
    expect(LLM_LABELS.custom).toBe("Benutzerdefiniert");
    expect(LLM_LABELS.openai).toBe("OpenAI");
  });

  it("shows 'Untitled note' translated only while a note still has the default title, and never changes the saved title", async () => {
    await setLanguage("de");
    const t = i18n.t.bind(i18n);
    expect(DEFAULT_NOTE_TITLE).toBe("Untitled note"); // what is saved
    expect(noteDisplayTitle(DEFAULT_NOTE_TITLE, t)).toBe(i18n.t("talkingPoints:pane.untitledPlaceholder"));
    expect(noteDisplayTitle(DEFAULT_NOTE_TITLE, t)).not.toBe("Untitled note");
    expect(noteDisplayTitle("Budget talk", t)).toBe("Budget talk");
    expect(noteDisplayTitle("untitled note", t)).toBe("untitled note");
  });
});
