import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({ get: async () => undefined, set: async () => {}, onKeyChange: async () => () => {} }),
}));

import { AIResponsePanel } from "./AIResponsePanel";
import { useStreamStore } from "../stores/streamStore";
import { useQuestionStore } from "../stores/questionStore";
import * as selection from "../lib/transcriptSelection";

const openSourceFile = vi.hoisted(() => vi.fn());
const cancelGeneration = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/ipc")>()),
  openSourceFile: (...args: unknown[]) => openSourceFile(...args),
  cancelGeneration,
}));

const T0 = 1_700_000_000_000;
const s = () => useStreamStore.getState();

/** Lets the feed arrive: the cards before an answer close only then. */
const arrive = () => act(() => new Promise<void>((done) => setTimeout(done, 200)));

/** Starts and finishes an answer as the backend does: in separate updates, so the card is seen running. */
function answer(mode: string, text: string, about?: { segmentIds: string[]; count: number }) {
  const id = crypto.randomUUID();
  act(() => {
    s().setPending(mode, id, undefined, about);
    s().startStream(mode as never, "haiku", "Claude CLI", { requestId: id });
  });
  act(() => {
    s().appendToken(text);
    s().endStream(5);
  });
}

const cards = () => screen.getAllByRole("article");
const header = (card: HTMLElement) => card.querySelector("header")!;

