import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {}, emit: async () => {} }));
vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({ set: async () => {}, get: async () => undefined, onKeyChange: async () => () => {} }),
}));
const ipc = vi.hoisted(() => ({ editLiveTranscript: vi.fn(async (_meetingId: string, _edit: unknown) => {}) }));
vi.mock("../lib/ipc", () => ipc);

import { SpeakerNamingBanner } from "./SpeakerNamingBanner";
import { useSpeakerStore } from "../stores/speakerStore";
import { showPeople } from "../test/speakers";

const sent = (edit: unknown) => waitFor(() => expect(ipc.editLiveTranscript.mock.calls).toEqual([["m", edit]]));

beforeEach(() => {
  ipc.editLiveTranscript.mockClear();
  showPeople("speaker_0", "speaker_1");
  // A second voice is detected: the card asks who it is.
  useSpeakerStore.setState({ pendingNaming: "speaker_1" });
});
afterEach(cleanup);

it("Actually this is... moves all lines of the new speaker to the person", async () => {
  render(<SpeakerNamingBanner />);
  await userEvent.click(screen.getByRole("button", { name: "Speaker 1" }));
  await sent({ kind: "join", from: "speaker_1", into: "speaker_0" });
});

it("a typed name renames the new speaker, the cross stops the question", async () => {
  render(<SpeakerNamingBanner />);
  await userEvent.type(screen.getByRole("textbox"), "Dana{Enter}");
  await sent({ kind: "rename", key: "speaker_1", name: "Dana" });
  ipc.editLiveTranscript.mockClear();
  await userEvent.click(screen.getByRole("button", { name: "Dismiss" }));
  await sent({ kind: "stop_asking" });
  // The backend answers with nobody to ask about.
  act(() => useSpeakerStore.setState({ pendingNaming: null }));
  expect(screen.queryByRole("textbox")).toBeNull();
});
