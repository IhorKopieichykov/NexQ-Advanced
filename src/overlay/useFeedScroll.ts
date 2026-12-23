// The feed's scroll: follows the answer being written while you stay with it, and
// never pulls you away from an answer you are reading.

import { useCallback, useLayoutEffect, useRef, useState } from "react";

/** How far off an edge still counts as being there. */
const SLACK_PX = 30;

const cardOf = (list: HTMLElement, key: string) =>
  list.querySelector<HTMLElement>(`[data-feed-key="${CSS.escape(key)}"]`);

const isAtEnd = (list: HTMLElement) => list.scrollHeight - list.scrollTop - list.clientHeight < SLACK_PX;

/** The whole card is on screen. */
function isInPlace(list: HTMLElement, card: HTMLElement): boolean {
  const view = list.getBoundingClientRect();
  const box = card.getBoundingClientRect();
  return box.top >= view.top - SLACK_PX && box.bottom <= view.bottom + SLACK_PX;
}

/** A finished answer is open somewhere on screen. */
function isReading(list: HTMLElement): boolean {
  const view = list.getBoundingClientRect();
  return Array.from(list.querySelectorAll<HTMLElement>("[data-feed-reading]")).some((card) => {
    const box = card.getBoundingClientRect();
    return box.bottom > view.top && box.top < view.bottom;
  });
}

/** Scrolls just enough to show the card, keeping its top on screen. */
function reveal(list: HTMLElement, card: HTMLElement) {
  const view = list.getBoundingClientRect();
  const box = card.getBoundingClientRect();
  if (box.top < view.top) list.scrollTop += box.top - view.top;
  else if (box.bottom > view.bottom) list.scrollTop += Math.min(box.bottom - view.bottom, box.top - view.top);
}

export interface FeedScrollInput {
  /** The card being answered. */
  running?: string;
  /** The user asked for that answer, so the feed goes to it. */
  asked: boolean;
  cardCount: number;
  /** Changes whenever the answer being written grows. */
  length: number;
  moveTo: (key: string) => void;
}

export function useFeedScroll({ running, asked, cardCount, length, moveTo }: FeedScrollInput) {
  const listRef = useRef<HTMLDivElement>(null);
  const [following, setFollowingState] = useState(false);
  // The reveal below runs in the commit that decides this, before the state arrives.
  const followingNow = useRef(false);
  const setFollowing = useCallback((value: boolean) => {
    followingNow.current = value;
    setFollowingState(value);
  }, []);
  const [view, setView] = useState({ atEnd: true, hidden: false, unseen: false });
  const measured = useRef(view);
  const atEnd = useRef(true);
  const seen = useRef({ running: undefined as string | undefined, cardCount: 0 });

  const measure = useCallback((arrived = false) => {
    const list = listRef.current;
    if (!list) return;
    atEnd.current = isAtEnd(list);
    const card = running ? cardOf(list, running) : null;
    const previous = measured.current;
    const next = {
      atEnd: atEnd.current,
      hidden: !!card && !isInPlace(list, card),
      unseen: !atEnd.current && (previous.unseen || arrived),
    };
    if (next.atEnd === previous.atEnd && next.hidden === previous.hidden && next.unseen === previous.unseen) return;
    // A value, never an updater: React runs a waiting updater again on every render, and one
    // that builds a new object each time makes this layout effect loop until React gives up.
    measured.current = next;
    setView(next);
  }, [running]);

  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list) return;
    const before = seen.current;
    seen.current = { running, cardCount };
    const arrived = cardCount > before.cardCount;
    // `atEnd` is still from before the new card was drawn.
    const free = atEnd.current && !isReading(list);
    if (running && running !== before.running) {
      const move = asked || free;
      if (move) moveTo(running);
      setFollowing(move);
    } else if (arrived && !running && free) {
      list.scrollTop = list.scrollHeight;
    }
    measure(arrived);
  }, [running, asked, cardCount, moveTo, measure, setFollowing]);

  // Runs after the list is redrawn without its magnet, and again as the answer grows.
  useLayoutEffect(() => {
    const list = listRef.current;
    const card = list && running && followingNow.current ? cardOf(list, running) : null;
    if (list && card) reveal(list, card);
    measure();
  });

  const onScroll = useCallback(() => {
    const list = listRef.current;
    if (!list) return;
    const card = running ? cardOf(list, running) : null;
    if (card) setFollowing(isInPlace(list, card));
    measure();
  }, [running, measure, setFollowing]);

  const goToNew = useCallback(() => {
    const list = listRef.current;
    if (!list) return;
    if (running) {
      moveTo(running);
      setFollowing(true);
    } else {
      list.scrollTop = list.scrollHeight;
    }
  }, [running, moveTo, setFollowing]);

  // With nothing being written there is nothing left to hold in place.
  const onUserScroll = useCallback(() => {
    if (!running) setFollowing(false);
  }, [running, setFollowing]);

  return {
    listRef,
    onScroll,
    onUserScroll,
    /** The position is ours: no magnet, until the user scrolls after the answer ended. */
    held: following,
    goToNew,
    stopFollowing: useCallback(() => setFollowing(false), [setFollowing]),
    following: !!running && following,
    atEnd: view.atEnd,
    /** The answer being written is out of sight and not followed. */
    missed: !!running && !following && view.hidden,
    unseen: view.unseen,
  };
}
