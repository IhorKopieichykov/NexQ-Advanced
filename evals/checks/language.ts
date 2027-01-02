import type { CheckResult } from "./result.ts";

export type Language = "en" | "ru" | "uk";

/** Letters and common words that one of the two languages has and the other does not. */
const ONLY = {
  ru: { letters: /[ыэъё]/, words: new Set("и что это как если или когда только нет он она они был была было были есть между чтобы после чем также может можно нужно".split(" ")) },
  uk: { letters: /[іїєґ]/, words: new Set("та що це як якщо або коли тільки немає він вона вони був була було були є між щоб після ніж також може можна треба потрібно".split(" ")) },
};
// In both lists they would tell nothing.
for (const word of ONLY.ru.words) if (ONLY.uk.words.delete(word)) ONLY.ru.words.delete(word);

/** The least share of Cyrillic letters: English terms are fine in a Russian answer. */
const CYRILLIC_SHARE = 0.4;
/** Words of the other language that are more than a slip. */
const MIXED_WORDS = 3;

const withoutCode = (text: string) => text.replace(/```[\s\S]*?(```|$)/g, " ").replace(/`[^`]*`/g, " ");

/** Whether the answer is in the language of the question. Code does not count. */
export function checkLanguage(expected: Language, text: string): CheckResult {
  const plain = withoutCode(text).toLowerCase();
  const cyrillic = plain.match(/[а-яёіїєґ]/g)?.length ?? 0;
  const latin = plain.match(/[a-z]/g)?.length ?? 0;
  if (cyrillic + latin === 0) return { pass: true, reason: "no words" };
  const share = cyrillic / (cyrillic + latin);
  if (expected === "en") return { pass: cyrillic === 0, reason: cyrillic === 0 ? "in English" : "has Cyrillic letters" };
  if (share < CYRILLIC_SHARE) return { pass: false, reason: `expected ${expected}, the answer is mostly in English` };

  const words = plain.match(/[а-яёіїєґ'’]+/g) ?? [];
  const of = (language: "ru" | "uk") => words.filter((word) => ONLY[language].letters.test(word) || ONLY[language].words.has(word)).length;
  const other = expected === "ru" ? "uk" : "ru";
  const [own, foreign] = [of(expected), of(other)];
  const pass = foreign <= own && foreign < MIXED_WORDS;
  return { pass, reason: pass ? `in ${expected}` : `expected ${expected}, ${foreign} word(s) are ${other} and ${own} are ${expected}` };
}
