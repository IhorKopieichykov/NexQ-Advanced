import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { currentRequestId, isAnswering, isBusy, useStreamStore, RESPONSE_HISTORY_CAP } from "./streamStore";
import type { SourceActivity } from "../lib/types";

const T0 = 1_700_000_000_000;
const s = () => useStreamStore.getState();

const start = (requestId: string, mode = "Assist") => s().startStream(requestId, { mode: mode as never, model: "m", provider: "p" });

/** One full answer: pending → start → token → end. */
function answer(mode: string, text: string, requestId: string = crypto.randomUUID()) {
  s().setPending(mode, requestId);
  start(requestId, mode);
  s().appendToken(requestId, text);
  s().endStream(requestId, 10);
}

describe("streamStore: answers about picked transcript lines", () => {
  beforeEach(() => s().resetForMeeting());

  it("keeps what the request was about on its answer, and not on the next one", () => {
    const about = { segmentIds: ["a", "b"], count: 2 };
    s().setPending("Assist", "r1", undefined, about);
    start("r1");
    s().appendToken("r1", "Answer");
    s().endStream("r1", 10);
    expect(s().responseHistory[0].about).toEqual(about);

    answer("Assist", "Plain");
    expect(s().responseHistory[0].about).toBeUndefined();
  });
});

describe("streamStore: several answers at once", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(T0);
    s().resetForMeeting();
  });
  afterEach(() => vi.useRealTimers());

  it("keeps their words, phases and times apart", () => {
    s().setPending("Assist", "a", { library: true, tools: false });
    start("a");
    vi.setSystemTime(T0 + 100);
    start("b", "Recap");
    s().appendToken("b", "Second ");
    s().setThinking("a");
    vi.setSystemTime(T0 + 300);
    s().appendToken("a", "First ");
    s().appendToken("b", "answer");
    s().appendToken("a", "answer");

    expect(s().live).toMatchObject({
      a: { mode: "Assist", content: "First answer", startedAt: T0, firstTokenAt: T0 + 300, askedSources: { library: true } },
      b: { mode: "Recap", content: "Second answer", startedAt: T0 + 100, firstTokenAt: T0 + 100, askedSources: null },
    });
  });

  it("ends, stops and fails one of them without touching the others", () => {
    for (const id of ["ended", "stopped", "failed", "running"]) start(id);
    for (const id of ["ended", "stopped", "running"]) s().appendToken(id, `words of ${id}`);
    const before = s().live.running;

    s().endStream("ended", 5);
    s().endStream("stopped", 0);
    s().failStream("failed", "boom");

    expect(s().running).toEqual(["running"]);
    expect(s().live).toEqual({ running: before });
    expect(s().responseHistory.map((r) => [r.request_id, r.content])).toEqual([
      ["stopped", "words of stopped"],
      ["ended", "words of ended"],
    ]);
    expect(s().requests.filter((r) => r.error)).toEqual([expect.objectContaining({ requestId: "failed", error: "boom" })]);
  });

  it("keeps the list of running answers as it is while words arrive", () => {
    start("a");
    start("b");
    const { running } = s();
    s().appendToken("a", "words");
    expect(s().running).toBe(running);
  });

  it("names the first one started where there is room for one", () => {
    expect([currentRequestId(s()), isBusy(s()), isAnswering(s())]).toEqual([null, false, false]);
    s().setPending("Recap", "sent");
    expect([currentRequestId(s()), isBusy(s()), isAnswering(s())]).toEqual(["sent", true, false]);
    start("first");
    start("second");
    expect([currentRequestId(s()), isAnswering(s())]).toEqual(["first", true]);
    s().endStream("first", 1);
    expect(currentRequestId(s())).toBe("second");
  });

  it("does nothing for an answer that is not on its way", () => {
    start("a");
    const before = s();
    s().appendToken("gone", "late words");
    s().setThinking("gone");
    s().setSources("gone", []);
    s().endStream("gone", 5);
    s().failStream("gone", "boom");
    s().clearPending("gone");
    expect(s()).toBe(before);
  });
});

