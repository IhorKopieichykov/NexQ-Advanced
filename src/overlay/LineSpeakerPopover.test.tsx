import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TranscriptSegment } from "../lib/types";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {}, emit: async () => {} }));
vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({ set: async () => {}, get: async () => undefined, onKeyChange: async () => () => {} }),
}));
const ipc = vi.hoisted(() => ({ editLiveTranscript: vi.fn(async (_meetingId: string, _edit: unknown) => {}) }));
vi.mock("../lib/ipc", () => ipc);

import { TranscriptLine } from "./TranscriptLine";
import { addPeople, changePerson, showPeople } from "../test/speakers";
import { useSpeakerStore } from "../stores/speakerStore";
import { useTranscriptStore } from "../stores/transcriptStore";

const online = (id: string, text: string, tag: string | undefined): TranscriptSegment => ({
  id, text, speaker: "Them", speaker_id: "them", ...(tag ? { speaker_tag: tag } : {}), timestamp_ms: 1000, is_final: true, confidence: 1,
});
const transcript = () => useTranscriptStore.getState();

/** The transcript as the panel shows it: a line per stored segment. */
function Lines() {
  const segments = useTranscriptStore((s) => s.segments);
  return (
    <>
      {segments.map((s) => (
        <TranscriptLine key={s.id} segment={s} />
      ))}
    </>
  );
}

const labelOf = (name: string) => screen.getAllByRole("button", { name: new RegExp(`^${name}$`) })[0];

/** What was sent to the backend, once it was. */
const sent = async (...edits: unknown[]) => {
  await waitFor(() => expect(ipc.editLiveTranscript).toHaveBeenCalledTimes(edits.length));
  expect(ipc.editLiveTranscript.mock.calls).toEqual(edits.map((edit) => ["m", edit]));
};
const lineA = online("a", "We ship on Friday", "S1");
const lineB = online("b", "Sounds good", "S1");
/** The line as it is shown once the user gave it to someone, or its person was joined into another. */
const moved = (line: TranscriptSegment, tag: string, given: boolean): TranscriptSegment => ({
  ...line, speaker_tag: tag, detected_key: `them:${line.speaker_tag}`, ...(given ? { given } : {}),
});
/** All lines of `from` are `into`'s. */
const joined = (from: string, into: string) => {
  changePerson(from, { joined_into: into });
  useSpeakerStore.setState({ joins: { [from]: into } });
};

beforeEach(() => {
  transcript().clearSegments();
  showPeople("you", "them", "them:S1", "them:S2");
  transcript().putSegments([lineA, lineB]);
  ipc.editLiveTranscript.mockClear();
});
afterEach(cleanup);

describe("while it is open", () => {
  it("the live transcript is told to stop scrolling, and to go on when it closes", async () => {
    render(<Lines />);
    expect(transcript().speakerPopoverOpen).toBe(false);
    await userEvent.click(screen.getAllByRole("button", { name: "Speaker 1" })[0]);
    expect(transcript().speakerPopoverOpen).toBe(true);
    await userEvent.click(screen.getByRole("button", { name: "Speaker 2" }));
    // The person has lines, so it asks what to move first.
    expect(transcript().speakerPopoverOpen).toBe(true);
    await userEvent.click(screen.getByRole("button", { name: "Only this line" }));
    expect(transcript().speakerPopoverOpen).toBe(false);
    await sent({ kind: "give", ids: ["a"], key: "them:S2" });
  });
});

