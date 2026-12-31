import { afterEach, describe, expect, it } from "vitest";
import { launchDemo, exitDemo } from "./demoEngine";
import { liveInterviewScenario } from "./scenarios/liveInterview";
import { liveLectureScenario } from "./scenarios/liveLecture";
import { settingsScenario } from "./scenarios/settings";
import { useQuestionStore } from "../stores/questionStore";
import { useDemoStore } from "./demoStore";

/** The backend's list of a real meeting's questions. */
const showQuestion = (text: string) => useQuestionStore.getState().setQueue({
  meeting_id: "m", classifier_down: false, questions: [{ id: "s1", text, asked_ms: 1 }], waiting: [], active: null,
});

afterEach(() => {
  if (useDemoStore.getState().isDemoActive) exitDemo();
  useQuestionStore.getState().clear();
});

describe("demo mode and the question panel", () => {
  it("a demo starts clean and exit brings back the questions that were there before", () => {
    showQuestion("What is your rate?");
    for (const demo of [liveInterviewScenario, settingsScenario, liveLectureScenario]) {
      launchDemo(demo, "screenshot");
      expect(useQuestionStore.getState().questions).toEqual([]);
      exitDemo();
      expect(useQuestionStore.getState().questions.map((q) => q.text)).toEqual(["What is your rate?"]);
    }
  });
});
