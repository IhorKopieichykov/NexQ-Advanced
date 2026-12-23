// The feed's scroll. It moves in one step, to the start of a new answer, and only when
// the end of the previous answer is on screen: otherwise that one is still being read.
// It never chases the words as they arrive. A wheel that stops just short of a card's top
// is finished for it: our own magnet, since CSS scroll snap held the list inside tall cards.

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

/** How far off an edge still counts as being there. */
const SLACK_PX = 30;
/** How near a card's top has to be, ahead of the wheel, to be pulled to. */
const MAGNET_PX = 80;
/** The wheel has stopped after this long without the list moving. */
const SETTLE_MS = 150;

const cardOf = (list: HTMLElement, key: string) =>
  list.querySelector<HTMLElement>(`[data-feed-key="${CSS.escape(key)}"]`);

function isEndVisible(list: HTMLElement, card: HTMLElement): boolean {
  const view = list.getBoundingClientRect();
  const { bottom } = card.getBoundingClientRect();
  return bottom > view.top && bottom <= view.bottom + SLACK_PX;
}

function isStartVisible(list: HTMLElement, card: HTMLElement): boolean {
  const view = list.getBoundingClientRect();
  const { top } = card.getBoundingClientRect();
  return top >= view.top - SLACK_PX && top < view.bottom - SLACK_PX;
}

function isSelecting(list: HTMLElement): boolean {
  const selection = window.getSelection();
  return !!selection && !selection.isCollapsed && list.contains(selection.anchorNode);
}

/** Only ever onwards: pulling back would hold the list at a card's top. */
function pullOnwards(list: HTMLElement, direction: number) {
  const { top } = list.getBoundingClientRect();
  for (const card of list.querySelectorAll<HTMLElement>("[data-feed-key]")) {
    const ahead = (card.getBoundingClientRect().top - top) * direction;
    if (ahead > 1 && ahead <= MAGNET_PX) {
      list.scrollBy?.({ top: ahead * direction, behavior: "smooth" });
      return;
    }
  }
}

export interface FeedScrollInput {
  /** The card being answered. */
  running?: string;
  /** The attempt at it. */
  requestId?: string;
  /** The user asked for that answer, so the feed goes to it at once. */
  asked: boolean;
  /** The answer being written has its first words. */
  words: boolean;
  /** The newest answered card when the feed appeared. */
  latest?: string;
  /** The feed has gone to a card: the ones opened for you before it close. */
  moveTo: (key: string) => void;
  /** Leaves this card as the only open one. */
  showOnly: (key: string) => void;
}

