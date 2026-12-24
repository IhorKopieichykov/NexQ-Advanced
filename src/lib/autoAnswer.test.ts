import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("./userAction", () => ({ runUserAction: vi.fn(() => Promise.resolve()) }));

import { runYourAction } from "./autoAnswer";
import { runUserAction } from "./userAction";
import { useQuestionStore } from "../stores/questionStore";
import { useConfigStore } from "../stores/configStore";
import { useSourcesStore } from "../stores/sourcesStore";
import { useAssistSourcesStore } from "../stores/assistSourcesStore";
import { useMeetingStore } from "../stores/meetingStore";
import type { AssistSources } from "./types";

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
