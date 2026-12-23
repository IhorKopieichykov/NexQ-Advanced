import { act, fireEvent, render } from "@testing-library/react";
import { startTransition, useState } from "react";
import { flushSync } from "react-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useFeedScroll, type FeedScrollInput } from "./useFeedScroll";

// jsdom has no layout: each card says where it is, against a list 100 px tall.
const VIEW = { top: 0, bottom: 100 };

let api: ReturnType<typeof useFeedScroll>;
const moveTo = vi.fn();
const showOnly = vi.fn();
const scrollTo = vi.fn();
const scrollBy = vi.fn();

interface Card { key: string; top: number; height: number }

type Props = Partial<FeedScrollInput> & { cards: Card[]; spacerTop?: number };

function Feed({ cards, spacerTop = 0, ...input }: Props) {
  api = useFeedScroll({ asked: false, words: false, moveTo, showOnly, ...input });
  return (
    <div ref={api.listRef} data-list onPointerDown={api.onPointerDown} onWheel={api.onWheel} onScroll={api.onScroll}>
      {cards.map((c) => <div key={c.key} data-feed-key={c.key} data-top={c.top} data-height={c.height} />)}
      <div ref={api.spacerRef} data-spacer data-top={spacerTop} data-height={0} />
    </div>
  );
}

/** The list has stopped moving. */
const arrive = () => act(() => vi.advanceTimersByTime(200));

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("CSS", { escape: (s: string) => s });
  HTMLElement.prototype.scrollTo = scrollTo;
  HTMLElement.prototype.scrollBy = scrollBy;
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(100);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    if (this.hasAttribute("data-list")) return VIEW as DOMRect;
    const top = Number(this.dataset.top);
    return { top, bottom: top + Number(this.dataset.height) } as DOMRect;
  });
});