export function useFeedScroll({ running, requestId, asked, words, latest, moveTo, showOnly }: FeedScrollInput) {
  const listRef = useRef<HTMLDivElement>(null);
  /** Empty room under the cards, so a new answer can start at the top before it is long. */
  const spacerRef = useRef<HTMLDivElement>(null);
  const [jump, setJump] = useState(() => (latest ? { key: latest, smooth: false } : null));
  const pinned = useRef(jump?.key);
  const newest = useRef(latest);
  const arrived = useRef<string | undefined>(undefined);
  const unseen = useRef(new Set<string>());
  const pressed = useRef(false);
  /** Where the wheel is going. Zero when the list is moved any other way. */
  const wheel = useRef(0);
  const settle = useRef<ReturnType<typeof setTimeout>>();
  /**
   * Cards to close once the list has arrived. Closing them first takes away the distance
   * there is to travel, so the list would jump there instead of scrolling.
   */
  const afterwards = useRef<(() => void) | null>(null);
  const [view, setView] = useState({ unseen: 0, above: false });
  const measured = useRef(view);

  const place = useCallback(() => {
    const list = listRef.current;
    const spacer = spacerRef.current;
    if (!list || !spacer) return;
    const card = pinned.current ? cardOf(list, pinned.current) : null;
    const filled = card ? spacer.getBoundingClientRect().top - card.getBoundingClientRect().top : 0;
    const height = `${card ? Math.max(0, list.clientHeight - filled) : 0}px`;
    if (spacer.style.height !== height) spacer.style.height = height;
  }, []);

  const measure = useCallback(() => {
    const list = listRef.current;
    if (!list) return;
    for (const key of unseen.current) {
      const card = cardOf(list, key);
      if (!card || isStartVisible(list, card)) unseen.current.delete(key);
    }
    const card = newest.current ? cardOf(list, newest.current) : null;
    const next = {
      unseen: unseen.current.size,
      above: !!card && card.getBoundingClientRect().top >= list.getBoundingClientRect().bottom - SLACK_PX,
    };
    const previous = measured.current;
    if (next.unseen === previous.unseen && next.above === previous.above) return;
    // A value, never an updater: React runs a waiting updater again on every render, and one
    // that builds a new object each time makes this layout effect loop until React gives up.
    measured.current = next;
    setView(next);
  }, []);

  /** Runs once the list has been still for a moment. */
  const arrive = useCallback(() => {
    clearTimeout(settle.current);
    settle.current = setTimeout(() => {
      const direction = wheel.current;
      wheel.current = 0;
      const close = afterwards.current;
      afterwards.current = null;
      if (close && pinned.current) {
        close();
        // The same card, now with less above it: back to its top before the screen is drawn.
        setJump({ key: pinned.current, smooth: false });
      } else if (direction && listRef.current) {
        pullOnwards(listRef.current, direction);
      }
    }, SETTLE_MS);
  }, []);
  useEffect(() => () => clearTimeout(settle.current), []);

  const onScroll = useCallback(() => {
    measure();
    arrive();
  }, [measure, arrive]);

  const goTo = useCallback((key: string, close: () => void) => {
    wheel.current = 0;
    pinned.current = key;
    afterwards.current = close;
    setJump({ key, smooth: true });
    // A list already there does not scroll, so nothing else would start the wait.
    arrive();
  }, [arrive]);

  /** The user has taken the list over: it must not be moved back under them. */
  const takeOver = useCallback(() => {
    wheel.current = 0;
    afterwards.current = null;
  }, []);

  // A new answer: the moment to decide, once, whether to go to it.
  useLayoutEffect(() => {
    const list = listRef.current;
    const id = requestId ?? running;
    if (!list || !running || !id || arrived.current === id || !(asked || words)) return;
    arrived.current = id;
    const before = newest.current ? cardOf(list, newest.current) : null;
    newest.current = running;
    if (asked || (!pressed.current && !isSelecting(list) && (!before || isEndVisible(list, before)))) {
      goTo(running, () => moveTo(running));
    } else {
      unseen.current.add(running);
    }
  }, [running, requestId, asked, words, moveTo, goTo]);

  // Runs once the cards the jump closes are redrawn.
  useLayoutEffect(() => {
    const list = listRef.current;
    const card = list && jump ? cardOf(list, jump.key) : null;
    if (!list || !card || !jump) return;
    place();
    const top = list.scrollTop + card.getBoundingClientRect().top - list.getBoundingClientRect().top;
    const still = !jump.smooth || window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    list.scrollTo?.({ top, behavior: still ? "auto" : "smooth" });
  }, [jump, place]);

  useLayoutEffect(() => {
    place();
    measure();
  });

  // Cards also change height without the feed being redrawn.
  const contentRef = useRef<ResizeObserver | null>(null);
  const observeContent = useCallback((el: HTMLElement | null) => {
    contentRef.current?.disconnect();
    contentRef.current = null;
    if (!el || typeof ResizeObserver === "undefined") return;
    contentRef.current = new ResizeObserver(() => {
      place();
      measure();
    });
    contentRef.current.observe(el);
    // The list itself: the room under the cards is counted from its height.
    if (el.parentElement) contentRef.current.observe(el.parentElement);
  }, [place, measure]);

  // Nothing moves while the mouse is held, wherever it is let go.
  useEffect(() => {
    const release = () => { pressed.current = false; };
    window.addEventListener("pointerup", release);
    window.addEventListener("pointercancel", release);
    return () => {
      window.removeEventListener("pointerup", release);
      window.removeEventListener("pointercancel", release);
    };
  }, []);

  const goToLatest = useCallback(() => {
    const key = newest.current;
    if (!key) return;
    goTo(key, () => showOnly(key));
  }, [showOnly, goTo]);

  return {
    listRef,
    spacerRef,
    observeContent,
    onScroll,
    onWheel: useCallback((e: { deltaY: number }) => {
      takeOver();
      wheel.current = Math.sign(e.deltaY);
    }, [takeOver]),
    // The scrollbar and the keys move the list exactly where they are told.
    onKeyDown: takeOver,
    onPointerDown: useCallback(() => {
      pressed.current = true;
      takeOver();
    }, [takeOver]),
    goToLatest,
    /** Answers that started below and were never seen. */
    unseen: view.unseen,
    /** The newest answer is entirely below the view. */
    above: view.above,
  };
}
