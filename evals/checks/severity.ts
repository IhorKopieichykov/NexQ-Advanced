/** What a mistake in the category does to the meeting, the worst first. */
export const SEVERITIES = ["missed", "extra", "wrong_instruction", "harmless"] as const;

/**
 * - `missed`: a question gets no answer
 * - `extra`: an answer nobody needs
 * - `wrong_instruction`: a question is answered by the rules of another category
 * - `harmless`: no answer is needed and none is given, only the category is wrong
 */
export type Severity = (typeof SEVERITIES)[number];

interface Judged {
  needsAnswer: boolean;
  /** Whether the meeting would answer. */
  answers: boolean;
  rightCategory: boolean;
}

/** `null` when there is no mistake. */
export function severityOf({ needsAnswer, answers, rightCategory }: Judged): Severity | null {
  if (needsAnswer && !answers) return "missed";
  if (!needsAnswer && answers) return "extra";
  if (rightCategory) return null;
  return needsAnswer ? "wrong_instruction" : "harmless";
}
