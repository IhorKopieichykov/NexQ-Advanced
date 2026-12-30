import { expect, it } from "vitest";
import { enginesIn, needsModel, STT_ENGINES, STT_GROUPS, sttEngine } from "./sttEngines";

it("every engine is in one of the groups, once", () => {
  const grouped = STT_GROUPS.flatMap((group) => enginesIn(group).map((e) => e.id));
  expect(grouped.sort()).toEqual(STT_ENGINES.map((e) => e.id).sort());
});

it("an engine of an older version is not known", () => {
  expect(sttEngine("whisper_cpp")).toBeUndefined();
  expect(sttEngine(undefined)).toBeUndefined();
  expect(sttEngine("deepgram")?.label).toBe("Deepgram");
});

it("only the engine on this computer needs a model", () => {
  expect(needsModel("parakeet_tdt")).toBe(true);
  expect(needsModel("deepgram")).toBe(false);
  expect(needsModel("web_speech")).toBe(false);
});
