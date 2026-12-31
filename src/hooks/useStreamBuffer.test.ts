import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

type Handler = (payload: unknown) => void;
const { handlers, register } = vi.hoisted(() => {
  const handlers: Record<string, Handler> = {};
  const register = (name: string) => (handler: Handler) => {
    handlers[name] = handler;
    return Promise.resolve(() => {
      delete handlers[name];
    });
  };
  return { handlers, register };
});

vi.mock("../lib/events", () => ({
  onStreamStart: register("start"),
  onStreamToken: register("token"),
  onStreamEnd: register("end"),
  onStreamSources: register("sources"),
  onStreamActivity: register("activity"),
  onStreamError: register("error"),
  onStreamThinking: register("thinking"),
}));

import { useStreamBuffer } from "./useStreamBuffer";
import { useMeetingStore } from "../stores/meetingStore";
import { useStreamStore } from "../stores/streamStore";

const start = (mode: string, request_id: string) =>
  handlers.start({ mode, model: "m", provider: "p", request_id });

describe("useStreamBuffer", () => {
  beforeEach(() => {
    useStreamStore.getState().resetForMeeting();
  });

  it("shows only the stream whose start it accepted", async () => {
    renderHook(() => useStreamBuffer());
    await waitFor(() => expect(handlers.end).toBeDefined());

    act(() => {
      start("Assist", "live");
      handlers.token({ token: "Hello", request_id: "live" });
      handlers.token({ token: " leaked", request_id: "someone-else" });
      handlers.end({ total_tokens: 1, latency_ms: 5, request_id: "live" });
    });

    const state = useStreamStore.getState();
    expect(state.running).toEqual([]);
    expect(state.responseHistory[0]?.content).toBe("Hello");
  });

  it("gives every word of two streams to its own answer, also when one ends or fails", async () => {
    const frames: FrameRequestCallback[] = [];
    const raf = vi.spyOn(window, "requestAnimationFrame").mockImplementation((frame) => frames.push(frame));
    renderHook(() => useStreamBuffer());
    await waitFor(() => expect(handlers.end).toBeDefined());

    start("Assist", "a");
    start("Recap", "b");
    start("Assist", "c");
    handlers.token({ token: "One ", request_id: "a" });
    handlers.token({ token: "Uno ", request_id: "b" });
    handlers.token({ token: "two", request_id: "a" });
    // One frame shows the words of all of them.
    expect(frames).toHaveLength(1);
    act(() => frames[0](0));
    const shown = useStreamStore.getState().live;
    expect([shown.a.content, shown.b.content, shown.c.content]).toEqual(["One two", "Uno ", ""]);

    handlers.token({ token: " three", request_id: "a" });
    handlers.token({ token: "dos", request_id: "b" });
    act(() => {
      handlers.end({ total_tokens: 3, latency_ms: 5, request_id: "a" });
      handlers.error({ message: "boom", request_id: "c" });
    });
    expect(useStreamStore.getState().responseHistory.map((r) => r.content)).toEqual(["One two three"]);
    expect(useStreamStore.getState().running).toEqual(["b"]);
    act(() => frames[1](0));
    expect(useStreamStore.getState().live.b.content).toBe("Uno dos");
    raf.mockRestore();
  });

  it("does not show an answer stopped before its stream began", async () => {
    renderHook(() => useStreamBuffer());
    await waitFor(() => expect(handlers.end).toBeDefined());
    act(() => {
      useStreamStore.getState().setPending("Recap", "r1");
      handlers.end({ total_tokens: 0, latency_ms: 0, request_id: "r1", cancelled: true });
      start("Recap", "r1");
    });
    expect(useStreamStore.getState().running).toEqual([]);
  });

  it("shows thinking until the first words of its own stream", async () => {
    renderHook(() => useStreamBuffer());
    await waitFor(() => expect(handlers.thinking).toBeDefined());

    act(() => {
      start("Assist", "live");
      handlers.thinking({ request_id: "someone-else" });
    });
    expect(useStreamStore.getState().live.live.phase).toBe("waiting");

    act(() => handlers.thinking({ request_id: "live" }));
    expect(useStreamStore.getState().live.live.phase).toBe("thinking");
  });

  it("carries the start details into the store and records the click time per mode", async () => {
    renderHook(() => useStreamBuffer());
    await waitFor(() => expect(handlers.end).toBeDefined());

    act(() => {
      useStreamStore.getState().setPending("FollowUp", "r1");
    });
    const clickedAt = useStreamStore.getState().live.r1.startedAt;
    act(() => {
      handlers.start({
        mode: "FollowUp",
        model: "haiku",
        provider: "Claude CLI",
        request_id: "r1",
        scope_label: "Last 5 min",
        transcript_segments_count: 0,
        session_key: "live:m:fast",
      });
    });

    const state = useStreamStore.getState();
    expect(state.live.r1.phase).toBe("waiting");
    expect(state.live.r1.meta).toMatchObject({ scopeLabel: "Last 5 min", newLines: 0, sessionKey: "live:m:fast" });
    expect(state.lastUserRequest.byMode.FollowUp).toBe(clickedAt);
    expect(state.lastUserRequest.anyAt).toBe(clickedAt);
  });

  it("ignores a late stream start from the previous meeting", () => {
    useMeetingStore.setState({ activeMeeting: { id: "new" } as never });
    renderHook(() => useStreamBuffer());

    act(() => {
      handlers.start({ mode: "Assist", model: "m", provider: "p", request_id: "stale", meeting_id: "old" });
      handlers.token({ token: "old answer", request_id: "stale" });
      handlers.end({ request_id: "stale", latency_ms: 5 });
    });
    expect(useStreamStore.getState().responseHistory).toEqual([]);

    act(() => {
      handlers.start({ mode: "Assist", model: "m", provider: "p", request_id: "now", meeting_id: "new" });
      handlers.token({ token: "current answer", request_id: "now" });
      handlers.end({ request_id: "now", latency_ms: 5 });
    });
    expect(useStreamStore.getState().responseHistory[0]?.content).toBe("current answer");
    useMeetingStore.setState({ activeMeeting: null });
  });

  it("ignores past-meeting generations and their errors", async () => {
    renderHook(() => useStreamBuffer());
    await waitFor(() => expect(handlers.end).toBeDefined());

    act(() => {
      start("MeetingSummary", "past");
      handlers.token({ token: "summary", request_id: "past" });
      handlers.error({ message: "boom", request_id: "past" });
    });

    const state = useStreamStore.getState();
    expect(state).toMatchObject({ running: [], requests: [], responseHistory: [] });
    expect(state.lastUserRequest.byMode.MeetingSummary).toBeUndefined();
  });
});
