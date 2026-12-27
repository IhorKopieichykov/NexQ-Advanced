import { expect, it, vi } from "vitest";

const ipc = vi.hoisted(() => ({ pushTranscript: vi.fn() }));
vi.mock("./ipc", () => ipc);

import { sendWebSpeechLine } from "./webSpeechLines";

const line = (text: string, isFinal: boolean) => ({ meetingId: "m", id: "web_1", text, speaker: "Them", timestampMs: 1, isFinal, confidence: 1 });

it("sends a line only once the one before it has arrived, also when that failed", async () => {
  const answers: Array<{ resolve: () => void; reject: (e: Error) => void }> = [];
  ipc.pushTranscript.mockImplementation(() => new Promise<void>((resolve, reject) => answers.push({ resolve, reject })));
  const sent = () => ipc.pushTranscript.mock.calls.map(([l]) => l.text);
  sendWebSpeechLine(line("What is", false));
  sendWebSpeechLine(line("What is Rust?", true));
  sendWebSpeechLine(line("And", false));
  await vi.waitFor(() => expect(sent()).toEqual(["What is"]));
  answers[0].reject(new Error("busy"));
  await vi.waitFor(() => expect(sent()).toEqual(["What is", "What is Rust?"]));
  answers[1].resolve();
  await vi.waitFor(() => expect(sent()).toHaveLength(3));
});
