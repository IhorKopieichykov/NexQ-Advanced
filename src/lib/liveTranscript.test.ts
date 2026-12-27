import { describe, expect, it, vi } from "vitest";
import { loadFixture } from "../contracts/loadFixture";
import { editLiveTranscript, followLiveTranscript } from "./liveTranscript";
import type { LiveTranscriptEdit, LiveTranscriptUpdate } from "./types";

const ipc = vi.hoisted(() => ({ editLiveTranscript: vi.fn(async (_meetingId: string, _edit: unknown) => {}) }));
vi.mock("./ipc", () => ipc);

const change = (seq: number, over: Partial<LiveTranscriptUpdate> = {}): LiveTranscriptUpdate => ({
  meeting_id: "m", seq, full: false, lines: [], removed: [], ...over,
});

/** A backend whose answer to "everything" the test gives, and a window that follows it. */
async function follow() {
  let send = (_: LiveTranscriptUpdate) => {};
  const answers: Array<(all: LiveTranscriptUpdate | null) => void> = [];
  const unlisten = vi.fn();
  const applied: string[] = [];
  const stop = followLiveTranscript(
    "m",
    {
      getAll: () => new Promise((resolve) => answers.push(resolve)),
      listen: async (handler) => {
        send = handler;
        return unlisten;
      },
    },
    (u) => applied.push(`${u.full ? "all " : ""}${u.seq}`),
  );
  await vi.waitFor(() => expect(answers).toHaveLength(1));
  const answer = async (seq: number) => {
    answers.shift()!(change(seq, { full: true }));
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve));
  };
  return { send: (u: LiveTranscriptUpdate) => send(u), answer, answers, applied, stop, unlisten };
}

describe("following the backend's transcript", () => {
  it("takes everything once, then each change in order, and none twice", async () => {
    const window = await follow();
    await window.answer(4);
    for (const seq of [3, 4, 5, 6, 6]) window.send(change(seq));
    expect(window.applied).toEqual(["all 4", "5", "6"]);
  });

  it("asks for everything again when a change was missed, also one that came while loading", async () => {
    const window = await follow();
    window.send(change(3));
    await window.answer(2);
    // Change 3 was heard but is not in what came.
    expect(window.answers).toHaveLength(1);
    await window.answer(3);
    window.send(change(5));
    await window.answer(5);
    window.send(change(6));
    expect(window.applied).toEqual(["all 2", "all 3", "all 5", "6"]);
    expect(window.answers).toHaveLength(0);
  });

  it("ignores another meeting, and everything once stopped", async () => {
    const window = await follow();
    await window.answer(1);
    window.send(change(2, { meeting_id: "other" }));
    window.stop();
    window.send(change(2));
    expect(window.applied).toEqual(["all 1"]);
    await vi.waitFor(() => expect(window.unlisten).toHaveBeenCalled());
  });

  it("sends an edit for the meeting on screen when it was made, and none without a meeting", async () => {
    const window = await follow();
    editLiveTranscript({ kind: "stop_asking" });
    window.stop();
    editLiveTranscript({ kind: "undo_join", from: "them:S2" });
    await vi.waitFor(() => expect(ipc.editLiveTranscript).toHaveBeenCalled());
    expect(ipc.editLiveTranscript.mock.calls).toEqual([["m", { kind: "stop_asking" }]]);
  });

  it("reads what the backend sends and sends what it reads", () => {
    const update: LiveTranscriptUpdate = loadFixture<LiveTranscriptUpdate>("transcript_changed");
    expect(update.lines[0]).toMatchObject({ speaker_tag: "S2", detected_key: "them:S1", given: true });
    expect(update.speakers?.list.map((s) => s.live_match?.name ?? s.display_name)).toEqual(["You", "Them", "Alice", "Speaker 2"]);
    const edit: LiveTranscriptEdit = { kind: "join", from: "them:S2", into: "them:S1" };
    expect({ meetingId: "m", edit }).toEqual(loadFixture("edit_live_transcript"));
  });
});
