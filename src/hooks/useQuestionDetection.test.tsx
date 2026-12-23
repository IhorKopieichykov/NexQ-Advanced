import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// Transcript event handlers the hook subscribes, so a test can send lines.
const listeners = vi.hoisted(() => ({
  update: [] as Array<(e: { segment: unknown }) => void>,
  final: [] as Array<(e: { segment: unknown }) => void>,
}));
vi.mock("../lib/events", () => {
  const subscribe = (list: Array<(e: { segment: unknown }) => void>) => (h: (e: { segment: unknown }) => void) => {
    list.push(h);
    return Promise.resolve(() => { list.splice(list.indexOf(h), 1); });
  };
  return {
    onLiveQuestionQueue: () => Promise.resolve(() => {}),
    onLiveAnswerFinished: () => Promise.resolve(() => {}),
    onQuestionDetected: () => Promise.resolve(() => {}),
    onTranscriptUpdate: subscribe(listeners.update),
    onTranscriptFinal: subscribe(listeners.final),
  };
});
vi.mock("../lib/userAction", () => ({ runUserAction: vi.fn(() => Promise.resolve()), actionLabel: () => "Assist" }));
vi.mock("../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/ipc")>()),
  dismissLiveQuestion: vi.fn(() => Promise.resolve()),
  enqueueLiveQuestion: vi.fn(() => Promise.resolve()),
  setLiveQuestionAuto: vi.fn(() => Promise.resolve()),
}));

import { AIResponsePanel } from "../overlay/AIResponsePanel";
import { useQuestionDetection } from "./useQuestionDetection";
import { AUTO_TRIGGER_DELAY_MS, lastSentence, looksLikeQuestion } from "../lib/questionText";
import { runUserAction } from "../lib/userAction";
import { dismissLiveQuestion, enqueueLiveQuestion, setLiveQuestionAuto } from "../lib/ipc";
import { useStreamStore } from "../stores/streamStore";
import { useAIActionsStore } from "../stores/aiActionsStore";
import { useQuestionStore } from "../stores/questionStore";
import { useConfigStore } from "../stores/configStore";
import { DEFAULT_SOURCES_CONFIG, useSourcesStore } from "../stores/sourcesStore";
import { useMeetingStore } from "../stores/meetingStore";
import { useTranscriptStore } from "../stores/transcriptStore";
import { useSpeakerStore } from "../stores/speakerStore";
import type { GlobalDefaults, TranscriptSegment, TurnSignal } from "../lib/types";

const seg = (text: string, is_final = true): TranscriptSegment =>
  ({ id: "them_1", text, speaker: "Them", timestamp_ms: 1, is_final, confidence: 1 }) as TranscriptSegment;

function setDefaults(defaults: Partial<GlobalDefaults>) {
  const { configs } = useAIActionsStore.getState();
  useAIActionsStore.setState({ configs: { ...configs, globalDefaults: { ...configs.globalDefaults, ...defaults } } });
}

const setAutoTrigger = (on: boolean) => setDefaults({ autoTrigger: on });

beforeEach(() => {
  useMeetingStore.setState({ activeMeeting: { id: "meeting" } as never });
  setDefaults({ questionDetection: true, autoTrigger: false });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.mocked(runUserAction).mockReset().mockImplementation(() => Promise.resolve());
  vi.mocked(dismissLiveQuestion).mockClear();
  vi.mocked(enqueueLiveQuestion).mockClear();
  vi.mocked(setLiveQuestionAuto).mockClear();
  useMeetingStore.setState({ activeMeeting: null });
  useTranscriptStore.setState({ segments: [] });
  useQuestionStore.getState().clear();
  useStreamStore.getState().resetForMeeting();
  listeners.update.length = 0;
  listeners.final.length = 0;
});

/** A line from the other party carrying a provider turn signal. */
const turnLine = (text: string, turn: TurnSignal, id = "them_t1"): TranscriptSegment =>
  ({ id, text, speaker: "Them", timestamp_ms: 1, is_final: turn === "end", confidence: 1, turn }) as TranscriptSegment;

