import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LivePersonRef, TranscriptSegment } from "../lib/types";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({ set: async () => {}, get: async () => undefined, onKeyChange: async () => () => {} }),
}));
const ipc = vi.hoisted(() => ({ editLiveTranscript: vi.fn(async (_meetingId: string, _edit: unknown) => {}) }));
vi.mock("../lib/ipc", () => ipc);

import { TranscriptLine } from "./TranscriptLine";
import { SpeakerNamingBanner } from "./SpeakerNamingBanner";
import { SpeakerStatsPanel } from "./SpeakerStatsPanel";
import { useSpeakerStore } from "../stores/speakerStore";
import { addPeople, changePerson, showPeople } from "../test/speakers";

const alice: LivePersonRef = { id: "p-alice", name: "Alice", color: "#112233", is_self: false };
const me: LivePersonRef = { id: "you", name: "You", color: "#778899", is_self: true };

const line = (over: Partial<TranscriptSegment> = {}): TranscriptSegment => ({
  id: "s1",
  text: "Let us start with the budget.",
  speaker: "Them",
  speaker_id: "them",
  speaker_tag: "S2",
  timestamp_ms: 1000,
  is_final: true,
  confidence: 1,
  ...over,
});
const store = () => useSpeakerStore.getState();
const match = (person: LivePersonRef) =>
  changePerson("them:S2", {
    display_name: person.name, color: person.color,
    live_match: { ...person, band: "high", placeholder: "Speaker 2", placeholder_color: "#86b7dc" },
  });
/** The answer went to the backend, which knows the person. */
const answered = (kind: "confirm" | "reject") =>
  waitFor(() => expect(ipc.editLiveTranscript.mock.calls).toEqual([["m", { kind, key: "them:S2" }]]));

beforeEach(() => {
  showPeople("them:S2");
  ipc.editLiveTranscript.mockClear();
});
afterEach(() => {
  cleanup();
  store().reset();
});

describe("overlay: a matched name", () => {
  it("shows the person's name on the line, marked as a match, not as a typed name", () => {
    match(alice);
    render(<TranscriptLine segment={line()} />);
    expect(screen.getByText("Alice")).toBeInTheDocument();
    expect(screen.getByTestId("live-recognized")).toBeInTheDocument();
    expect(screen.queryByTestId("live-suggestion")).toBeNull();
  });

  it("shows no match mark on a name nobody matched", () => {
    render(<TranscriptLine segment={line()} />);
    expect(screen.getByText("Speaker 2")).toBeInTheDocument();
    expect(screen.queryByTestId("live-recognized")).toBeNull();
  });

  it("shows the match with your own voice as You, in the interface language", () => {
    match(me);
    render(<TranscriptLine segment={line()} />);
    expect(screen.getByText("You")).toBeInTheDocument();
  });
});

describe("overlay: Alice? with a yes and a no", () => {
  beforeEach(() => {
    changePerson("them:S2", { live_suggestion: alice });
  });

  it("shows the question mark on the line and offers both answers", () => {
    render(<TranscriptLine segment={line()} />);
    expect(screen.getByText("Alice?")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Yes, this is Alice" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "No, this is not Alice" })).toBeInTheDocument();
  });

  it("yes tells the backend", async () => {
    render(<TranscriptLine segment={line()} />);
    await userEvent.click(screen.getByRole("button", { name: "Yes, this is Alice" }));
    await answered("confirm");
  });

  it("no tells the backend", async () => {
    render(<TranscriptLine segment={line()} />);
    await userEvent.click(screen.getByRole("button", { name: "No, this is not Alice" }));
    await answered("reject");
  });

  it("asks on a card too, which the cross closes without answering", async () => {
    render(<SpeakerNamingBanner />);
    expect(screen.getByTestId("live-suggestion-card")).toBeInTheDocument();
    expect(screen.getByText("Is Speaker 2 Alice?")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByTestId("live-suggestion-card")).toBeNull();
    expect(ipc.editLiveTranscript).not.toHaveBeenCalled();
    expect(store().speakers["them:S2"].live_suggestion).toBeDefined();
  });

  it("the card answers yes for the speaker", async () => {
    render(<SpeakerNamingBanner />);
    await userEvent.click(screen.getByRole("button", { name: "Yes, this is Alice" }));
    await answered("confirm");
  });

  it("the speaker list shows the question under an in-person speaker", () => {
    addPeople("speaker_1");
    changePerson("speaker_1", { live_suggestion: alice });
    render(<SpeakerStatsPanel isOpen />);
    expect(screen.getByTestId("live-suggestion-row")).toBeInTheDocument();
    expect(screen.getByText("Alice?")).toBeInTheDocument();
  });
});
