import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveAnswerEvent, LiveQuestionQueue } from "../lib/types";

/** The backend's side: the handlers this window listens with. */
const backend = vi.hoisted(() => ({
  queue: undefined as ((queue: LiveQuestionQueue) => void) | undefined,
  finished: undefined as ((answer: LiveAnswerEvent) => void) | undefined,
  calls: [] as string[],
}));
vi.mock("../lib/events", () => ({
  onLiveQuestionQueue: async (handler: typeof backend.queue) => {
    backend.queue = handler;
    backend.calls.push("listen");
    return () => { backend.queue = undefined; };
  },
  onLiveAnswerFinished: async (handler: typeof backend.finished) => {
    backend.finished = handler;
    return () => { backend.finished = undefined; };
  },
}));
vi.mock("../lib/userAction", () => ({ runUserAction: vi.fn(() => Promise.resolve()) }));
vi.mock("../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/ipc")>()),
  sendLiveQuestions: vi.fn(async (id: string) => { backend.calls.push(`send ${id}`); }),
  queueLiveQuestion: vi.fn(() => Promise.resolve()),
  unqueueLiveAnswer: vi.fn(() => Promise.resolve()),
}));

import { AIResponsePanel } from "../overlay/AIResponsePanel";
import { useLiveQuestions } from "./useLiveQuestions";
import { queueLiveQuestion, sendLiveQuestions, unqueueLiveAnswer } from "../lib/ipc";
import { runUserAction } from "../lib/userAction";
import { useAIActionsStore } from "../stores/aiActionsStore";
import { useConfigStore } from "../stores/configStore";
import { useMeetingStore } from "../stores/meetingStore";
import { useQuestionStore } from "../stores/questionStore";
import { useSourcesStore } from "../stores/sourcesStore";
import { useSpeakerStore } from "../stores/speakerStore";
import { useStreamStore } from "../stores/streamStore";
import { addPeople, changePerson, showPeople } from "../test/speakers";

function Panel({ meetingId = "m" as string | null }) {
  useLiveQuestions(meetingId);
  return <AIResponsePanel />;
}

const snapshot = (change: Partial<LiveQuestionQueue> = {}): LiveQuestionQueue => ({
  meeting_id: "m", questions: [{ id: "s1", text: "Why Rust?", asked_ms: 1 }], waiting: [], active: [], classifier_down: false, ...change,
});

/** Opens the window and has the backend send `queue`. */
async function show(queue: LiveQuestionQueue) {
  await act(async () => { render(<Panel />); });
  act(() => backend.queue?.(queue));
}

beforeEach(() => {
  vi.clearAllMocks();
  backend.calls = [];
  useMeetingStore.setState({ activeMeeting: { id: "m" } as never });
  const { configs } = useAIActionsStore.getState();
  useAIActionsStore.setState({ configs: { ...configs, globalDefaults: { ...configs.globalDefaults, autoTrigger: true } } });
});

afterEach(() => {
  cleanup();
  useMeetingStore.setState({ activeMeeting: null });
  useQuestionStore.getState().clear();
  useStreamStore.getState().resetForMeeting();
  useSpeakerStore.getState().reset();
});