/** Delivers a line as the transcript events do (store first, as useTranscript does). */
function send(line: TranscriptSegment) {
  act(() => {
    if (line.is_final) useTranscriptStore.setState({ segments: [line] });
    for (const h of [...(line.is_final ? listeners.final : listeners.update)]) h({ segment: line });
  });
}

/** Lets queued Auto-Answer steps (and their stops) finish. */
async function settle() {
  for (let i = 0; i < 6; i++) await act(async () => { await vi.advanceTimersByTimeAsync(0); });
}

const enqueued = () => vi.mocked(enqueueLiveQuestion).mock.calls.map((call) => call[2]);

function Detector({ panel = true }: { panel?: boolean }) {
  useQuestionDetection("meeting");
  return panel ? <AIResponsePanel /> : null;
}

describe("live question queue", () => {
  it("sends independent turn questions to Rust immediately without cancelling the first", async () => {
    vi.useFakeTimers();
    setAutoTrigger(true);
    render(<Detector />);
    send(turnLine("Why use Postgres?", "end", "first"));
    send(turnLine("How do you handle retries?", "end", "second"));
    send(turnLine("How do you handle retries?", "end", "second"));
    await settle();
    expect(enqueued()).toEqual(["Why use Postgres?", "How do you handle retries?"]);
    expect(dismissLiveQuestion).not.toHaveBeenCalled();
    expect(runUserAction).not.toHaveBeenCalled();
  });

  it("withdraws only the early question for the explicitly resumed line", async () => {
    vi.useFakeTimers();
    setAutoTrigger(true);
    render(<Detector />);
    send(turnLine("How would you store it?", "eager_end"));
    send(turnLine("Who owns it?", "end", "independent"));
    send(turnLine("How would you store it if it changes?", "resumed"));
    send(turnLine("How would you store it if it changes?", "end"));
    await settle();
    const firstId = vi.mocked(enqueueLiveQuestion).mock.calls[0][1];
    expect(enqueued()).toEqual(["How would you store it?", "Who owns it?", "How would you store it if it changes?"]);
    expect(dismissLiveQuestion).toHaveBeenCalledExactlyOnceWith("meeting", firstId, true);
  });

  it("keeps the existing quiet wait and queues a new final question without a withdrawal", async () => {
    vi.useFakeTimers();
    setAutoTrigger(true);
    render(<Detector />);
    send(seg("What would you do first?"));
    await act(async () => { await vi.advanceTimersByTimeAsync(AUTO_TRIGGER_DELAY_MS - 1); });
    expect(enqueued()).toEqual([]);
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    send(seg("What would you do next?"));
    await act(async () => { await vi.advanceTimersByTimeAsync(AUTO_TRIGGER_DELAY_MS); });
    expect(enqueued()).toEqual(["What would you do first?", "What would you do next?"]);
    expect(dismissLiveQuestion).not.toHaveBeenCalled();
  });

  it("admits several final questions in order after the same quiet wait", async () => {
    vi.useFakeTimers();
    setAutoTrigger(true);
    render(<Detector />);
    const first = { ...seg("What would you do first?"), id: "first" };
    const second = { ...seg("What would you do next?"), id: "second" };
    act(() => useTranscriptStore.setState({ segments: [first, second] }));
    expect(enqueued()).toEqual([]);
    await act(async () => { await vi.advanceTimersByTimeAsync(AUTO_TRIGGER_DELAY_MS); });
    expect(enqueued()).toEqual(["What would you do first?", "What would you do next?"]);
  });

  it("sends nothing before the first enable, then keeps detecting while paused with the panel hidden", async () => {
    vi.useFakeTimers();
    setAutoTrigger(false);
    const view = render(<Detector />);
    send(turnLine("Why use Postgres?", "end", "initially-off"));
    await settle();
    expect(enqueued()).toEqual([]);
    expect(screen.getByText("Why use Postgres?")).toBeTruthy();

    act(() => setAutoTrigger(true));
    send(turnLine("What is the first table?", "end", "started"));
    act(() => setAutoTrigger(false));
    view.rerender(<Detector panel={false} />);
    send(turnLine("What is the next table?", "end", "paused"));
    await settle();
    expect(enqueued()).toEqual(["What is the first table?", "What is the next table?"]);
    expect(setLiveQuestionAuto).toHaveBeenLastCalledWith("meeting", false);
  });

  it("leaves the questions found while paused to the user when Auto-Answer is on again", async () => {
    vi.useFakeTimers();
    setAutoTrigger(true);
    render(<Detector />);
    act(() => setAutoTrigger(false));
    send(seg("What would you do first?"));
    act(() => setAutoTrigger(true));
    await act(async () => { await vi.advanceTimersByTimeAsync(AUTO_TRIGGER_DELAY_MS); });
    expect(enqueued()).toEqual([]);

    fireEvent.click(screen.getByRole("button", { name: "Add to queue" }));
    expect(enqueueLiveQuestion).toHaveBeenCalledExactlyOnceWith(
      "meeting", expect.any(String), "What would you do first?", expect.anything(), true,
    );
  });

  it("keeps every question of a growing line, replacing only a longer form of one", () => {
    render(<Detector />);
    act(() => useTranscriptStore.setState({ segments: [seg("How would you")] }));
    act(() => useTranscriptStore.setState({ segments: [seg("How would you store it?")] }));
    act(() => useTranscriptStore.setState({ segments: [seg("How would you store it? Who owns it?")] }));
    expect(useQuestionStore.getState().questions.map((q) => q.text)).toEqual(["Who owns it?", "How would you store it?"]);
  });

  it("shows how the last attempt ended and lets a failed question be queued again", async () => {
    vi.useFakeTimers();
    setAutoTrigger(true);
    render(<Detector />);
    send(turnLine("Why use Postgres?", "end"));
    await settle();
    const id = vi.mocked(enqueueLiveQuestion).mock.calls[0][1];
    act(() => useQuestionStore.getState().addAnswer({
      meeting_id: "meeting", question_id: id, request_id: "r1", automatic: true,
      status: "Failed", error: { code: "", params: {}, message: "Connection failed" },
    }));
    fireEvent.click(screen.getByText("Why use Postgres?"));
    expect(screen.getByText(/Connection failed/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Add to queue" }));
    expect(enqueueLiveQuestion).toHaveBeenLastCalledWith("meeting", id, "Why use Postgres?", expect.anything(), true);
  });

  it("uses the queue's state and sends the existing question id for a manual pick or removal", async () => {
    vi.useFakeTimers();
    setAutoTrigger(true);
    render(<Detector />);
    send(turnLine("Why use Postgres?", "end"));
    await settle();
    const id = vi.mocked(enqueueLiveQuestion).mock.calls[0][1];
    act(() => useQuestionStore.getState().setQueue({
      meeting_id: "meeting",
      questions: [{ question_id: id, text: "Why use Postgres?" }],
      active: null,
    }));
    expect(screen.getByText("Queued · 1")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Assist" }));
    expect(runUserAction).toHaveBeenCalledWith("Assist", "Why use Postgres?", expect.objectContaining({ questionId: id }));
    fireEvent.click(screen.getByRole("button", { name: "Remove from queue" }));
    expect(dismissLiveQuestion).toHaveBeenCalledWith("meeting", id);
    // The question stays on the list after it left the queue.
    expect(screen.getByText("Why use Postgres?")).toBeTruthy();
    send(turnLine("Why use Postgres?", "end"));
    await settle();
    expect(enqueued()).toEqual(["Why use Postgres?"]);
  });
});

describe("question detection", () => {
  it("checks the newest sentence of a line", () => {
    expect(lastSentence("So here's the situation. What would you do?")).toBe("What would you do?");
    expect(looksLikeQuestion(lastSentence("We run preview days. How many do you run"))).toBe(true);
  });

  it("finds Chinese and Japanese questions", () => {
    expect(lastSentence("今天讨论进度。计划完成了吗？")).toBe("计划完成了吗？");
    expect(lastSentence("ありがとうございます。\n準備できましたか")).toBe("準備できましたか");
    for (const q of ["计划完成了？", "准备好了吗", "你的计划呢", "這個問題怎麼解決", "准备什么时候发布", "いつ始めますか。", "一緒に行きませんか"]) {
      expect(looksLikeQuestion(q), q).toBe(true);
    }
    for (const s of ["会议结束了。", "我们开始吧", "没什么问题", "无论如何都要按时完成", "会議は終了しました。", "とても静か", "コーヒーとか"]) {
      expect(looksLikeQuestion(s), s).toBe(false);
    }
  });

  it("ignores a bare tag, which leaves nothing to answer", () => {
    for (const tag of ["Right?", "right", "Okay?", "Yeah, right?", "So, right?", "You know?", "Isn't it?", "Really?"]) {
      expect(looksLikeQuestion(tag), tag).toBe(false);
    }
    for (const q of ["Why?", "Is that right?", "Right now?", "And you?", "Can you start?"]) {
      expect(looksLikeQuestion(q), q).toBe(true);
    }
  });

  it("looks past a trailing tag for the question before it", () => {
    expect(lastSentence("Is that what you were thinking about? Right?")).toBe("Is that what you were thinking about?");
    expect(lastSentence("Can something change? Okay? Yeah, right?")).toBe("Can something change?");
    expect(lastSentence("Right?")).toBe("Right?");
  });

  it("finds a question a line gains after its first final", () => {
    useTranscriptStore.setState({ segments: [seg("So here's the situation.")] });
    render(<Detector />);
    expect(screen.queryByText(/What would you do/)).toBeNull();

    act(() => useTranscriptStore.setState({ segments: [seg("So here's the situation. What would you do?")] }));
    expect(screen.getByText(/What would you do\?/)).toBeTruthy();
  });
});

describe("Personal sources and automatic answers", () => {
  const providerBefore = useConfigStore.getState().llmProvider;

  /** Claude subscription, a notes folder and a ready tool, both pills on. */
  function bothPillsOn() {
    useConfigStore.setState({ llmProvider: "claude_cli" });
    useSourcesStore.setState({
      config: {
        ...DEFAULT_SOURCES_CONFIG,
        notes_folders: [{ id: "f1", label: "Vault", path: "D:\Vault", enabled: true }],
        mcp_servers: [
          {
            id: "s1", key: "mira", label: "Mira", enabled: true, needs_sign_in: false, env: [],
            transport: { type: "stdio", command: "node", args: [] },
            tools: [{ name: "person_brief", full_name: "mcp__mira__person_brief", allowed: true }],
            last_check: { ok: true, tool_count: 1, error: null, checked_at_ms: 1 },
          },
        ],
      },
      toggles: { library: true, tools: true },
    });
  }

  afterEach(() => {
    useConfigStore.setState({ llmProvider: providerBefore });
    useSourcesStore.setState({ config: DEFAULT_SOURCES_CONFIG, toggles: { library: false, tools: false } });
  });

  it("Auto-Answer never sends manual sources, even with both pills on", async () => {
    vi.useFakeTimers();
    setAutoTrigger(true);
    bothPillsOn();
    render(<Detector />);
    send(turnLine("Why use Postgres?", "end"));
    await settle();
    expect(enqueueLiveQuestion).toHaveBeenCalledWith("meeting", expect.any(String), "Why use Postgres?", expect.not.objectContaining({ sources: expect.anything() }), false);
  });

  it("asking from a question card sends the current manual source choices", async () => {
    bothPillsOn();
    render(<Detector />);
    send(seg("What would you do first?"));
    fireEvent.click(screen.getByRole("button", { name: "Assist" }));
    expect(runUserAction).toHaveBeenCalledWith("Assist", "What would you do first?", expect.objectContaining({
      questionId: expect.any(String), sources: expect.objectContaining({ library: true }),
    }));
  });
});

describe("who asked", () => {
  const onlineLine = (id: string, text: string, tag: string): TranscriptSegment =>
    ({ id, text, speaker: "Them", speaker_id: "them", speaker_tag: tag, timestamp_ms: 1, is_final: true, confidence: 1 }) as TranscriptSegment;

  function twoRemotePeople() {
    const speakers = useSpeakerStore.getState();
    speakers.initForOnline();
    speakers.ensureRemoteSpeaker("S1");
    speakers.ensureRemoteSpeaker("S2");
  }

  afterEach(() => {
    useSpeakerStore.getState().reset();
    useTranscriptStore.setState({ segments: [] });
  });

  it("shows 'Alice asked' with the full question, and follows a rename made after the question", () => {
    twoRemotePeople();
    useSpeakerStore.getState().renameSpeaker("them:S1", "Alice");
    const long = "Could you walk us through how you would design the retry policy for the payment service when the upstream provider is slow?";
    render(<Detector />);
    act(() => { useTranscriptStore.setState({ segments: [onlineLine("l1", long, "S1")] }); });
    fireEvent.click(screen.getByText(long));
    expect(screen.getByTestId("question-asker").textContent).toBe("Alice asked");
    // the whole question is on the card, not cut
    expect(screen.getByText(new RegExp(long.slice(0, 40)))).toBeTruthy();
    expect(screen.getByText(/retry policy for the payment service when the upstream provider is slow\?/)).toBeTruthy();
    act(() => { useSpeakerStore.getState().renameSpeaker("them:S1", "Alice Chen"); });
    expect(screen.getByTestId("question-asker").textContent).toBe("Alice Chen asked");
  });

  it("a name given after an unnamed question was asked shows up on the same card", () => {
    twoRemotePeople();
    render(<Detector />);
    act(() => { useTranscriptStore.setState({ segments: [onlineLine("l1", "What is your notice period?", "S2")] }); });
    fireEvent.click(screen.getByText("What is your notice period?"));
    expect(screen.getByTestId("question-asker").textContent).toBe("Speaker 2 asked");
    act(() => { useSpeakerStore.getState().renameSpeaker("them:S2", "Bob"); });
    expect(screen.getByTestId("question-asker").textContent).toBe("Bob asked");
  });

  it("says nothing extra when the other side is one unnamed voice", () => {
    useSpeakerStore.getState().initForOnline();
    useSpeakerStore.getState().ensureRemoteSpeaker("S1");
    render(<Detector />);
    act(() => { useTranscriptStore.setState({ segments: [onlineLine("l1", "What is your notice period?", "S1")] }); });
    expect(screen.getByText(/What is your notice period\?/)).toBeTruthy();
    expect(screen.queryByTestId("question-asker")).toBeNull();
  });

  it("an in-person question belongs to the diarized person who asked", () => {
    useSpeakerStore.getState().initForInPerson(true);
    useSpeakerStore.getState().addSpeaker("speaker_0");
    useSpeakerStore.getState().addSpeaker("speaker_1");
    useSpeakerStore.getState().renameSpeaker("speaker_1", "Carol");
    render(<Detector />);
    act(() => {
      useTranscriptStore.setState({
        segments: [{ id: "l1", text: "How big is the team?", speaker: "Them", speaker_id: "speaker_1", timestamp_ms: 1, is_final: true, confidence: 1 } as TranscriptSegment],
      });
    });
    fireEvent.click(screen.getByText("How big is the team?"));
    expect(screen.getByTestId("question-asker").textContent).toBe("Carol asked");
  });

  it("the question remembers the speaker, not the name", () => {
    twoRemotePeople();
    useSpeakerStore.getState().renameSpeaker("them:S2", "Bob");
    render(<Detector />);
    act(() => { useTranscriptStore.setState({ segments: [onlineLine("l1", "What is your notice period?", "S2")] }); });
    expect(useQuestionStore.getState().questions[0]).toMatchObject({ speakerKey: "them:S2" });
    expect(JSON.stringify(useQuestionStore.getState().questions[0])).not.toContain("Bob");
  });

  it("an Auto-Answer turn line carries its speaker too", async () => {
    vi.useFakeTimers();
    setAutoTrigger(true);
    twoRemotePeople();
    const line = { ...turnLine("What would you do first?", "end"), speaker_id: "them", speaker_tag: "S1" } as TranscriptSegment;
    render(<Detector />);
    send(line);
    await settle();
    expect(useQuestionStore.getState().questions[0]).toMatchObject({ speakerKey: "them:S1" });
  });
});
