import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MeetingAudioConfig, SttTestEvent, SttTestResult } from "../lib/types";

const ipc = vi.hoisted(() => ({ testStt: vi.fn(), stopSttTest: vi.fn(async () => {}) }));
vi.mock("../lib/ipc", async (orig) => ({ ...(await orig<typeof import("../lib/ipc")>()), ...ipc }));

import { useConfigStore } from "../stores/configStore";
import { useMeetingStore } from "../stores/meetingStore";
import { expectNoAxeViolations } from "../test/axe";
import { expectHelpOnEveryControl } from "../test/helpCoverage";
import { SttTestRow } from "./SttTestRow";

const local: MeetingAudioConfig = {
  you: { role: "You", device_id: "USB Mic", is_input_device: true, stt_provider: "parakeet_tdt" },
  them: { role: "Them", device_id: "default", is_input_device: false, stt_provider: "parakeet_tdt" },
  recording_enabled: false,
};
const cloudThem: MeetingAudioConfig = { ...local, them: { ...local.them, stt_provider: "deepgram" } };

let tellNow: (event: SttTestEvent) => void;
let finishNow: (result: SttTestResult) => void;
let failNow: (error: unknown) => void;
const tell = (event: SttTestEvent) => act(async () => tellNow(event));
const finish = (limit_reached = false) => act(async () => finishNow({ limit_reached }));
const press = (name: string) => userEvent.click(screen.getByRole("button", { name }));

function show(config = local) {
  useConfigStore.setState({ meetingAudioConfig: config, sttLanguage: "en-US" });
  return render(<SttTestRow engines={[]} />);
}

beforeEach(() => {
  useMeetingStore.setState({ activeMeeting: null, meetingStarting: false });
  ipc.testStt.mockImplementation((_config, _mic, onEvent) => {
    tellNow = onEvent;
    return new Promise((resolve, reject) => {
      finishNow = resolve;
      failNow = reject;
    });
  });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.clearAllMocks();
});

describe("SttTestRow", () => {
  it("shows the words as they come, and the last ones after Stop", async () => {
    const { container } = show();
    expect(screen.queryByRole("radiogroup")).toBeNull();
    await press("Test Speech");
    expect(ipc.testStt).toHaveBeenCalledWith(local.you, "USB Mic", expect.any(Function));
    expect(screen.getByRole("status")).toHaveTextContent("Preparing the model…");
    await tell({ kind: "listening" });
    expect(screen.getByRole("status")).toHaveTextContent("Speak now");
    await tell({ kind: "level", level: 0.2, sound: true });
    expect(Number(screen.getByRole("meter").getAttribute("aria-valuenow"))).toBeGreaterThan(0);
    await tell({ kind: "line", id: "1", text: "What is" });
    await tell({ kind: "line", id: "1", text: "What is a mutex?" });
    await tell({ kind: "line", id: "2", text: "oops" });
    await tell({ kind: "line", id: "2", text: "" });
    const text = screen.getByRole("region", { name: "Recognized text" });
    expect(text.textContent).toBe("What is a mutex?");
    expectHelpOnEveryControl(container);
    await expectNoAxeViolations(container);

    await press("Stop");
    expect(ipc.stopSttTest).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "Stop" })).toBeDisabled();
    await tell({ kind: "line", id: "2", text: "And a lock?" });
    await finish();
    expect(text.textContent).toBe("What is a mutex?\nAnd a lock?");
    expect(screen.getByRole("button", { name: "Test Speech" })).toBeEnabled();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("lets the user pick the side when they differ, and asks first for a cloud model alone", async () => {
    show(cloudThem);
    await userEvent.click(screen.getByRole("radio", { name: "Them: Deepgram Flux Multilingual" }));
    await press("Test Speech");
    expect(ipc.testStt).not.toHaveBeenCalled();
    expect(screen.getByText(/It sends what you say to Deepgram Flux Multilingual .* 2 minutes at most/)).toBeInTheDocument();
    await press("Start");
    // Their engine, the user's own microphone.
    expect(ipc.testStt).toHaveBeenCalledWith(cloudThem.them, "USB Mic", expect.any(Function));
  });

  it("offers the sides when only their languages differ", () => {
    show({ ...local, them: { ...local.them, language: "uk-UA" } });
    expect(screen.getAllByRole("radio")).toHaveLength(2);
  });

  it("uses the default microphone when You listens to an output", async () => {
    show({ ...local, you: { ...local.you, device_id: "Cable", is_input_device: false } });
    await press("Test Speech");
    expect(ipc.testStt).toHaveBeenCalledWith(expect.anything(), "default", expect.any(Function));
  });

  it("shows why it failed and keeps the text", async () => {
    show();
    await press("Test Speech");
    await tell({ kind: "listening" });
    await tell({ kind: "warning", warning: { code: "stt.onProcessor", params: {}, message: "" } });
    await tell({ kind: "line", id: "1", text: "Hello" });
    await act(async () => failNow("Deepgram rejected the API key."));
    expect(screen.getByRole("alert")).toHaveTextContent("Deepgram rejected the API key.");
    expect(screen.getByText(/The video card can't run the speech model/)).toBeInTheDocument();
    expect(screen.getByText("Hello")).toBeInTheDocument();
  });

  it("tells a silent microphone from sound without words", async () => {
    show();
    await press("Test Speech");
    vi.useFakeTimers();
    await tell({ kind: "listening" });
    await tell({ kind: "level", level: 0, sound: false });
    expect(screen.queryByRole("alert")).toBeNull();
    await act(async () => vi.advanceTimersByTime(5000));
    expect(screen.getByRole("alert")).toHaveTextContent("The microphone gives no sound.");
    await tell({ kind: "level", level: 0.2, sound: true });
    expect(screen.queryByRole("alert")).toBeNull();
    await finish(true);
    expect(screen.getByRole("alert")).toHaveTextContent("no words were recognized");
    expect(screen.getByText(/Stopped after 2 minutes/)).toBeInTheDocument();
  });

  it("stops when the page is left or another model is chosen", async () => {
    const view = show();
    await press("Test Speech");
    act(() => useConfigStore.setState({ meetingAudioConfig: cloudThem }));
    expect(ipc.stopSttTest).not.toHaveBeenCalled(); // Them changed, You is tested
    await userEvent.click(screen.getByRole("radio", { name: /Them/ }));
    expect(ipc.stopSttTest).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "Test Speech" })).toBeInTheDocument();
    await finish();
    await press("Test Speech");
    await press("Start");
    view.unmount();
    expect(ipc.stopSttTest).toHaveBeenCalledTimes(2);
  });

  it("can't run during a meeting", () => {
    useMeetingStore.setState({ meetingStarting: true });
    show();
    expect(screen.getByRole("button", { name: "Test Speech" })).toBeDisabled();
    expect(screen.getByText("Not during a meeting.")).toBeInTheDocument();
  });
});
