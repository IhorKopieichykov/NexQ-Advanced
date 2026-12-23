import { create } from "zustand";
import type { DetectedQuestion, LiveAnswerEvent, LiveQuestionQueue } from "../lib/types";

export function questionWords(text: string): string {
  return text.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, " ").trim();
}

export interface TrackedQuestion extends DetectedQuestion {
  id: string;
  segmentId?: string;
  /** When the question first appeared: its place among the cards. */
  addedAt: number;
}

/** A turn signal can revise only the tentative (early) question from its own line. */
export interface AutoAnswerRef {
  id: string;
  segmentId: string;
  question: string;
  early: boolean;
}

interface QuestionState {
  questions: TrackedQuestion[];
  queue: LiveQuestionQueue | null;
  /** Questions the detector took back. Their cards stay. */
  withdrawn: TrackedQuestion[];
  /** How every attempt of the meeting ended, oldest first. */
  answers: LiveAnswerEvent[];
  addAnswer: (answer: LiveAnswerEvent) => void;
  addQuestion: (question: DetectedQuestion, segmentId?: string, revision?: number) => TrackedQuestion;
  checkLine: (id: string, text: string) => boolean;
  markSubmitted: (id: string) => boolean;
  wasSubmitted: (id: string) => boolean;
  skipVisibleQuestions: () => void;
  dismiss: (id: string) => void;
  setQueue: (queue: LiveQuestionQueue) => void;
  clear: () => void;
}

const checkedText = new Map<string, string>();
const submitted = new Set<string>();
const dismissed = new Set<string>();

export const useQuestionStore = create<QuestionState>((set, get) => ({
  questions: [],
  queue: null,
  withdrawn: [],
  answers: [],

  addAnswer: (answer) => set(({ answers }) => ({ answers: [...answers, answer] })),

  addQuestion: (question, segmentId, revision = 0) => {
    const id = JSON.stringify([segmentId ?? [question.source, question.timestamp_ms, question.speaker_tag], questionWords(question.text), revision]);
    const tracked = { ...question, id, segmentId, addedAt: Date.now() };
    if (dismissed.has(id)) return tracked;
    const questions = get().questions;
    const latest = questions[0];
    const sameAsker = latest && (!latest.speakerKey || !question.speakerKey || latest.speakerKey === question.speakerKey);
    const known = questions.find((q) => q.id === id) ?? (sameAsker && latest.text === question.text ? latest : undefined);
    if (known) {
      if (!question.speakerKey || question.speakerKey === known.speakerKey) return known;
      const updated = { ...known, speakerKey: question.speakerKey };
      set({ questions: questions.map((q) => q === known ? updated : q) });
      return updated;
    }
    // A candidate not sent yet gives way to a longer form of itself. Any other
    // question of the line is a question of its own.
    const words = questionWords(question.text);
    const kept = questions.filter((q) => !segmentId || q.segmentId !== segmentId || submitted.has(q.id)
      || !words.startsWith(questionWords(q.text)));
    set({ questions: [tracked, ...kept] });
    return tracked;
  },

  checkLine: (id, text) => {
    if (checkedText.get(id) === text) return false;
    checkedText.set(id, text);
    return true;
  },

  markSubmitted: (id) => {
    if (submitted.has(id) || dismissed.has(id)) return false;
    submitted.add(id);
    return true;
  },
  wasSubmitted: (id) => submitted.has(id) || dismissed.has(id),
  skipVisibleQuestions: () => get().questions.forEach((q) => submitted.add(q.id)),
  dismiss: (id) => {
    dismissed.add(id);
    set(({ questions, withdrawn }) => ({
      questions: questions.filter((q) => q.id !== id),
      withdrawn: [...withdrawn, ...questions.filter((q) => q.id === id)],
    }));
  },
  setQueue: (queue) => set({ queue }),
  clear: () => {
    checkedText.clear();
    submitted.clear();
    dismissed.clear();
    set({ questions: [], withdrawn: [], queue: null, answers: [] });
  },
}));
