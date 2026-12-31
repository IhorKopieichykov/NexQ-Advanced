import { act, fireEvent, render } from "@testing-library/react";
import { startTransition, useState } from "react";
import { flushSync } from "react-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useFeedScroll, type FeedScrollInput, type RunningAnswer } from "./useFeedScroll";

// jsdom has no layout: each card says where it is, against a list 100 px tall.
const VIEW = { top: 0, bottom: 100 };

let api: ReturnType<typeof useFeedScroll>;
const scrollTo = vi.fn();
const scrollBy = vi.fn();

interface Card { key: string; top: number; height: number }

type Props = Partial<FeedScrollInput> & { cards: Card[]; spacerTop?: number };

function Feed({ cards, spacerTop = 0, ...input }: Props) {
  api = useFeedScroll({ running: [], ...input });
  return (
    <div ref={api.listRef} data-list onPointerDown={api.onPointerDown} onWheel={api.onWheel} onScroll={api.onScroll}>
      {cards.map((c) => <div key={c.key} data-feed-key={c.key} data-top={c.top} data-height={c.height} />)}
      <div ref={api.spacerRef} data-spacer data-top={spacerTop} data-height={0} />
    </div>
  );
}

beforeEach(() => {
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
  vi.clearAllMocks();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const short: Card = { key: "a", top: 0, height: 80 };
/** Runs past the bottom of the list: its end is out of sight. */
const long: Card = { key: "a", top: 0, height: 300 };
const below: Card = { key: "b", top: 310, height: 40 };

const NOTHING: RunningAnswer[] = [];
/** The answer of a card, started by the queue and with its first words. */
const on = (key: string, more: Partial<RunningAnswer> = {}): RunningAnswer => ({ key, requestId: `r-${key}`, asked: false, words: true, ...more });

/** The queue starts "b" and its first words arrive. */
function queueAnswers(first: Card, next: Card) {
  const view = render(<Feed cards={[first]} latest="a" />);
  scrollTo.mockClear();
  view.rerender(<Feed cards={[first, next]} latest="a" running={[on("b", { words: false })]} />);
  view.rerender(<Feed cards={[first, next]} latest="a" running={[on("b")]} />);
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
  });

  it("waits for the first words of an answer the queue started", () => {
    const view = render(<Feed cards={[short]} latest="a" />);
    scrollTo.mockClear();
    view.rerender(<Feed cards={[short, below]} latest="a" running={[on("b", { words: false })]} />);
    expect(scrollTo).not.toHaveBeenCalled();
  });

  it("stays on a long answer still being read, and counts the new one", () => {
    queueAnswers(long, below);
    expect(scrollTo).not.toHaveBeenCalled();
    expect(api.unseen).toBe(1);
  });

  it("forgets the new answer once its start has been on screen", () => {
    const view = queueAnswers(long, below);
    view.rerender(<Feed cards={[{ ...long, top: -280 }, { ...below, top: 30 }]} latest="a" running={[on("b")]} />);
    expect(api.unseen).toBe(0);
  });

  it("goes at once to an answer the user asked for", () => {
    const view = render(<Feed cards={[long]} latest="a" />);
    view.rerender(<Feed cards={[long, below]} latest="a" running={[on("b", { asked: true })]} />);
    expect(scrollTo).toHaveBeenLastCalledWith({ top: 310, behavior: "smooth" });
  });

  it("decides once for each answer", () => {
    const view = queueAnswers(long, below);
    view.rerender(<Feed cards={[{ ...long, height: 90 }, below]} latest="a" running={[on("b")]} />);
    expect(scrollTo).not.toHaveBeenCalled();
  });

  it("does not move while the mouse is held on the list", () => {
    const view = render(<Feed cards={[short]} latest="a" />);
    scrollTo.mockClear();
    fireEvent.pointerDown(api.listRef.current!);
    view.rerender(<Feed cards={[short, below]} latest="a" running={[on("b")]} />);
    expect(scrollTo).not.toHaveBeenCalled();
    expect(api.unseen).toBe(1);
  });

  it("does not move away from selected text", () => {
    const view = render(<Feed cards={[short]} latest="a" />);
    scrollTo.mockClear();
    vi.spyOn(window, "getSelection").mockReturnValue({ isCollapsed: false, anchorNode: api.listRef.current } as unknown as Selection);
    view.rerender(<Feed cards={[short, below]} latest="a" running={[on("b")]} />);
    expect(scrollTo).not.toHaveBeenCalled();
  });

  it("goes to the latest answer when asked to", () => {
    queueAnswers(long, below);
    act(() => api.goToLatest());
    expect(scrollTo).toHaveBeenLastCalledWith({ top: 310, behavior: "smooth" });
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
      api = useFeedScroll({ running: NOTHING, latest: "a" });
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

/** The list really scrolls: cards say where they are in it, and move up as it goes down. */
function scrollingList() {
  vi.useFakeTimers();
  const list = () => api.listRef.current!;
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    if (this.hasAttribute("data-list")) return VIEW as DOMRect;
    const top = Number(this.dataset.top) - (this.closest("[data-list]")?.scrollTop ?? 0);
    return { top, bottom: top + Number(this.dataset.height) } as DOMRect;
  });
  scrollTo.mockImplementation(function (this: HTMLElement, { top }: { top: number }) {
    this.scrollTop = top;
    fireEvent.scroll(this);
  });
  return list;
}

const later = (ms: number) => act(() => vi.advanceTimersByTime(ms));

describe("useFeedScroll with several answers at once", () => {
  let list: () => HTMLElement;
  beforeEach(() => { list = scrollingList(); });
  afterEach(() => {
    scrollTo.mockReset();
    vi.useRealTimers();
  });

  const [a, b, c]: Card[] = [{ key: "a", top: 0, height: 30 }, { key: "b", top: 32, height: 30 }, { key: "c", top: 64, height: 60 }];
  const longA: Card = { key: "a", top: 0, height: 300 };
  const farB: Card = { key: "b", top: 310, height: 40 };

  /** "a" is being written, and `next` begin beside it. */
  function beside(first: Card, ...next: Card[]) {
    const view = render(<Feed cards={[first]} running={[on("a")]} />);
    const cards = [first, ...next];
    view.rerender(<Feed cards={cards} running={cards.map((card) => on(card.key))} />);
    scrollTo.mockClear();
    return { cards, show: (running: RunningAnswer[], shown = cards) => view.rerender(<Feed cards={shown} running={running} />) };
  }

  it("stays while the answer before is written, and offers the one out of sight", () => {
    beside(longA, farB);
    later(5000);
    expect(list().scrollTop).toBe(0);
    expect(api.unseen).toBe(1);
  });

  it("goes on once, a second after the answer before is done, if its end is on screen", () => {
    const { show } = beside(a, b);
    show([on("b")]);
    later(900);
    expect(list().scrollTop).toBe(0);
    later(200);
    expect(list().scrollTop).toBe(32);
    show([]);
    later(5000);
    expect(scrollTo).toHaveBeenCalledTimes(1);
  });

  it("stays when the end of the finished answer is out of sight, and keeps offering the next one", () => {
    const { show } = beside(longA, farB);
    show([on("b")]);
    later(5000);
    expect(list().scrollTop).toBe(0);
    expect(api.unseen).toBe(1);
  });

  it("goes on to one that was done before the first", () => {
    const { show } = beside(a, b);
    show([on("a")]);
    later(5000);
    expect(list().scrollTop).toBe(0);
    show([]);
    later(1100);
    expect(list().scrollTop).toBe(32);
  });

  it("never goes on by itself from one waiting answer to the next", () => {
    const { show } = beside(a, b, c);
    show([on("a")]);
    show([]);
    later(10_000);
    expect(list().scrollTop).toBe(32);
    expect(scrollTo).toHaveBeenCalledTimes(1);
  });

  it("follows three answers in the order of their cards", () => {
    const { show } = beside(a, b, c);
    show([on("b"), on("c")]);
    later(1100);
    expect(list().scrollTop).toBe(32);
    later(5000);
    show([on("c")]);
    later(1100);
    expect(list().scrollTop).toBe(64);
    expect(scrollTo).toHaveBeenCalledTimes(2);
  });

  it("keeps the turn of a waiting answer when a new one begins in that second", () => {
    const { cards, show } = beside(a, b);
    show([on("b")]);
    later(500);
    show([on("b"), on("c")], [...cards, c]);
    expect(list().scrollTop).toBe(0);
    later(600);
    expect(list().scrollTop).toBe(32);
  });

  it("starts with the upper card when the lower one has its words first", () => {
    const view = render(<Feed cards={[a, b]} running={[on("a", { words: false }), on("b")]} />);
    later(5000);
    expect(scrollTo).not.toHaveBeenCalled();
    view.rerender(<Feed cards={[a, b]} running={[on("a"), on("b")]} />);
    expect(scrollTo).toHaveBeenCalledTimes(1);
    expect(list().scrollTop).toBe(0);
  });

  it("goes at once to an answer the user asks for, and not back to one that waited", () => {
    const { cards, show } = beside(a, b);
    show([on("a"), on("b"), on("c", { asked: true, words: false })], [...cards, c]);
    expect(list().scrollTop).toBe(64);
    show([], [...cards, c]);
    later(5000);
    expect(scrollTo).toHaveBeenCalledTimes(1);
  });

  it("does not go on while text is selected", () => {
    const { show } = beside(a, b);
    vi.spyOn(window, "getSelection").mockReturnValue({ isCollapsed: false, anchorNode: list() } as unknown as Selection);
    show([on("b")]);
    later(5000);
    expect(list().scrollTop).toBe(0);
  });

  it("leads to the waiting answer by the button, and then leaves the list alone", () => {
    const { show } = beside(longA, farB);
    act(() => api.goToLatest());
    expect(list().scrollTop).toBe(310);
    expect(api.unseen).toBe(0);
    show([on("b")]);
    later(5000);
    expect(scrollTo).toHaveBeenCalledTimes(1);
  });
});

describe("useFeedScroll keeps what is read in its place", () => {
  let list: () => HTMLElement;
  beforeEach(() => { list = scrollingList(); });
  afterEach(() => {
    scrollTo.mockReset();
    vi.useRealTimers();
  });

  /** "b" is read at the top of the view, "a" is above it and still being written. */
  const cards = (heightOfA: number, heightOfB = 400): Card[] =>
    [{ key: "a", top: 0, height: heightOfA }, { key: "b", top: heightOfA, height: heightOfB }];
  const running = [on("a"), on("b")];

  function reading() {
    const view = render(<Feed cards={cards(300)} running={running} latest="b" />);
    later(1000);
    expect(list().scrollTop).toBe(300);
    return (shown: Card[]) => view.rerender(<Feed cards={shown} running={running} latest="b" />);
  }

  it("when a card above it grows", () => {
    const show = reading();
    show(cards(340));
    expect(list().scrollTop).toBe(340);
    show(cards(350));
    expect(list().scrollTop).toBe(350);
  });

  it("also when it grew before the list told that it had moved", () => {
    const show = reading();
    // The cards change, and the scroll event of an earlier move comes before anything else.
    list().querySelector<HTMLElement>('[data-feed-key="a"]')!.dataset.height = "340";
    list().querySelector<HTMLElement>('[data-feed-key="b"]')!.dataset.top = "340";
    fireEvent.scroll(list());
    expect(list().scrollTop).toBe(340);
    show(cards(340));
    expect(list().scrollTop).toBe(340);
  });

  it("when a card above it gets shorter and the list is cut to its new end", () => {
    const show = reading();
    // The browser has pulled the list up by itself.
    list().scrollTop = 265;
    show(cards(265));
    expect(list().scrollTop).toBe(265);
  });

  it("and does not follow the words of the card that is read", () => {
    const show = reading();
    show(cards(300, 700));
    expect(list().scrollTop).toBe(300);
  });

  it("but never works against the wheel", () => {
    const show = reading();
    fireEvent.wheel(list(), { deltaY: 60 });
    show(cards(340));
    expect(list().scrollTop).toBe(300);
  });

  it("and arrives at the card although one above it grew on the way", () => {
    scrollTo.mockImplementation(function (this: HTMLElement) { this.scrollTop = 120; });
    const view = render(<Feed cards={cards(300)} running={running} latest="b" />);
    view.rerender(<Feed cards={cards(340)} running={running} latest="b" />);
    expect(list().scrollTop).toBe(120);
    later(200);
    expect(list().scrollTop).toBe(340);
  });
});

describe("useFeedScroll magnet", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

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
