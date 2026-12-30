import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { VocabularyUsage } from "../lib/types";
import type * as IPC from "../lib/ipc";

const ipc = vi.hoisted(() => ({ usage: vi.fn() }));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@tauri-apps/plugin-shell", () => ({ open: async () => {} }));
vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({ set: async () => {}, get: async () => undefined, onKeyChange: async () => () => {} }),
}));
vi.mock("../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof IPC>()),
  getVocabularyUsage: (workspaceId?: string | null) => ipc.usage(workspaceId),
  listLocalSTTEngines: async () => [],
}));

import { KeytermsFromVocabularyRow } from "./KeytermsFromVocabularyRow";
import { SpeakersLinkRow } from "./SpeakersLinkRow";
import { onOpenSettingsTab, openSettingsTab, SPEAKERS_CARD_ID } from "./settingsNav";
import { expectHelpOnEveryControl } from "../test/helpCoverage";

const usage = (over: Partial<VocabularyUsage> = {}): VocabularyUsage => ({
  total: 0,
  deepgram: 0,
  ai: 0,
  ...over,
});

beforeEach(() => {
  ipc.usage.mockReset().mockResolvedValue(usage({ total: 37, deepgram: 37 }));
});
afterEach(cleanup);

describe("settingsNav", () => {
  it("tells the listener which tab was asked for, and stops when unsubscribed", () => {
    const seen: string[] = [];
    const stop = onOpenSettingsTab((tab) => seen.push(tab));
    openSettingsTab("vocabulary");
    openSettingsTab("meeting_audio");
    stop();
    openSettingsTab("about");
    expect(seen).toEqual(["vocabulary", "meeting_audio"]);
  });

  it("passes the anchor id along when there is one, and none otherwise", () => {
    const seen: Array<[string, string | undefined]> = [];
    const stop = onOpenSettingsTab((tab, anchor) => seen.push([tab, anchor]));
    openSettingsTab("speakers", "settings-speakers-card");
    openSettingsTab("about");
    stop();
    expect(seen).toEqual([["speakers", "settings-speakers-card"], ["about", undefined]]);
  });

  it("ignores an event with no tab in it", () => {
    const seen: string[] = [];
    const stop = onOpenSettingsTab((tab) => seen.push(tab));
    window.dispatchEvent(new CustomEvent("nexq:settings-tab", { detail: "" }));
    window.dispatchEvent(new CustomEvent("nexq:settings-tab"));
    stop();
    expect(seen).toEqual([]);
  });
});

describe("Keyterms row on the Deepgram card", () => {
  it("says how many of the Vocabulary go out, and has no word box of its own", async () => {
    render(<KeytermsFromVocabularyRow />);
    expect(await screen.findByText("Keyterms come from your Vocabulary: 37 sent (first 100).")).toBeInTheDocument();
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  it("opens the Vocabulary tab from Edit vocabulary", async () => {
    const seen: string[] = [];
    const stop = onOpenSettingsTab((tab) => seen.push(tab));
    const { container } = render(<KeytermsFromVocabularyRow />);
    await screen.findByText(/37 sent/);
    await userEvent.click(screen.getByRole("button", { name: "Edit vocabulary" }));
    stop();
    expect(seen).toEqual(["vocabulary"]);
    expectHelpOnEveryControl(container);
  });

  it("still shows the row when the count cannot be read", async () => {
    ipc.usage.mockRejectedValue(new Error("boom"));
    render(<KeytermsFromVocabularyRow />);
    expect(await screen.findByText("Keyterms come from your Vocabulary (first 100).")).toBeInTheDocument();
  });
});

describe("Speakers link row", () => {
  it("replaces the old switch with a link to the Speakers & People page", async () => {
    const seen: Array<[string, string | undefined]> = [];
    const stop = onOpenSettingsTab((tab, anchor) => seen.push([tab, anchor]));
    const { container } = render(<SpeakersLinkRow />);
    expect(screen.queryByRole("switch")).toBeNull();
    expect(screen.getByText("Tell remote speakers apart")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Open Speakers & People" }));
    stop();
    expect(seen).toEqual([["speakers", SPEAKERS_CARD_ID]]);
    expectHelpOnEveryControl(container);
  });
});
