// The feed's scroll. It moves in one step, to the start of a new answer, and only when
// the end of the previous answer is on screen: otherwise that one is still being read.
// An answer that begins while the one before it is being written waits until that one is
// done, and only one of those is gone to: a move never leads to the next one.
// It never chases the words as they arrive, and what is being read stays in its place
// when a card above it grows. A wheel that stops just short of a card's top
// is finished for it: our own magnet, since CSS scroll snap held the list inside tall cards.

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

/** How far off an edge still counts as being there. */
const SLACK_PX = 30;
/** How near a card's top has to be, ahead of the wheel, to be pulled to. */
const MAGNET_PX = 80;
/** The wheel has stopped after this long without the list moving. */
const SETTLE_MS = 150;
/** Time for the last words of an answer before the feed goes on to one that waited for it. */
const GO_ON_MS = 1000;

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

/** Where a card begins in the list, wherever the list is scrolled to. */
const positionIn = (list: HTMLElement, card: HTMLElement) =>
  card.getBoundingClientRect().top - list.getBoundingClientRect().top + list.scrollTop;

function isAbove(list: HTMLElement, key: string, other: string): boolean {
  const [card, otherCard] = [cardOf(list, key), cardOf(list, other)];
  return !!card && !!otherCard && !!(card.compareDocumentPosition(otherCard) & Node.DOCUMENT_POSITION_FOLLOWING);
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

/** An answer on its way. */
export interface RunningAnswer {
  /** Its card. */
  key: string;
  requestId: string;
  /** The user asked for it, so the feed goes to it at once. */
  asked: boolean;
  /** It has its first words. */
  words: boolean;
}

export interface FeedScrollInput {
  running: RunningAnswer[];
  /** The newest answered card when the feed appeared. */
  latest?: string;
}

export function useFeedScroll({ running, latest }: FeedScrollInput) {
  const listRef = useRef<HTMLDivElement>(null);
  /** Empty room under the cards, so a new answer can start at the top before it is long. */
  const spacerRef = useRef<HTMLDivElement>(null);
  const [jump, setJump] = useState(() => (latest ? { key: latest, smooth: false } : null));
  const pinned = useRef(jump?.key);
  const newest = useRef(latest);
  const onTheWay = useRef(running);
  /** The answers the feed went to or passed over, by request: each is decided on once. */
  const decided = useRef(new Set<string>());
  /** The card decided on last: the answer read before the next one. */
  const previous = useRef(latest);
  /** The answers that wait for one before them to be done: their cards, by request. */
  const held = useRef(new Map<string, string>());
  const goingOn = useRef<ReturnType<typeof setTimeout>>();
  const unseen = useRef(new Set<string>());
  const pressed = useRef(false);
  /** Where the wheel is going. Zero when the list is moved any other way. */
  const wheel = useRef(0);
  /** The card the list is on its way to by itself. */
  const moving = useRef<string | null>(null);
  const settle = useRef<ReturnType<typeof setTimeout>>();
  /** The card at the top of the view, where it began and how far the list was, to see that it was pushed away. */
  const anchor = useRef<{ key: string; at: number; scrolled: number } | null>(null);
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

  const dropAnchor = useCallback(() => {
    const list = listRef.current;
    if (!list) return;
    const { top } = list.getBoundingClientRect();
    const cards = list.querySelectorAll<HTMLElement>("[data-feed-key]");
    const card = [...cards].find((c) => c.getBoundingClientRect().bottom > top + 1);
    anchor.current = card ? { key: card.dataset.feedKey!, at: positionIn(list, card), scrolled: list.scrollTop } : null;
  }, []);

  /** The cards above changed: what is read stays where it is, unless the list is moving. */
  const hold = useCallback(() => {
    const list = listRef.current;
    const was = anchor.current;
    const card = list && was ? cardOf(list, was.key) : null;
    if (list && was && card && !moving.current && !wheel.current) {
      const pushed = positionIn(list, card) - was.at;
      // A list that got shorter may have been pulled up to its new end already.
      const cut = list.scrollTop < was.scrolled && list.scrollTop >= list.scrollHeight - list.clientHeight - 1;
      if (Math.abs(pushed) >= 1) list.scrollTop = (cut ? was.scrolled : list.scrollTop) + pushed;
    }
    dropAnchor();
  }, [dropAnchor]);

  const settleSoon = useCallback(() => {
    clearTimeout(settle.current);
    settle.current = setTimeout(() => {
      const list = listRef.current;
      const card = list && moving.current ? cardOf(list, moving.current) : null;
      const direction = wheel.current;
      moving.current = null;
      wheel.current = 0;
      if (!list) return;
      // A card above grew on the way there.
      if (card) {
        list.scrollTop = positionIn(list, card);
        dropAnchor();
        return;
      }
      if (direction) pullOnwards(list, direction);
      hold();
    }, SETTLE_MS);
  }, [dropAnchor, hold]);
  useEffect(() => () => clearTimeout(settle.current), []);

  const onScroll = useCallback(() => {
    // The cards may have grown since the list moved: first back to what was read, then on from there.
    hold();
    measure();
    settleSoon();
  }, [hold, measure, settleSoon]);

  const goTo = useCallback((key: string) => {
    wheel.current = 0;
    pinned.current = key;
    unseen.current.delete(key);
    setJump({ key, smooth: true });
  }, []);

  /** Goes to an answer whose turn it is, unless the one before it is still being read. */
  const decide = useCallback((list: HTMLElement, key: string) => {
    const before = previous.current ? cardOf(list, previous.current) : null;
    previous.current = key;
    if (!pressed.current && !isSelecting(list) && (!before || isEndVisible(list, before))) goTo(key);
    else unseen.current.add(key);
  }, [goTo]);

  /** An answer the feed is at, or one above this card, is still being written. */
  const isWaiting = useCallback((list: HTMLElement, key: string, requestId: string) =>
    onTheWay.current.some((other) =>
      other.requestId !== requestId && (decided.current.has(other.requestId) || isAbove(list, other.key, key))), []);

  /** Those held that wait no longer, in the order of the feed. */
  const freeToGo = useCallback((list: HTMLElement) =>
    [...held.current]
      .filter(([requestId, key]) => !isWaiting(list, key, requestId))
      .sort(([, a], [, b]) => (isAbove(list, a, b) ? -1 : 1)), [isWaiting]);

  /** None of them is gone to any more; the button still leads there. */
  const passOver = useCallback((answers: Iterable<[string, string]>) => {
    for (const [requestId] of [...answers]) {
      held.current.delete(requestId);
      decided.current.add(requestId);
    }
  }, []);

  // A new answer: the moment to decide, once, whether to go to it.
  useLayoutEffect(() => {
    const list = listRef.current;
    onTheWay.current = running;
    if (!list) return;
    for (const { key, requestId, asked, words } of running) {
      if (!(asked || words) || decided.current.has(requestId) || held.current.has(requestId)) continue;
      newest.current = key;
      const inTurn = [...held.current.values()].some((other) => isAbove(list, other, key));
      if (!asked && (inTurn || isWaiting(list, key, requestId))) {
        held.current.set(requestId, key);
        unseen.current.add(key);
        continue;
      }
      decided.current.add(requestId);
      if (asked) {
        passOver(held.current);
        previous.current = key;
        goTo(key);
      } else {
        decide(list, key);
      }
    }
    if (goingOn.current || freeToGo(list).length === 0) return;
    goingOn.current = setTimeout(() => {
      goingOn.current = undefined;
      const free = listRef.current ? freeToGo(listRef.current) : [];
      if (!listRef.current || free.length === 0) return;
      passOver(free);
      decide(listRef.current, free[0][1]);
      previous.current = free[free.length - 1][1];
      measure();
    }, GO_ON_MS);
  }, [running, goTo, decide, isWaiting, freeToGo, passOver, measure]);
  useEffect(() => () => clearTimeout(goingOn.current), []);

  useLayoutEffect(() => {
    const list = listRef.current;
    const card = list && jump ? cardOf(list, jump.key) : null;
    if (!list || !card || !jump) return;
    place();
    moving.current = jump.key;
    settleSoon();
    const top = positionIn(list, card);
    const still = !jump.smooth || window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    list.scrollTo?.({ top, behavior: still ? "auto" : "smooth" });
  }, [jump, place, settleSoon]);

  useLayoutEffect(() => {
    place();
    hold();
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
      hold();
      measure();
    });
    contentRef.current.observe(el);
    // The list itself: the room under the cards is counted from its height.
    if (el.parentElement) contentRef.current.observe(el.parentElement);
  }, [place, hold, measure]);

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
    const latestUnseen = [...unseen.current].pop() ?? newest.current;
    if (!latestUnseen) return;
    passOver(held.current);
    previous.current = latestUnseen;
    goTo(latestUnseen);
  }, [goTo, passOver]);

  return {
    listRef,
    spacerRef,
    observeContent,
    onScroll,
    onWheel: useCallback((e: { deltaY: number }) => {
      moving.current = null;
      wheel.current = Math.sign(e.deltaY);
      settleSoon();
    }, [settleSoon]),
    // The scrollbar and the keys move the list exactly where they are told.
    onKeyDown: useCallback(() => { moving.current = null; wheel.current = 0; }, []),
    onPointerDown: useCallback(() => {
      pressed.current = true;
      moving.current = null;
      wheel.current = 0;
    }, []),
    goToLatest,
    /** Answers that started below and were never seen. */
    unseen: view.unseen,
    /** The newest answer is entirely below the view. */
    above: view.above,
  };
}
