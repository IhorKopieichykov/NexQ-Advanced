import { act, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useFeedScroll } from "./useFeedScroll";

// jsdom has no layout: each card says where it is, against a list 100 px tall.
const VIEW = { top: 0, bottom: 100 };

let api: ReturnType<typeof useFeedScroll>;
const moveTo = vi.fn();

interface Card { key: string; top: number; height: number; reading?: boolean }

function Feed({ cards, running, asked = false }: { cards: Card[]; running?: string; asked?: boolean }) {
  api = useFeedScroll({ running, asked, cardCount: cards.length, length: 0, moveTo });
  return (
    <div ref={api.listRef} data-list>
      {cards.map((c) => (
        <div key={c.key} data-feed-key={c.key} data-feed-reading={c.reading || undefined} data-top={c.top} data-height={c.height} />
      ))}
    </div>
  );
}

beforeEach(() => {
  vi.stubGlobal("CSS", { escape: (s: string) => s });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    if (this.hasAttribute("data-list")) return VIEW as DOMRect;
    const top = Number(this.dataset.top);
    return { top, bottom: top + Number(this.dataset.height) } as DOMRect;
  });
});

afterEach(() => {
  moveTo.mockClear();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const read: Card = { key: "a", top: 0, height: 80, reading: true };

describe("useFeedScroll", () => {
  it("goes to an answer the user asked for, even while another is being read", () => {
    render(<Feed cards={[read, { key: "b", top: 90, height: 50 }]} running="b" asked />);
    expect(moveTo).toHaveBeenCalledWith("b");
    expect(api.following).toBe(true);
  });

  it("stays on the answer being read when the queue starts the next one, and offers to go", () => {
    const view = render(<Feed cards={[read]} />);
    view.rerender(<Feed cards={[read, { key: "b", top: 90, height: 50 }]} running="b" />);
    expect(moveTo).not.toHaveBeenCalled();
    expect(api.missed).toBe(true);
    act(() => api.goToNew());
    expect(moveTo).toHaveBeenCalledWith("b");
    expect(api.following).toBe(true);
  });

  it("follows a queued answer when nothing open is being read", () => {
    render(<Feed cards={[{ key: "b", top: 0, height: 50 }]} running="b" />);
    expect(moveTo).toHaveBeenCalledWith("b");
    expect(api.missed).toBe(false);
  });
});
