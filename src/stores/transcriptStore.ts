import { create } from "zustand";
import type { TranscriptSegment } from "../lib/types";

/**
 * The transcript as this window shows it. The backend owns the lines and who said them
 * (`src-tauri/src/transcript`), see lib/liveTranscript.ts; what is this window's own is the search,
 * the scrolling and the lines the user picked.
 */
interface TranscriptState {
  segments: TranscriptSegment[];
  searchQuery: string;
  autoScroll: boolean;
  selectedSegmentIds: string[];
  /** The "Who said this line?" popover is open: the live transcript must not scroll the line away. */
  speakerPopoverOpen: boolean;

  // Actions
  setSpeakerPopoverOpen: (open: boolean) => void;
  /** Put lines in by id, new ones at the end, and take `removed` out. */
  putSegments: (lines: TranscriptSegment[], removed?: string[]) => void;
  clearSegments: () => void;
  setSearchQuery: (query: string) => void;
  setAutoScroll: (auto: boolean) => void;
  setSelectedSegmentIds: (ids: string[]) => void;
  clearSelection: () => void;
}

export const useTranscriptStore = create<TranscriptState>((set) => ({
  segments: [],
  searchQuery: "",
  autoScroll: true,
  selectedSegmentIds: [],
  speakerPopoverOpen: false,

  setSpeakerPopoverOpen: (open) => set({ speakerPopoverOpen: open }),

  putSegments: (lines, removed = []) =>
    set((state) => {
      const incoming = new Map(lines.map((line) => [line.id, line]));
      const gone = new Set(removed);
      const segments: TranscriptSegment[] = [];
      // A final can keep growing under the same id. Do not silently add
      // those new words to a selection the user already made.
      const grown = new Set<string>();
      for (const known of state.segments) {
        const line = incoming.get(known.id);
        incoming.delete(known.id);
        if (gone.has(known.id)) continue;
        if (line && line.text !== known.text) grown.add(known.id);
        segments.push(line ?? known);
      }
      return {
        segments: [...segments, ...incoming.values()],
        selectedSegmentIds: grown.size ? state.selectedSegmentIds.filter((id) => !grown.has(id)) : state.selectedSegmentIds,
      };
    }),

  clearSegments: () => set({ segments: [], selectedSegmentIds: [] }),
  setSearchQuery: (query) => set({ searchQuery: query }),
  setAutoScroll: (auto) => set({ autoScroll: auto }),
  setSelectedSegmentIds: (ids) => set((state) => {
    const finals = new Set(state.segments.filter((s) => s.is_final).map((s) => s.id));
    return { selectedSegmentIds: [...new Set(ids)].filter((id) => finals.has(id)) };
  }),
  clearSelection: () => set({ selectedSegmentIds: [] }),
}));

// A picked line that leaves the transcript (cleared, dropped) leaves the selection too,
// whichever action removed it. Lines that merely arrive change nothing: ids are stable.
useTranscriptStore.subscribe((state, previous) => {
  if (state.segments === previous.segments || state.selectedSegmentIds.length === 0) return;
  const present = new Set<string>();
  for (const s of state.segments) if (s.is_final) present.add(s.id);
  const kept = state.selectedSegmentIds.filter((id) => present.has(id));
  if (kept.length !== state.selectedSegmentIds.length) useTranscriptStore.setState({ selectedSegmentIds: kept });
});