describe("AIResponsePanel", () => {
  beforeEach(() => {
    s().resetForMeeting();
    useQuestionStore.getState().clear();
  });
  afterEach(() => vi.useRealTimers());

  it("says what an answer was about, and the chip takes you back to those lines", async () => {
    const reveal = vi.spyOn(selection, "revealSelection").mockReturnValue(true);
    render(<AIResponsePanel />);
    answer("Assist", "About those", { segmentIds: ["a", "b", "c"], count: 3 });
    const chip = screen.getByRole("button", { name: "About 3 selected lines" });
    fireEvent.click(chip);
    expect(reveal).toHaveBeenCalledWith(["a", "b", "c"]);
    // an ordinary answer has no chip
    answer("Assist", "plain");
    await arrive();
    // the card before it closed when this one was asked for
    expect(screen.queryByRole("button", { name: /^About / })).toBeNull();
    reveal.mockRestore();
  });

  it("the chip says 'line' for one", () => {
    render(<AIResponsePanel />);
    answer("Assist", "x", { segmentIds: ["a"], count: 1 });
    expect(screen.getByRole("button", { name: "About 1 selected line" })).toBeTruthy();
  });

  it("an answer never loads a remote image", () => {
    const { container } = render(<AIResponsePanel />);
    answer("Assist", "Look ![x](https://evil.test/p.png?d=1) here");
    expect(container.querySelector("img")).toBeNull();
    expect(container.textContent).toContain("[Image: x]");
  });

  it("shows one card per action, newest last, and opens the one being answered", () => {
    render(<AIResponsePanel />);
    answer("Assist", "first");
    answer("Shorten", "second");
    expect(cards().map((c) => header(c).textContent)).toEqual(["AssistAnswered", "ShortAnswered"]);
    expect(screen.getByText("second")).toBeInTheDocument();
  });

  it("a click on the header closes and opens a card", () => {
    render(<AIResponsePanel />);
    answer("Assist", "words");
    fireEvent.click(header(cards()[0]));
    expect(screen.queryByText("words")).toBeNull();
    fireEvent.click(header(cards()[0]));
    expect(screen.getByText("words")).toBeInTheDocument();
  });

  it("an Ask card is titled with what was asked", () => {
    render(<AIResponsePanel />);
    act(() => s().setPending("AskQuestion", "r1", undefined, undefined, { text: "What is CAP?" }));
    expect(header(cards()[0]).textContent).toContain("What is CAP?");
  });

  it("keeps the earlier answer when a retry fails, and switches between attempts", () => {
    useQuestionStore.getState().addQuestion(
      { text: "Why?", confidence: 1, timestamp_ms: 0, source: "Them" }, "seg",
    );
    const questionId = useQuestionStore.getState().questions[0].id;
    const finish = (request_id: string, status: "Answered" | "Failed") => useQuestionStore.getState().addAnswer({
      meeting_id: "m", question_id: questionId, request_id, automatic: false, status,
      error: status === "Failed" ? { code: "", params: {}, message: "Connection failed" } : null,
    });
    render(<AIResponsePanel />);
    act(() => {
      s().setPending("Assist", "r1", undefined, undefined, { questionId });
      s().startStream("Assist", "m", "p", { requestId: "r1" });
      s().appendToken("Because");
      s().endStream(5);
      finish("r1", "Answered");
      finish("r2", "Failed");
    });
    expect(cards()).toHaveLength(1);
    fireEvent.click(header(cards()[0]));
    expect(screen.getByText("Because")).toBeInTheDocument();
    expect(screen.getByText(/Connection failed/)).toBeInTheDocument();
    expect(screen.getByText("1/2")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Next attempt" }));
    expect(screen.queryByText("Because")).toBeNull();
  });

  it("keeps the order of questions found in the same moment", () => {
    vi.useFakeTimers();
    for (const [segment, text] of [["a", "First?"], ["b", "Second?"]]) {
      useQuestionStore.getState().addQuestion({ text, confidence: 1, timestamp_ms: 0, source: "Them" }, segment);
    }
    render(<AIResponsePanel />);
    expect(cards().map((c) => header(c).textContent)).toEqual(["First?", "Second?"]);
  });

  it("stops the answer from its card", () => {
    render(<AIResponsePanel />);
    act(() => {
      s().setPending("Recap", "r1");
      s().startStream("Recap", "m", "p", { requestId: "r1" });
    });
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(cancelGeneration).toHaveBeenCalledWith("r1");
  });

  it("while waiting: phase, model, scope, lines sent and a live timer; then the timing", () => {
    vi.useFakeTimers();
    vi.setSystemTime(T0);
    render(<AIResponsePanel />);

    act(() => s().setPending("FollowUp", "r1"));
    expect(screen.getByText("Sending…")).toBeInTheDocument();
    expect(screen.getAllByText("F/U")).toHaveLength(2);

    act(() => {
      vi.advanceTimersByTime(300);
      s().startStream("FollowUp", "haiku", "Claude CLI", {
        requestId: "r1",
        scopeLabel: "Last 5 min",
        newLines: 0,
        sessionKey: "live:m:fast",
      });
    });
    expect(screen.getByText("Waiting for the first words…")).toBeInTheDocument();
    expect(screen.getByText("haiku · Claude CLI · Last 5 min · no new transcript since last answer")).toBeInTheDocument();
    expect(screen.getByText("0.3 s")).toBeInTheDocument();

    act(() => s().setPhase("thinking"));
    expect(screen.getByText("Thinking…")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(300);
      s().appendToken("Hello");
    });
    expect(screen.getByText("Writing…")).toBeInTheDocument();
    expect(screen.getByText("Hello")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(600);
      s().endStream(1000);
    });
    expect(screen.queryByText("Writing…")).toBeNull();
    expect(screen.getByText("Last 5 min · 1.2 s · first words 0.6 s")).toBeInTheDocument();
  });

  it("shows activity lines while streaming and chips after; a notes chip opens the file", async () => {
    openSourceFile.mockResolvedValue(undefined);
    render(<AIResponsePanel />);
    act(() => {
      s().setPending("Assist", "r1", { library: true, tools: false });
      s().startStream("Assist", "m", "Claude CLI", { requestId: "r1" });
      s().addActivity("r1", {
        kind: "notes",
        label: "Searching notes for 'Dana'",
        chip: { kind: "notes", label: "Dana.md", path: "D:\\V\\Dana.md" },
      });
      s().appendToken("Dana owns it.");
    });
    expect(screen.getByText("Searching notes for 'Dana'")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Dana\.md/ })).toBeNull();

    act(() => s().endStream(5));
    expect(screen.queryByText("Searching notes for 'Dana'")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /Dana\.md/ }));
    expect(openSourceFile).toHaveBeenCalledWith("D:\\V\\Dana.md");
  });

  it("a sources-failure notice shows above the answer, while it streams and after", () => {
    render(<AIResponsePanel />);
    act(() => {
      s().setPending("Assist", "r2");
      // Before llm_stream_start, as the backend sends it.
      s().addActivity("r2", { kind: "notice", label: "Your sources were not used: Mira did not start.", chip: null });
      s().startStream("Assist", "m", "Claude CLI", { requestId: "r2" });
      s().appendToken("Answer text");
    });
    const notice = screen.getByText("Your sources were not used: Mira did not start.");
    const text = screen.getByText("Answer text");
    expect(notice.compareDocumentPosition(text) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    act(() => s().endStream(5));
    expect(screen.getByText("Your sources were not used: Mira did not start.")).toBeInTheDocument();
  });

  it("an answer without sources shows no chip row", () => {
    render(<AIResponsePanel />);
    answer("Assist", "plain answer");
    expect(screen.queryByLabelText("Sources used")).toBeNull();
  });

  it("offers a queued answer while a long one is read, and then shows it alone", async () => {
    // jsdom has no layout: a list 100 px tall, the first card running past it.
    const rect = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      if (this.getAttribute("role") === "feed") return { top: 0, bottom: 100 } as DOMRect;
      const first = this === screen.queryAllByRole("article")[0];
      return { top: first ? 0 : 310, bottom: first ? 300 : 350 } as DOMRect;
    });
    render(<AIResponsePanel />);
    answer("Assist", "long one");
    useQuestionStore.getState().addQuestion({ text: "Next?", confidence: 1, timestamp_ms: 0, source: "Them" }, "seg");
    const questionId = useQuestionStore.getState().questions[0].id;
    act(() => {
      useQuestionStore.setState({
        queue: { meeting_id: "m", questions: [], active: { question_id: questionId, request_id: "q1", automatic: true } },
      });
      s().startStream("Assist", "m", "p", { requestId: "q1" });
    });
    act(() => s().appendToken("queued words"));
    expect(screen.getByText("long one")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "1 new answer" }));
    await arrive();
    expect(screen.queryByText("long one")).toBeNull();
    expect(screen.getByText("queued words")).toBeInTheDocument();
    rect.mockRestore();
  });

  it("the empty state names the key that runs Assist now", async () => {
    const { useConfigStore } = await import("../stores/configStore");
    render(<AIResponsePanel />);
    expect(screen.getByText("Space").tagName).toBe("KBD");
    act(() => useConfigStore.getState().setHotkeys({ ...useConfigStore.getState().hotkeys, mode_assist: "Q" }));
    expect(screen.getByText("Q").tagName).toBe("KBD");
    act(() => useConfigStore.getState().setHotkeys({ ...useConfigStore.getState().hotkeys, mode_assist: "Space" }));
  });
});
