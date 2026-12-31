import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { useMeetingModelNotices } from "./useMeetingModelNotices";
import { DEFAULT_CLASSIFIER_CONFIG } from "../lib/classifierConfig";
import { useAIActionsStore } from "../stores/aiActionsStore";
import { useConfigStore } from "../stores/configStore";
import { useMeetingStore } from "../stores/meetingStore";
import { useQuestionStore } from "../stores/questionStore";
import { useToastStore } from "../stores/toastStore";

const shown = () => useToastStore.getState().toasts.filter((toast) => !toast.leaving);
const messages = () => shown().map((toast) => toast.message);

const setUp = (classifier: string, main: string) =>
  useConfigStore.setState({ classifier: { ...DEFAULT_CLASSIFIER_CONFIG, model: classifier }, llmProvider: "ollama", llmModel: main });

function detection(on: boolean) {
  const { configs } = useAIActionsStore.getState();
  useAIActionsStore.setState({ configs: { ...configs, globalDefaults: { ...configs.globalDefaults, questionDetection: on } } });
}

const classifierDown = (down: boolean) =>
  useQuestionStore.getState().setQueue({ meeting_id: "m", questions: [], waiting: [], active: null, classifier_down: down });

beforeEach(() => {
  useToastStore.setState({ toasts: [] });
  useMeetingStore.setState({ currentView: "overlay", settingsOpen: false, settingsTab: null });
  setUp("small", "big");
  detection(true);
});

afterEach(() => {
  cleanup();
  useQuestionStore.getState().clear();
});

describe("a model that isn't set up", () => {
  it("is not mentioned when both are", () => {
    renderHook(() => useMeetingModelNotices("m"));
    expect(shown()).toEqual([]);
  });

  it("is named, with a button to its settings, until it is set up", () => {
    setUp("", "big");
    renderHook(() => useMeetingModelNotices("m"));
    expect(messages()).toEqual([expect.stringContaining("The classifier isn't set up")]);
    expect(shown()[0]).toMatchObject({ sticky: true });
    act(() => shown()[0].action?.onClick());
    expect(useMeetingStore.getState()).toMatchObject({ settingsOpen: true, settingsTab: "classifier" });
    act(() => setUp("small", "big"));
    expect(shown()).toEqual([]);
  });

  it("gets one notice with two buttons when both are missing", () => {
    setUp("", "");
    renderHook(() => useMeetingModelNotices("m"));
    expect(messages()).toEqual([expect.stringContaining("The classifier and the Main LLM")]);
    act(() => shown()[0].action?.secondary?.onClick());
    expect(useMeetingStore.getState().settingsTab).toBe("llm");
    act(() => setUp("small", ""));
    expect(messages()).toEqual([expect.stringContaining("The Main LLM isn't set up")]);
  });

  it("is no classifier while Question Detection is off", () => {
    setUp("", "big");
    detection(false);
    renderHook(() => useMeetingModelNotices("m"));
    expect(shown()).toEqual([]);
    act(() => detection(true));
    expect(shown()).toHaveLength(1);
  });

  it("is no AI agent, which picks its own model", () => {
    useConfigStore.setState({ llmProvider: "claude_cli", llmModel: "" });
    renderHook(() => useMeetingModelNotices("m"));
    expect(shown()).toEqual([]);
  });
});

describe("a classifier that is down", () => {
  it("gets one notice until it is back, and a new one the next time", () => {
    renderHook(() => useMeetingModelNotices("m"));
    act(() => classifierDown(true));
    const [notice] = shown();
    expect(notice.message).toContain("Check that LM Studio is running");
    act(() => classifierDown(true));
    expect(shown()).toEqual([notice]);
    // Closed by hand: later changes of the same outage don't bring it back.
    act(() => useToastStore.getState().removeToast(notice.id));
    act(() => classifierDown(true));
    expect(shown()).toEqual([]);
    act(() => classifierDown(false));
    act(() => classifierDown(true));
    expect(shown()).toHaveLength(1);
    act(() => classifierDown(false));
    expect(shown()).toEqual([]);
  });
});

it("nothing outlives the meeting, and a demo shows nothing", () => {
  setUp("", "");
  const { unmount } = renderHook(() => useMeetingModelNotices("m"));
  act(() => classifierDown(true));
  expect(shown()).toHaveLength(2);
  unmount();
  expect(shown()).toEqual([]);
  renderHook(() => useMeetingModelNotices(null));
  expect(shown()).toEqual([]);
});