describe("the meeting's questions", () => {
  it("are asked for once the window listens, and never without a meeting", async () => {
    await act(async () => { render(<Panel />); });
    expect(backend.calls).toEqual(["listen", "send m"]);
    cleanup();
    await act(async () => { render(<Panel meetingId={null} />); });
    expect(sendLiveQuestions).toHaveBeenCalledTimes(1);
  });

  it("are shown as the backend sends them: a replaced one goes away", async () => {
    await show(snapshot({ waiting: [{ question_id: "s1", request_id: null }] }));
    expect(screen.getByText("Why Rust?")).toBeTruthy();
    expect(screen.getByText("Queued · 1")).toBeTruthy();
    act(() => backend.queue?.(snapshot({ questions: [{ id: "s2", text: "Why Rust and not Go?", asked_ms: 2 }] })));
    expect(screen.queryByText("Why Rust?")).toBeNull();
    expect(screen.getByText("Why Rust and not Go?")).toBeTruthy();
  });

  it("of another meeting are ignored", async () => {
    await show(snapshot({ meeting_id: "other" }));
    act(() => backend.finished?.({ meeting_id: "other", question_id: "s1", request_id: "r", automatic: true, status: "Answered", error: null }));
    expect(useQuestionStore.getState()).toMatchObject({ questions: [], answers: [] });
  });

  it("end their answer even when its stream never told so", async () => {
    await show(snapshot());
    act(() => useStreamStore.getState().startStream("r1", { mode: "Assist", model: "m", provider: "p" }));
    act(() => backend.finished?.({ meeting_id: "m", question_id: "s1", request_id: "r1", automatic: true, status: "Cancelled", error: null }));
    expect(useStreamStore.getState().running).toEqual([]);
  });

  it("can be moved in and out of the queue", async () => {
    await show(snapshot());
    fireEvent.click(screen.getByRole("button", { name: "Add to queue" }));
    expect(queueLiveQuestion).toHaveBeenCalledWith("m", "s1");
    act(() => backend.queue?.(snapshot({ waiting: [{ question_id: "s1", request_id: null }] })));
    fireEvent.click(screen.getByRole("button", { name: "Remove from queue" }));
    expect(unqueueLiveAnswer).toHaveBeenCalledWith("m", { question_id: "s1", request_id: null });
  });

  it("show what the user asked for in its place in the queue, and it can be taken back", async () => {
    await show(snapshot());
    const recap = { question_id: null, request_id: "mine" };
    act(() => useStreamStore.getState().setPending("Recap", "mine"));
    // The queue has not told of it yet.
    expect(screen.queryByText("Recap")).toBeNull();
    act(() => backend.queue?.(snapshot({ waiting: [recap, { question_id: "s1", request_id: null }] })));
    expect(screen.getByText("Queued · 1")).toBeTruthy();
    expect(screen.getByText("Queued · 2")).toBeTruthy();
    fireEvent.click(screen.getAllByRole("button", { name: "Remove from queue" })[1]);
    expect(unqueueLiveAnswer).toHaveBeenCalledWith("m", recap);
    act(() => backend.queue?.(snapshot({ active: [{ ...recap, request_id: "mine", automatic: false }] })));
    expect(screen.getByText("Generating")).toBeTruthy();
  });

  it("show how the last attempt ended, and a failed one can be queued again", async () => {
    await show(snapshot());
    act(() => backend.finished?.({
      meeting_id: "m", question_id: "s1", request_id: "r1", automatic: true,
      status: "Failed", error: { code: "", params: {}, message: "Connection failed" },
    }));
    fireEvent.click(screen.getByText("Why Rust?"));
    expect(screen.getByText(/Connection failed/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Add to queue" }));
    expect(queueLiveQuestion).toHaveBeenCalledWith("m", "s1");
  });

  it("are answered from their card with the source pills as they are now", async () => {
    const provider = useConfigStore.getState().llmProvider;
    useConfigStore.setState({ llmProvider: "openai" });
    useSourcesStore.setState({ toggles: { library: true, tools: false } });
    await show(snapshot());
    fireEvent.click(screen.getByRole("button", { name: "Assist" }));
    expect(runUserAction).toHaveBeenCalledWith("Assist", "Why Rust?", expect.objectContaining({
      questionId: "s1", sources: expect.objectContaining({ library: true }),
    }));
    useConfigStore.setState({ llmProvider: provider });
  });

  it("say who asked when the backend tells it, by the name the person has now", async () => {
    showPeople("you", "them");
    addPeople("them:S1");
    addPeople("them:S2");
    await show(snapshot({ questions: [{ id: "s1", text: "Why Rust?", asked_ms: 1, speakerKey: "them:S1" }] }));
    fireEvent.click(screen.getByText("Why Rust?"));
    expect(screen.getByTestId("question-asker").textContent).toBe("Speaker 1 asked");
    act(() => changePerson("them:S1", { display_name: "Alice" }));
    expect(screen.getByTestId("question-asker").textContent).toBe("Alice asked");
    act(() => backend.queue?.(snapshot()));
    expect(screen.queryByTestId("question-asker")).toBeNull();
  });
});
