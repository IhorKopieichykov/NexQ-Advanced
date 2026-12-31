import "@testing-library/jest-dom/vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { StreamLatency } from "./StreamLatency";
import { useStreamStore } from "../stores/streamStore";

const s = () => useStreamStore.getState();
const start = (id: string) => s().startStream(id, { mode: "Assist", model: "m", provider: "p" });

describe("StreamLatency (footer)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    s().resetForMeeting();
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
  });

  it("shows nothing before the first answer", () => {
    render(<StreamLatency />);
    expect(screen.queryByTestId("stream-latency")).toBeNull();
  });

  it("runs a live Thinking → Writing timer, then shows the last answer with its first-word time", () => {
    render(<StreamLatency />);
    act(() => start("r1"));
    act(() => vi.advanceTimersByTime(2_300));
    expect(screen.getByTestId("stream-latency")).toHaveTextContent("Thinking 2.3 s");

    act(() => {
      s().appendToken("r1", "Hi");
      vi.advanceTimersByTime(800);
    });
    expect(screen.getByTestId("stream-latency")).toHaveTextContent("Writing 3.1 s");

    // The backend's own measure of the first words comes first.
    act(() => s().endStream("r1", 31_189, 640));
    const el = screen.getByTestId("stream-latency");
    expect(el).toHaveTextContent("31 s");
    // The first-word time is in the hover tip (not a native title).
    fireEvent.mouseEnter(el);
    act(() => vi.advanceTimersByTime(400));
    expect(screen.getByRole("tooltip")).toHaveTextContent("Last answer: 31 s total, first words after 640 ms");
  });

  it("goes on with the next answer when the first of two is done", () => {
    render(<StreamLatency />);
    act(() => start("r1"));
    act(() => vi.advanceTimersByTime(1_000));
    act(() => start("r2"));
    act(() => vi.advanceTimersByTime(500));
    expect(screen.getByTestId("stream-latency")).toHaveTextContent("Thinking 1.5 s");
    act(() => s().endStream("r1", 1_500));
    act(() => vi.advanceTimersByTime(200));
    expect(screen.getByTestId("stream-latency")).toHaveTextContent("Thinking 0.7 s");
  });

  it("formats a quick answer in ms", () => {
    act(() => { start("r1"); s().endStream("r1", 850); });
    render(<StreamLatency />);
    expect(screen.getByTestId("stream-latency")).toHaveTextContent("850 ms");
  });
});
