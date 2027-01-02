// An answer has two results: what it says and how it is laid out.

import { readMarker, type Markers } from "../../checks/marker.ts";
import { failedChecks } from "../run.ts";
import type { AnswerResult, AnswersRun } from "./run.ts";

export const FORM = ["form"];

export const contentMistakes = (result: Pick<AnswerResult, "checks">): string[] => failedChecks(result).filter((name) => !FORM.includes(name));
export const rightContent = (result: Pick<AnswerResult, "checks">): boolean => contentMistakes(result).length === 0;
/** `null` when there is nothing to lay out: the answer is a marker alone. */
export const rightForm = ({ checks }: Pick<AnswerResult, "checks">): boolean | null => checks.form?.pass ?? null;

export const isJudged = ({ reply, verdicts }: Pick<AnswerResult, "reply" | "verdicts">): boolean => reply === null || verdicts !== null;

/** What keeps runs of this block from being a baseline. */
export const unfit = ({ options, results }: AnswersRun): string[] => [
  ...(results.every(isJudged) ? [] : ["a run is not judged"]),
  ...(options.repeat < 3 ? ["every question has to be asked three times"] : []),
];

/** The words of an answer without its marker. */
export function words(text: string, markers: Markers): number {
  return readMarker(text, markers).rest.match(/[\p{L}\d]+(?:['’.-][\p{L}\d]+)*/gu)?.length ?? 0;
}
