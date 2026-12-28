import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ipc = vi.hoisted(() => ({
  testRagSearch: vi.fn(),
  testRagAnswer: vi.fn(async () => {}),
}));
vi.mock("../lib/ipc", async (orig) => ({ ...(await orig<typeof import("../lib/ipc")>()), ...ipc }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

import { TestSearchDialog } from "./TestSearchDialog";
import { useRagStore } from "../stores/ragStore";
import type { RagTestSearch } from "../lib/types";

const FOUND: RagTestSearch = {
  chunks: [
    { chunk_id: "a", text: "I built the ranking", score: 0.016, normalized_score: 0.68, source_file: "cv.pdf", chunk_index: 3, source_type: "file" },
  ],
  cut: 4,
  search_ms: 12,
  documents_used: true,
  category: "technical_experience",
};

function ask(query: string, conversation = "") {
  render(<TestSearchDialog isOpen onClose={() => {}} workspaceId="w1" />);
  fireEvent.change(screen.getByLabelText(/said before/i), { target: { value: conversation } });
  const input = screen.getByPlaceholderText(/ask a question/i);
  fireEvent.change(input, { target: { value: query } });
  fireEvent.keyDown(input, { key: "Enter" });
}

beforeEach(() => {
  ipc.testRagSearch.mockReset().mockResolvedValue(FOUND);
  ipc.testRagAnswer.mockClear();
  useRagStore.setState({ testResult: null, error: null });
});
afterEach(cleanup);

describe("TestSearchDialog", () => {
  it("asks as a meeting would and answers about the same kind of question", async () => {
    ask("What was your role there?", "[Them]: Tell me about the ERP project.");
    await waitFor(() => expect(ipc.testRagAnswer).toHaveBeenCalled());
    const question = expect.objectContaining({
      query: "What was your role there?",
      conversation: "[Them]: Tell me about the ERP project.",
      workspaceId: "w1",
      scenarioId: "interview",
    });
    expect(ipc.testRagSearch).toHaveBeenCalledWith(question);
    expect(ipc.testRagAnswer.mock.calls[0].slice(0, 2)).toEqual([question, "technical_experience"]);
  });

  it("shows the relevance and how many chunks were left out", async () => {
    ask("ranking");
    expect(await screen.findByText("0.68")).toBeTruthy();
    expect(screen.getByText("4 left out as not relevant")).toBeTruthy();
  });

  it("says when nothing was found and when a meeting would not use the documents", async () => {
    ipc.testRagSearch.mockResolvedValue({ ...FOUND, chunks: [], documents_used: false, category: "technical_knowledge" });
    ask("What is ACID?");
    expect(await screen.findByText("No results found")).toBeTruthy();
    expect(screen.getByText(/without your documents/)).toBeTruthy();
    await waitFor(() => expect(ipc.testRagAnswer).toHaveBeenCalled());
  });

  it("does not ask for an answer after a failed search", async () => {
    ipc.testRagSearch.mockRejectedValue(new Error("Ollama is not running"));
    ask("ranking");
    expect(await screen.findByText("Ollama is not running")).toBeTruthy();
    expect(ipc.testRagAnswer).not.toHaveBeenCalled();
  });
});