afterEach(() => {
  vi.useRealTimers();
  vi.clearAllMocks();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const short: Card = { key: "a", top: 0, height: 80 };
/** Runs past the bottom of the list: its end is out of sight. */
const long: Card = { key: "a", top: 0, height: 300 };
const below: Card = { key: "b", top: 310, height: 40 };

/** The queue starts "b" and its first words arrive. */
function queueAnswers(first: Card, next: Card) {
  const view = render(<Feed cards={[first]} latest="a" />);
  moveTo.mockClear();
  scrollTo.mockClear();
  view.rerender(<Feed cards={[first, next]} latest="a" running="b" requestId="r2" />);
  view.rerender(<Feed cards={[first, next]} latest="a" running="b" requestId="r2" words />);
  return view;
}

describe("useFeedScroll", () => {
  it("opens on the start of the newest answer", () => {
    render(<Feed cards={[short]} latest="a" />);
    expect(scrollTo).toHaveBeenCalledWith({ top: 0, behavior: "auto" });
  });

  it("goes to the start of a new answer when the end of the previous one is on screen", () => {
    queueAnswers(short, { key: "b", top: 90, height: 40 });
    expect(scrollTo).toHaveBeenLastCalledWith({ top: 90, behavior: "smooth" });
    expect(api.unseen).toBe(0);
    // Closing the card before it now would leave nothing to scroll through.
    expect(moveTo).not.toHaveBeenCalled();
    arrive();
    expect(moveTo).toHaveBeenCalledWith("b");
    expect(scrollTo).toHaveBeenLastCalledWith({ top: 90, behavior: "auto" });
  });

  it("keeps the cards open when the user takes the list over on the way", () => {
    queueAnswers(short, { key: "b", top: 90, height: 40 });
    fireEvent.wheel(api.listRef.current!, { deltaY: -60 });
    arrive();
    expect(moveTo).not.toHaveBeenCalled();
  });

  it("waits for the first words of an answer the queue started", () => {
    const view = render(<Feed cards={[short]} latest="a" />);
    moveTo.mockClear();
    view.rerender(<Feed cards={[short, below]} latest="a" running="b" requestId="r2" />);
    expect(moveTo).not.toHaveBeenCalled();
  });

  it("stays on a long answer still being read, and counts the new one", () => {
    queueAnswers(long, below);
    expect(moveTo).not.toHaveBeenCalled();
    expect(scrollTo).not.toHaveBeenCalled();
    expect(api.unseen).toBe(1);
  });

  it("forgets the new answer once its start has been on screen", () => {
    const view = queueAnswers(long, below);
    view.rerender(<Feed cards={[{ ...long, top: -280 }, { ...below, top: 30 }]} latest="a" running="b" requestId="r2" words />);
    expect(api.unseen).toBe(0);
  });

  it("goes at once to an answer the user asked for", () => {
    const view = render(<Feed cards={[long]} latest="a" />);
    view.rerender(<Feed cards={[long, below]} latest="a" running="b" requestId="r2" asked />);
    arrive();
    expect(moveTo).toHaveBeenCalledWith("b");
  });

  it("decides once for each answer", () => {
    const view = queueAnswers(long, below);
    view.rerender(<Feed cards={[{ ...long, height: 90 }, below]} latest="a" running="b" requestId="r2" words />);
    expect(moveTo).not.toHaveBeenCalled();
  });

  it("does not move while the mouse is held on the list", () => {
    const view = render(<Feed cards={[short]} latest="a" />);
    moveTo.mockClear();
    fireEvent.pointerDown(api.listRef.current!);
    view.rerender(<Feed cards={[short, below]} latest="a" running="b" requestId="r2" words />);
    expect(moveTo).not.toHaveBeenCalled();
    expect(api.unseen).toBe(1);
  });

  it("does not move away from selected text", () => {
    const view = render(<Feed cards={[short]} latest="a" />);
    moveTo.mockClear();
    vi.spyOn(window, "getSelection").mockReturnValue({ isCollapsed: false, anchorNode: api.listRef.current } as unknown as Selection);
    view.rerender(<Feed cards={[short, below]} latest="a" running="b" requestId="r2" words />);
    expect(moveTo).not.toHaveBeenCalled();
  });

  it("goes to the latest answer alone when asked to", () => {
    queueAnswers(long, below);
    act(() => api.goToLatest());
    expect(scrollTo).toHaveBeenLastCalledWith({ top: 310, behavior: "smooth" });
    arrive();
    expect(showOnly).toHaveBeenCalledWith("b");
  });

  it("says when the latest answer is entirely below", () => {
    render(<Feed cards={[long, below]} latest="b" />);
    expect(api.above).toBe(true);
  });

  it("leaves room under a short answer so it can start at the top", () => {
    const view = render(<Feed cards={[{ key: "a", top: 0, height: 30 }]} latest="a" spacerTop={30} />);
    const spacer = view.container.querySelector<HTMLElement>("[data-spacer]")!;
    expect(spacer.style.height).toBe("70px");
    view.rerender(<Feed cards={[long]} latest="a" spacerTop={300} />);
    expect(spacer.style.height).toBe("0px");
  });

  // The overlay crashed with "Maximum update depth exceeded" about a second after it opened.
  it("does not loop when the list is measured while a slower update waits", () => {
    let redraw!: (n: number) => void;
    function Redrawn() {
      const [n, setN] = useState(0);
      redraw = setN;
      api = useFeedScroll({ asked: false, words: false, latest: "a", moveTo, showOnly });
      return <div ref={api.listRef} data-list data-n={n}><div data-feed-key="a" data-top={50} data-height={10} /></div>;
    }
    const view = render(<Redrawn />);
    view.container.querySelector<HTMLElement>("[data-feed-key]")!.dataset.top = "200";
    act(() => {
      startTransition(() => api.onScroll());
      flushSync(() => redraw(1));
    });
    expect(api.above).toBe(true);
  });
});

describe("useFeedScroll magnet", () => {
  /** The wheel moves the list, which stops with these cards there. */
  function wheelStops(deltaY: number, ...tops: number[]) {
    render(<Feed cards={tops.map((top, i) => ({ key: `${i}`, top, height: 400 }))} />);
    fireEvent.wheel(api.listRef.current!, { deltaY });
    fireEvent.scroll(api.listRef.current!);
    act(() => vi.advanceTimersByTime(200));
  }

  it("finishes the way to a card's top just ahead", () => {
    wheelStops(60, -300, 50);
    expect(scrollBy).toHaveBeenCalledWith({ top: 50, behavior: "smooth" });
  });

  it("does the same going up", () => {
    wheelStops(-60, -50, 360);
    expect(scrollBy).toHaveBeenCalledWith({ top: -50, behavior: "smooth" });
  });

  it("never pulls back to the top the wheel has just left", () => {
    wheelStops(60, -62, 344);
    expect(scrollBy).not.toHaveBeenCalled();
  });

  it("leaves a card's top that is still far", () => {
    wheelStops(60, -100, 200);
    expect(scrollBy).not.toHaveBeenCalled();
  });

  it("does not act on a list moved by its scrollbar", () => {
    render(<Feed cards={[{ key: "a", top: 50, height: 400 }]} />);
    fireEvent.wheel(api.listRef.current!, { deltaY: 60 });
    fireEvent.pointerDown(api.listRef.current!);
    fireEvent.scroll(api.listRef.current!);
    act(() => vi.advanceTimersByTime(200));
    expect(scrollBy).not.toHaveBeenCalled();
  });
});