describe("the speaker label opens a popover", () => {
  it("lists the other people, the name box starts on the current name, selected", async () => {
    render(<Lines />);
    await userEvent.click(labelOf("Speaker 1"));
    const box = screen.getByRole("dialog", { name: "Change speaker" });
    expect(within(box).getByText("Move to:")).toBeInTheDocument();
    expect(within(box).getByRole("button", { name: "Speaker 2" })).toBeInTheDocument();
    expect(within(box).queryByRole("button", { name: "Speaker 1" })).toBeNull();
    const input = within(box).getByRole("textbox", { name: "Name" }) as HTMLInputElement;
    expect(input.value).toBe("Speaker 1");
    expect(input).toHaveFocus();
    expect(input.selectionStart).toBe(0);
    expect(input.selectionEnd).toBe("Speaker 1".length);
    expect(within(box).queryByRole("button", { name: /^Undo/ })).toBeNull();
  });

  it("a click on a person asks first, nothing moves until the answer; Only this line moves just this line, and closes", async () => {
    render(<Lines />);
    const first = screen.getAllByRole("button", { name: "Speaker 1" })[0];
    await userEvent.click(first);
    await userEvent.click(screen.getByRole("button", { name: "Speaker 2" }));
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    await sent();
    await userEvent.click(screen.getByRole("button", { name: "Only this line" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    await sent({ kind: "give", ids: ["a"], key: "them:S2" });
  });

  it("Enter in the name box renames the person everywhere, as before", async () => {
    render(<Lines />);
    await userEvent.click(screen.getAllByRole("button", { name: "Speaker 1" })[0]);
    await userEvent.keyboard("Erin{Enter}");
    expect(screen.queryByRole("dialog")).toBeNull();
    await sent({ kind: "rename", key: "them:S1", name: "Erin" });
  });

  it("Rename everywhere says it changes all lines, and does the same", async () => {
    render(<Lines />);
    await userEvent.click(screen.getAllByRole("button", { name: "Speaker 1" })[0]);
    expect(screen.getByText("Rename everywhere changes all lines of Speaker 1.")).toBeInTheDocument();
    await userEvent.keyboard("Erin");
    await userEvent.click(screen.getByRole("button", { name: "Rename everywhere" }));
    await sent({ kind: "rename", key: "them:S1", name: "Erin" });
  });

  it("Only this line gives the typed name to this line, matching a person's name without case", async () => {
    changePerson("them:S2", { display_name: "Erin Kay" });
    render(<Lines />);
    await userEvent.click(screen.getAllByRole("button", { name: "Speaker 1" })[0]);
    await userEvent.keyboard("  erin KAY ");
    await userEvent.click(screen.getByRole("button", { name: "Only this line" }));
    await sent({ kind: "give", ids: ["a"], key: "them:S2" });
  });

  it("Only this line with a new name makes a new person for it", async () => {
    render(<Lines />);
    await userEvent.click(screen.getAllByRole("button", { name: "Speaker 1" })[0]);
    await userEvent.keyboard("Dana");
    await userEvent.click(screen.getByRole("button", { name: "Only this line" }));
    await sent({ kind: "give_to_new", ids: ["a"], name: "Dana" });
  });

  it("Undo shows only for a line moved by hand, names the person it goes back to, and takes it back", async () => {
    transcript().putSegments([moved(lineA, "S2", true)]);
    render(<Lines />);
    await userEvent.click(screen.getByRole("button", { name: "Speaker 1" }));
    expect(screen.queryByRole("button", { name: /^Undo/ })).toBeNull();
    await userEvent.keyboard("{Escape}");
    await userEvent.click(screen.getByRole("button", { name: "Speaker 2" }));
    await userEvent.click(screen.getByRole("button", { name: "Undo (back to Speaker 1)" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    await sent({ kind: "take_back", ids: ["a"] });
  });

  it("Escape and a click outside close it, Escape gives focus back to the label", async () => {
    render(
      <>
        <Lines />
        <p>elsewhere</p>
      </>,
    );
    const label = screen.getAllByRole("button", { name: "Speaker 1" })[0];
    await userEvent.click(label);
    await userEvent.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(label).toHaveFocus();
    await userEvent.click(label);
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    await userEvent.click(screen.getByText("elsewhere"));
    expect(screen.queryByRole("dialog")).toBeNull();
    await sent();
  });

  it("the right-click menu has Change speaker, which opens the same popover", async () => {
    render(<Lines />);
    await userEvent.pointer({ keys: "[MouseRight]", target: screen.getByText("We ship on Friday") });
    await userEvent.click(screen.getByRole("button", { name: /Change speaker/ }));
    expect(screen.getByRole("dialog", { name: "Change speaker" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Speaker 2" })).toBeInTheDocument();
  });
});

describe("moving all lines of a person", () => {
  const open = async () => {
    render(<Lines />);
    await userEvent.click(screen.getAllByRole("button", { name: "Speaker 1" })[0]);
    await userEvent.click(screen.getByRole("button", { name: "Speaker 2" }));
  };
  it("picking a person turns the popover into the question, with the focus on it", async () => {
    await open();
    const box = screen.getByRole("dialog", { name: "Change speaker" });
    expect(within(box).getByText("Move to Speaker 2:")).toBeInTheDocument();
    expect(within(box).getByText(/^Move to /)).toHaveFocus();
    expect(within(box).getByRole("button", { name: "All lines of Speaker 1" })).toBeInTheDocument();
    expect(within(box).getByText("Includes what Speaker 1 says later. You can undo it.")).toBeInTheDocument();
    // Only one "Only this line": the question replaces the name box and its buttons.
    expect(within(box).getAllByRole("button", { name: "Only this line" })).toHaveLength(1);
    expect(within(box).queryByRole("textbox")).toBeNull();
  });

  it("Back returns to the list with the picked person focused; Escape closes", async () => {
    await open();
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(screen.getByRole("textbox", { name: "Name" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Speaker 2" })).toHaveFocus();
    await userEvent.click(screen.getByRole("button", { name: "Speaker 2" }));
    await userEvent.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    await sent();
  });

  it("the keyboard answers it: Tab to Only this line, Tab to All lines, Enter", async () => {
    await open();
    await userEvent.keyboard("{Tab}{Tab}{Enter}");
    expect(screen.queryByRole("dialog")).toBeNull();
    await sent({ kind: "join", from: "them:S1", into: "them:S2" });
  });

  it("a line shown through the move offers Undo for all lines, not for itself", async () => {
    joined("them:S1", "them:S2");
    transcript().putSegments([moved(lineA, "S2", false), moved(lineB, "S2", false)]);
    render(<Lines />);
    await userEvent.click(screen.getAllByRole("button", { name: "Speaker 2" })[0]);
    // The person joined away is no choice.
    expect(within(screen.getByRole("dialog")).queryByRole("button", { name: "Speaker 1" })).toBeNull();
    expect(screen.queryByRole("button", { name: /^Undo \(/ })).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Undo for all lines (back to Speaker 1)" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    await sent({ kind: "undo_join", from: "them:S1" });
  });

  it("a line with its own correction keeps the one-line Undo, back to whom the move shows", async () => {
    addPeople("them:S3");
    joined("them:S1", "them:S2");
    transcript().putSegments([moved(lineA, "S3", true), moved(lineB, "S2", false)]);
    render(<Lines />);
    await userEvent.click(screen.getByRole("button", { name: "Speaker 3" }));
    expect(screen.queryByRole("button", { name: /^Undo for all/ })).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Undo (back to Speaker 2)" }));
    await sent({ kind: "take_back", ids: ["a"] });
  });

  it("Undo for all lines is also on the own lines of the person the others went to", async () => {
    joined("them:S1", "them:S2");
    transcript().putSegments([moved(lineA, "S2", false), moved(lineB, "S2", false), online("own", "My own line", "S2")]);
    render(<Lines />);
    await userEvent.click(screen.getAllByRole("button", { name: "Speaker 2" })[2]);
    await userEvent.click(screen.getByRole("button", { name: "Undo for all lines (back to Speaker 1)" }));
    await sent({ kind: "undo_join", from: "them:S1" });
  });

  it("a line given to someone whose lines were all moved offers both Undos", async () => {
    addPeople("them:X1");
    changePerson("them:X1", { display_name: "Dana" });
    joined("them:X1", "them:S2");
    transcript().putSegments([moved(lineA, "S2", true)]);
    render(<Lines />);
    await userEvent.click(screen.getByRole("button", { name: "Speaker 2" }));
    expect(screen.getByRole("button", { name: "Undo (back to Speaker 1)" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Undo for all lines (back to Dana)" }));
    await sent({ kind: "undo_join", from: "them:X1" });
  });

  it("a name that is already in the meeting: Rename everywhere moves all lines there, and the note says so as you type", async () => {
    changePerson("them:S2", { display_name: "Erin Kay" });
    render(<Lines />);
    await userEvent.click(screen.getAllByRole("button", { name: "Speaker 1" })[0]);
    expect(screen.getByText("Rename everywhere changes all lines of Speaker 1.")).toBeInTheDocument();
    await userEvent.keyboard("erin kay");
    expect(screen.getByText("Erin Kay is already in this meeting. All lines of Speaker 1 move to Erin Kay.")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Rename everywhere" }));
    await sent({ kind: "join", from: "them:S1", into: "them:S2" });
  });

  it("a name nobody has still just renames the person", async () => {
    render(<Lines />);
    await userEvent.click(screen.getAllByRole("button", { name: "Speaker 1" })[0]);
    await userEvent.keyboard("Dana");
    expect(screen.queryByText(/is already in this meeting/)).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Rename everywhere" }));
    await sent({ kind: "rename", key: "them:S1", name: "Dana" });
  });
});

describe("lines that are not about another person", () => {
  it("an untagged line of the other side can be given to a person, but not renamed everywhere", async () => {
    transcript().clearSegments();
    transcript().putSegments([online("u", "Hello there", undefined)]);
    render(<Lines />);
    await userEvent.click(screen.getByRole("button", { name: "Them" }));
    const box = screen.getByRole("dialog");
    expect(within(box).queryByRole("button", { name: "Rename everywhere" })).toBeNull();
    await userEvent.click(within(box).getByRole("button", { name: "Speaker 2" }));
    await sent({ kind: "give", ids: ["u"], key: "them:S2" });
  });

  it.each([
    ["you", "User" as const, "You"],
    ["room", "Them" as const, "Room"],
  ])("a %s line has no popover", async (id, speaker, shown) => {
    transcript().clearSegments();
    showPeople("you", "them", "room");
    transcript().putSegments([{ id: "x", text: "hi", speaker, speaker_id: id, timestamp_ms: 1, is_final: true, confidence: 1 }]);
    render(<Lines />);
    expect(screen.queryByRole("button", { name: shown })).toBeNull();
    expect(screen.getByText(shown)).toBeInTheDocument();
  });

  it("an in-person speaker is changed by the person's id", async () => {
    transcript().clearSegments();
    showPeople("speaker_0", "speaker_1");
    transcript().putSegments([{ id: "r", text: "Budget", speaker: "Them", speaker_id: "speaker_0", speaker_tag: "S1", timestamp_ms: 1, is_final: true, confidence: 1 }]);
    render(<Lines />);
    await userEvent.click(screen.getByRole("button", { name: "Speaker 1" }));
    await userEvent.click(screen.getByRole("button", { name: "Speaker 2" }));
    await userEvent.click(screen.getByRole("button", { name: "Only this line" }));
    await sent({ kind: "give", ids: ["r"], key: "speaker_1" });
  });
});