describe("streamStore", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(T0);
    s().resetForMeeting();
  });
  afterEach(() => vi.useRealTimers());

  it("walks the phases: sending → waiting → writing → done, with the times", () => {
    s().setPending("FollowUp", "r1");
    expect(s().live.r1).toMatchObject({ phase: "sending", startedAt: T0, mode: "FollowUp", firstTokenAt: null, meta: null });

    vi.setSystemTime(T0 + 400);
    const meta = { model: "haiku", provider: "Claude CLI", scopeLabel: "Last 5 min", newLines: 3, sessionKey: "live:m:fast" };
    s().startStream("r1", { mode: "FollowUp", ...meta });
    // From the click, not the start event.
    expect(s().live.r1).toMatchObject({ phase: "waiting", startedAt: T0, meta });

    s().setThinking("r1");
    expect(s().live.r1.phase).toBe("thinking");

    vi.setSystemTime(T0 + 600);
    s().appendToken("r1", "Hi");
    expect(s().live.r1).toMatchObject({ phase: "writing", firstTokenAt: T0 + 600 });
    vi.setSystemTime(T0 + 700);
    s().appendToken("r1", " there");
    s().setThinking("r1");
    expect(s().live.r1).toMatchObject({ phase: "writing", firstTokenAt: T0 + 600 });

    vi.setSystemTime(T0 + 1200);
    s().endStream("r1", 1100);
    expect(s()).toMatchObject({ running: [], live: {}, lastAnswer: { latencyMs: 1100, firstTokenMs: 600 } });
    expect(s().responseHistory[0]).toMatchObject({
      content: "Hi there",
      total_ms: 1200,
      first_token_ms: 600,
      scope_label: "Last 5 min",
    });
  });

  it("think-tag tokens read as thinking, not as first words", () => {
    start("r1");
    s().appendToken("r1", "<think>hmm");
    expect(s().live.r1).toMatchObject({ phase: "thinking", firstTokenAt: null });
    vi.setSystemTime(T0 + 50);
    s().appendToken("r1", "</think>Answer");
    expect(s().live.r1).toMatchObject({ phase: "writing", firstTokenAt: T0 + 50 });
  });

  it("a start without a pending click times from the start event", () => {
    vi.setSystemTime(T0 + 5);
    start("r1");
    expect(s().live.r1.startedAt).toBe(T0 + 5);
  });

  it("clearPending takes back its own request, and never one whose stream has started", () => {
    s().setPending("Assist", "r1");
    s().setPending("Assist", "r2");
    s().clearPending("r1");
    expect(s().running).toEqual(["r2"]);
    start("r2");
    s().clearPending("r2");
    expect(s().running).toEqual(["r2"]);
  });

  it("keeps every answer (newest first) up to the cap", () => {
    for (let i = 0; i < RESPONSE_HISTORY_CAP + 5; i++) answer("Assist", `a${i}`);
    expect(RESPONSE_HISTORY_CAP).toBe(100);
    expect(s().responseHistory).toHaveLength(100);
    expect(s().responseHistory[0].content).toBe(`a${RESPONSE_HISTORY_CAP + 4}`);
  });

  it("a stream stopped before any words is not kept", () => {
    start("r1");
    s().endStream("r1", 0);
    expect(s().responseHistory).toHaveLength(0);
  });

  it("keeps the words already shown when an answer fails", () => {
    start("failed");
    s().appendToken("failed", "Half an ans");
    s().failStream("failed", "boom");
    expect(s().responseHistory.map((r) => [r.request_id, r.content])).toEqual([["failed", "Half an ans"]]);
    expect(s().running).toEqual([]);
  });

  it("records every request once: a click when it is made, an automatic one when it starts", () => {
    s().setPending("Assist", "r1", undefined, undefined, { questionId: "q1", text: "Why?" });
    start("r1");
    s().failStream("r1", "boom");
    start("auto", "Recap");
    expect(s().requests).toEqual([
      expect.objectContaining({ requestId: "r1", mode: "Assist", questionId: "q1", text: "Why?", error: "boom" }),
      expect.objectContaining({ requestId: "auto", mode: "Recap" }),
    ]);
  });

  it("records user request times per mode and overall; meeting start resets everything", () => {
    s().recordUserRequest("FollowUp", T0 + 10);
    s().recordUserRequest("Recap", T0 + 20);
    expect(s().lastUserRequest).toEqual({ anyAt: T0 + 20, byMode: { FollowUp: T0 + 10, Recap: T0 + 20 } });

    answer("Assist", "x");
    start("still running");
    s().resetForMeeting();
    expect(s()).toMatchObject({
      running: [],
      live: {},
      lastAnswer: null,
      responseHistory: [],
      requests: [],
      lastUserRequest: { anyAt: null, byMode: {} },
    });
  });

  describe("activity lines and source chips", () => {
    const search = (label: string, path: string): SourceActivity => ({
      kind: "notes",
      label,
      chip: { kind: "notes", label: path.split("\\").pop()!, path },
    });
    const tool: SourceActivity = {
      kind: "tool",
      label: "Mira: person_brief",
      chip: { kind: "tool", label: "Mira: person_brief", path: null },
    };

    it("activity for another request is ignored; ours is listed and its chips are kept on the saved response", () => {
      s().setPending("Assist", "mine");
      start("mine");
      s().addActivity("someone-else", search("Reading Other.md", "D:\\V\\Other.md"));
      s().addActivity("mine", search("Searching notes for 'Dana'", "D:\\V\\Dana.md"));
      s().addActivity("mine", tool);
      s().addActivity("mine", search("Reading Dana.md", "D:\\V\\Dana.md"));
      expect(s().live.mine.activity.map((a) => a.label)).toEqual([
        "Searching notes for 'Dana'",
        "Mira: person_brief",
        "Reading Dana.md",
      ]);
      s().appendToken("mine", "Dana owns it.");
      s().endStream("mine", 5);
      expect(s().responseHistory[0].source_chips).toEqual([
        { kind: "notes", label: "Dana.md", path: "D:\\V\\Dana.md" },
        { kind: "tool", label: "Mira: person_brief", path: null },
      ]);
    });

    it("a chip-only activity adds the chip but no line, and a line without one leaves no chip", () => {
      s().setPending("Assist", "r9");
      start("r9");
      // The call started: a line, no chip yet (it may still be denied).
      s().addActivity("r9", { kind: "tool", label: "Mira: add_task", chip: null });
      expect(s().live.r9.chips).toEqual([]);
      // A call that worked: its chip arrives on its own.
      s().addActivity("r9", { kind: "tool", label: "Mira: person_brief", chip: tool.chip, chip_only: true });
      expect(s().live.r9.activity.map((a) => a.label)).toEqual(["Mira: add_task"]);
      expect(s().live.r9.chips).toEqual([tool.chip]);
    });

    it("activity that arrives before its request is known is held by request id and shown once it starts", () => {
      s().addActivity("r1", { kind: "notice", label: "Mira did not start, so its tools are not available", chip: null });
      s().addActivity("r1", search("Reading Dana.md", "D:\\V\\Dana.md"));
      s().addActivity("r2", tool); // another request's: must not leak into r1

      start("r1");
      expect(s().live.r1.notices).toEqual(["Mira did not start, so its tools are not available"]);
      expect(s().live.r1.activity.map((a) => a.label)).toEqual(["Reading Dana.md"]);
      start("r2");
      expect(s().live.r2.activity.map((a) => a.label)).toEqual(["Mira: person_brief"]);
    });

    it("a notice is a quiet line, not an activity line, and has no chip; it is kept with the answer", () => {
      s().setPending("Assist", "r1");
      start("r1");
      s().addActivity("r1", { kind: "notice", label: "Your notes were not used.", chip: null });
      s().addActivity("r1", { kind: "notice", label: "Your notes were not used.", chip: null });
      expect(s().live.r1.activity).toEqual([]);
      expect(s().live.r1.notices).toEqual(["Your notes were not used."]);
      s().appendToken("r1", "answer");
      s().endStream("r1", 5);
      expect(s().responseHistory[0].source_notices).toEqual(["Your notes were not used."]);
      expect(s().responseHistory[0].source_chips).toBeUndefined();
    });

    it("the same note read twice is one chip, and the next request starts clean", () => {
      s().setPending("Assist", "r1");
      start("r1");
      s().addActivity("r1", search("Reading Dana.md", "D:\\V\\Dana.md"));
      s().addActivity("r1", search("Reading Dana.md", "D:\\V\\Dana.md"));
      expect(s().live.r1.chips).toHaveLength(1);
      s().appendToken("r1", "x");
      s().endStream("r1", 1);

      s().setPending("Assist", "r2");
      expect(s().live.r2.activity).toEqual([]);
      expect(s().live.r2.chips).toEqual([]);
      expect(s().live.r2.notices).toEqual([]);
    });

    it("an answer that used no sources has no chips or notices", () => {
      answer("Assist", "plain");
      expect(s().responseHistory[0].source_chips).toBeUndefined();
      expect(s().responseHistory[0].source_notices).toBeUndefined();
    });

    it("an activity line without a request id is ignored", () => {
      s().setPending("Assist", "r1");
      start("r1");
      s().addActivity(null, tool);
      expect(s().live.r1.activity).toEqual([]);
    });
  });
});
