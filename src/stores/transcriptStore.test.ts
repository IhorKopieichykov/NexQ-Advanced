import { beforeEach, describe, expect, it } from "vitest";
import { useTranscriptStore } from "./transcriptStore";
import type { TranscriptSegment } from "../lib/types";

function seg(id: string, text: string, is_final = true): TranscriptSegment {
  return { id, text, speaker: "Them", speaker_id: "them", timestamp_ms: 1_000, is_final, confidence: 0.9 };
}
const store = () => useTranscriptStore.getState();
const texts = () => store().segments.map((s) => s.text);

beforeEach(() => store().clearSegments());

describe("the lines the backend sends", () => {
  it("replace the known ones in place, add new ones at the end and take the removed out", () => {
    store().putSegments([seg("a", "We ship"), seg("b", "guess", false)]);
    store().putSegments([seg("c", "Third"), seg("a", "We ship on Friday")], ["b"]);
    expect(texts()).toEqual(["We ship on Friday", "Third"]);
  });
});

describe("transcript selection", () => {
  it("selects only existing final segments, deduplicates, and excludes incoming lines", () => {
    store().putSegments([seg("a", "First"), seg("b", "Still talking", false)]);
    store().setSelectedSegmentIds(["a", "a", "b", "missing"]);
    store().putSegments([seg("c", "New words")]);
    expect(store().selectedSegmentIds).toEqual(["a"]);
    store().clearSelection();
    expect(store().selectedSegmentIds).toEqual([]);
  });

  it("clears selection together with the transcript", () => {
    store().putSegments([seg("a", "Question")]);
    store().setSelectedSegmentIds(["a"]);
    store().clearSegments();
    expect(store().selectedSegmentIds).toEqual([]);
  });

  it("deselects a line once new words of it are confirmed, not while they are only heard", () => {
    store().putSegments([seg("a", "First question?"), seg("b", "Another question?")]);
    store().setSelectedSegmentIds(["a", "b"]);
    store().putSegments([{ ...seg("a", "First question?"), pending_text: "First question? More words" }]);
    expect(store().selectedSegmentIds).toEqual(["a", "b"]);
    store().putSegments([seg("a", "First question? More words confirmed.")]);
    expect(store().selectedSegmentIds).toEqual(["b"]);
  });

  it("keeps the selection while new lines arrive and drops a line that leaves the transcript", () => {
    store().putSegments([seg("a", "First"), seg("b", "Second")]);
    store().setSelectedSegmentIds(["a", "b"]);
    store().putSegments([seg("c", "Third"), seg("d", "Fourth, still going", false)]);
    expect(store().selectedSegmentIds).toEqual(["a", "b"]);
    store().putSegments([], ["a", "d"]);
    expect(store().selectedSegmentIds).toEqual(["b"]);
  });
});
