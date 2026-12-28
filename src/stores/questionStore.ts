import { create } from "zustand";
import type { LiveAnswerEvent, LiveQuestion, LiveQuestionQueue } from "../lib/types";

interface QuestionState {
  /** The meeting's questions as the backend keeps them, oldest first. */
  questions: LiveQuestion[];
  /** What the backend last sent: the questions, which of them wait, and the running answer. */
  queue: LiveQuestionQueue | null;
  /** How every attempt of the meeting ended, oldest first. */
  answers: LiveAnswerEvent[];
  addAnswer: (answer: LiveAnswerEvent) => void;
  setQueue: (queue: LiveQuestionQueue) => void;
  clear: () => void;
}

/** The question asked last. */
export const latestQuestion = ({ questions }: QuestionState): LiveQuestion | undefined => questions[questions.length - 1];

/** A mirror: which sentences are questions, and in what order they are answered, is decided in the backend. */
export const useQuestionStore = create<QuestionState>((set) => ({
  questions: [],
  queue: null,
  answers: [],
  addAnswer: (answer) => set(({ answers }) => ({ answers: [...answers, answer] })),
  setQueue: (queue) => set({ queue, questions: queue.questions }),
  clear: () => set({ questions: [], queue: null, answers: [] }),
}));
