import { readWritten, type Case } from "../cases.ts";

export interface ClassifierCase extends Case {
  /** The last sentence of the other side before the target. */
  previous: string | null;
  target: string;
  expect: {
    /** Every category that fits. */
    category: string[];
    /** Whether the target is the rest of `previous`, which the speech recognizer cut in two. */
    continues: boolean;
  };
}

/** With the optional fields filled in. */
export function readClassifierCases(folder: string): ClassifierCase[] {
  return readWritten<ClassifierCase>(folder).map((one) => ({
    ...one,
    tags: one.tags ?? [],
    talk: one.talk ?? [],
    previous: one.previous ?? null,
    expect: { ...one.expect, continues: one.expect?.continues ?? false },
  }));
}
