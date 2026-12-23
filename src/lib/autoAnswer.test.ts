import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("./userAction", () => ({ runUserAction: vi.fn(() => Promise.resolve()) }));

import { decideTurnStep, runYourAction } from "./autoAnswer";
import { runUserAction } from "./userAction";
import { useQuestionStore, type AutoAnswerRef } from "../stores/questionStore";
import { useConfigStore } from "../stores/configStore";
import { useSourcesStore } from "../stores/sourcesStore";
import { useAssistSourcesStore } from "../stores/assistSourcesStore";
import { useMeetingStore } from "../stores/meetingStore";
import type { AssistSources } from "./types";

const ref = (over: Partial<AutoAnswerRef> = {}): AutoAnswerRef => ({
  id: "question-1",
  segmentId: "line",
  question: "What would you do?",
  early: true,
  ...over,
});

describe("decideTurnStep", () => {
  it("answers a question on 'done' at once", () => {
    expect(decideTurnStep("end", "line", "What would you do?", null))
      .toEqual({ kind: "answer", question: "What would you do?", early: false });
  });

  it("answers early on 'probably done'", () => {
    expect(decideTurnStep("eager_end", "line", "What would you do?", null))
      .toEqual({ kind: "answer", question: "What would you do?", early: true });
  });

  it("does nothing for a line without a question", () => {
    expect(decideTurnStep("eager_end", "line", null, null)).toEqual({ kind: "none" });
    expect(decideTurnStep("end", "line", null, null)).toEqual({ kind: "none" });
    expect(decideTurnStep("resumed", "line", null, null)).toEqual({ kind: "none" });
  });

  it("withdraws the early answer when the speaker keeps talking", () => {
    expect(decideTurnStep("resumed", "line", "What would you do?", ref())).toEqual({ kind: "withdraw" });
  });

  it("keeps the early answer when the turn ends with the same question", () => {
    expect(decideTurnStep("end", "line", "What would you do?", ref())).toEqual({ kind: "confirm" });
  });

  it("treats the same words with other punctuation or case as the same question", () => {
    expect(decideTurnStep("end", "line", "What would you do?", ref({ question: "what would you do" })))
      .toEqual({ kind: "confirm" });
    expect(decideTurnStep("eager_end", "line", "What would you do?", ref({ question: "What would you do" })))
      .toEqual({ kind: "none" });
  });

  it("accepts a different question without withdrawing unless there was a resume signal", () => {
    expect(decideTurnStep("end", "line", "What would you do if the build broke?", ref()))
      .toEqual({ kind: "answer", question: "What would you do if the build broke?", early: false });
  });

  it("leaves an early answer alone when the end signal has no question", () => {
    expect(decideTurnStep("end", "line", null, ref())).toEqual({ kind: "none" });
  });

  it("starts a new early answer when the question grows before the turn ends", () => {
    expect(decideTurnStep("eager_end", "line", "What would you do first?", ref()))
      .toEqual({ kind: "answer", question: "What would you do first?", early: true });
    expect(decideTurnStep("eager_end", "line", "What would you do?", ref())).toEqual({ kind: "none" });
  });

  it("never replaces an answer to a finished turn, nor one for another line", () => {
    const done = ref({ early: false });
    expect(decideTurnStep("end", "line", "And what next?", done))
      .toEqual({ kind: "answer", question: "And what next?", early: false });
    expect(decideTurnStep("resumed", "line", "And what", done)).toEqual({ kind: "none" });
    expect(decideTurnStep("end", "line", "What would you do?", done)).toEqual({ kind: "none" });
    expect(decideTurnStep("end", "other", "Who are you?", ref()))
      .toEqual({ kind: "answer", question: "Who are you?", early: false });
    expect(decideTurnStep("resumed", "other", "Who", ref())).toEqual({ kind: "none" });
  });
});

describe("manual Assist", () => {
  afterEach(() => {
    useQuestionStore.getState().clear();
    vi.mocked(runUserAction).mockClear();
  });

  it("uses the latest visible question and keeps its id for another attempt", async () => {
    const store = useQuestionStore.getState();
    store.addQuestion({ text: "First?", source: "Them", confidence: 1, timestamp_ms: 1 }, "first");
    const latest = store.addQuestion({ text: "Second?", source: "Them", confidence: 1, timestamp_ms: 2 }, "second");
    await runYourAction("Assist");
    await runYourAction("Assist");
    expect(runUserAction).toHaveBeenCalledTimes(2);
    expect(runUserAction).toHaveBeenLastCalledWith("Assist", "Second?", expect.objectContaining({ questionId: latest.id }));
  });
});

describe("runYourAction and the Knowledge / Tools pills", () => {
  const providerBefore = useConfigStore.getState().llmProvider;
  const meeting = (id: string) => useMeetingStore.setState({ activeMeeting: { id } as never });

  function setUp(provider: string, toggles = { library: true, tools: false }, info: Partial<AssistSources> = {}) {
    useConfigStore.setState({ llmProvider: provider as never });
    useSourcesStore.setState({ toggles });
    useAssistSourcesStore.setState({
      pills: {},
      info: {
        m1: {
          workspace_id: "w1",
          documents: 1,
          notes: 0,
          folders: [{ label: "Vault", used: true }],
          servers: [{ label: "Mira", allowed_tools: 1, total_tools: 1, usable: true }],
          ...info,
        },
      },
    });
    meeting("m1");
  }

  afterEach(() => {
    useConfigStore.setState({ llmProvider: providerBefore });
    useSourcesStore.setState({ toggles: { library: true, tools: true } });
    useAssistSourcesStore.setState({ pills: {}, info: {} });
    useMeetingStore.setState({ activeMeeting: null });
    vi.mocked(runUserAction).mockClear();
  });

  it("an action button sends the pills as the meeting has them", async () => {
    setUp("claude_cli");
    await runYourAction("Assist");
    expect(runUserAction).toHaveBeenCalledWith("Assist", undefined, { sources: { library: true, tools: false } });
  });

  it("Tools on with no server behind it in this workspace is sent as off", async () => {
    setUp("claude_cli", { library: true, tools: true }, { servers: [] });
    await runYourAction("WhatToSay");
    expect(runUserAction).toHaveBeenCalledWith("WhatToSay", undefined, { sources: { library: true, tools: false } });
  });

  it("an API provider still sends Knowledge (it works everywhere) and never Tools", async () => {
    setUp("openai", { library: true, tools: true });
    await runYourAction("Assist", "q");
    expect(runUserAction).toHaveBeenCalledWith("Assist", "q", { sources: { library: true, tools: false } });
  });

  it("each meeting has its own pills", async () => {
    setUp("claude_cli", { library: true, tools: true });
    useAssistSourcesStore.getState().setPill("m1", "library", false);
    await runYourAction("Assist");
    expect(runUserAction).toHaveBeenLastCalledWith("Assist", undefined, { sources: { library: false, tools: true } });
    meeting("m2");
    await runYourAction("Assist");
    expect(runUserAction).toHaveBeenLastCalledWith("Assist", undefined, { sources: { library: true, tools: true } });
  });

  it("a pill flipped after the click applies to the next answer only", async () => {
    setUp("claude_cli");
    const pending = runYourAction("Assist");
    useAssistSourcesStore.getState().setPill("m1", "library", false);
    await pending;
    expect(runUserAction).toHaveBeenCalledWith("Assist", undefined, { sources: { library: true, tools: false } });
  });

});
