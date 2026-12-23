import { act, render } from "@testing-library/react";
import { startTransition, useState } from "react";
import { flushSync } from "react-dom";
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

  it("does not move when the answer it followed finishes and the queue starts the next", () => {
    const first: Card = { key: "a", top: 0, height: 80 };
    const next: Card = { key: "b", top: 120, height: 50 };
    const view = render(<Feed cards={[first, next]} running="a" />);
    let scrollTop = 0;
    Object.defineProperty(api.listRef.current!, "scrollTop", { get: () => scrollTop, set: (v: number) => { scrollTop = v; } });
    view.rerender(<Feed cards={[{ ...first, reading: true }, next]} running="b" />);
    expect(scrollTop).toBe(0);
    expect(api.missed).toBe(true);
  });

  // WebKitGTK snaps the moment the magnet returns, which pulled a finished answer out of place.
  it("keeps the magnet off after a followed answer ends, until the user scrolls", () => {
    const cards = [{ key: "b", top: 0, height: 50 }];
    const view = render(<Feed cards={cards} running="b" />);
    view.rerender(<Feed cards={cards} />);
    expect(api.held).toBe(true);
    act(() => api.onUserScroll());
    expect(api.held).toBe(false);
  });

  it("follows a queued answer when nothing open is being read", () => {
    render(<Feed cards={[{ key: "b", top: 0, height: 50 }]} running="b" />);
    expect(moveTo).toHaveBeenCalledWith("b");
    expect(api.missed).toBe(false);
  });

  // The overlay crashed with "Maximum update depth exceeded" about a second after it opened.
  it("does not loop when the list is measured while a slower update waits", () => {
    let height = 100;
    vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockImplementation(() => height);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(100);
    let redraw!: (length: number) => void;
    function Redrawn() {
      const [length, setLength] = useState(0);
      redraw = setLength;
      api = useFeedScroll({ asked: false, cardCount: 0, length, moveTo });
      return <div ref={api.listRef} />;
    }
    render(<Redrawn />);
    height = 300;
    act(() => {
      startTransition(() => api.onScroll());
      flushSync(() => redraw(1));
    });
    expect(api.atEnd).toBe(false);
  });
});
