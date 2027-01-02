import { execFileSync, spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import path from "node:path";
import { createInterface } from "node:readline";
import type { Markers } from "../checks/marker.ts";
import type { AnswerCase, Excerpt } from "./answers/cases.ts";
import type { Answered } from "./answers/run.ts";
import type { ClassifierCase } from "./classifier/cases.ts";
import type { Model } from "./models.ts";

/** What an answer is given beside the question and the talk. */
interface AnswerRules {
  documents: boolean;
  earlier_answers: boolean;
}

/** What the app's code says about itself, so that the evals do not repeat it. */
export interface AppInfo {
  categories: ({ name: string; needs_answer: boolean } & AnswerRules)[];
  /** For a question the classifier said nothing about. */
  no_category: AnswerRules;
  classifier: { window_seconds: number; timeout_seconds: number };
  answers: { max_tokens: number; time_limit_ms: number; markers: Markers };
}

export interface Classification {
  system: string;
  user: string;
  /** What the model wrote. */
  reply: string;
  /** `null` when the reply could not be read. */
  category: string | null;
  continues: boolean | null;
  /** Whether a meeting would answer the sentence. */
  answers: boolean;
  took_ms: number;
  tokens: { input: number; output: number };
}

interface Waiting {
  resolve: (result: unknown) => void;
  reject: (error: Error) => void;
}

/**
 * The app's own code in a process of its own (`src-tauri/examples/eval_bridge.rs`).
 * It ends when its input is closed, so it never outlives this process.
 */
export class Bridge {
  #process: ChildProcessWithoutNullStreams;
  #waiting = new Map<number, Waiting>();
  #lastId = 0;
  #ended: Promise<void>;

  /** Builds the bridge from today's code and starts it. */
  static start(repository: string): Bridge {
    const cwd = path.join(repository, "src-tauri");
    const build = ["build", "--quiet", "--example", "eval_bridge", "--message-format", "json-render-diagnostics"];
    const messages = execFileSync("cargo", build, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], maxBuffer: 2 ** 28 });
    const built = messages
      .split("\n")
      .filter(Boolean)
      .map((line) => JSON.parse(line))
      .find((message) => message.target?.name === "eval_bridge" && message.executable);
    if (!built) throw new Error("cargo did not say where it put the bridge");
    return new Bridge(built.executable, cwd);
  }

  private constructor(program: string, cwd: string) {
    this.#process = spawn(program, { cwd });
    this.#process.stderr.pipe(process.stderr);
    this.#process.stdin.on("error", () => {}); // `close` below tells what happened
    createInterface({ input: this.#process.stdout }).on("line", (line) => this.#receive(line));
    this.#ended = new Promise((resolve) => {
      const end = (reason: string) => {
        for (const { reject } of this.#waiting.values()) reject(new Error(reason));
        this.#waiting.clear();
        resolve();
      };
      this.#process.on("error", (error) => end(`The bridge did not start: ${error.message}`));
      this.#process.on("close", (code) => end(`The bridge ended with code ${code}`));
    });
  }

  info(): Promise<AppInfo> {
    return this.#ask("info") as Promise<AppInfo>;
  }

  /** The ids of the models on this model's server. */
  models(model: Model): Promise<string[]> {
    return this.#ask("models", { model }) as Promise<string[]>;
  }

  classify(model: Model, one: Pick<ClassifierCase, "talk" | "previous" | "target">): Promise<Classification> {
    const { talk, previous, target } = one;
    return this.#ask("classify", { model, case: { talk, previous, target } }) as Promise<Classification>;
  }

  answer(model: Model, one: Omit<AnswerCase, "excerpts"> & { excerpts: Excerpt[] }): Promise<Answered> {
    const { category, talk, question, excerpts, earlier_answers } = one;
    return this.#ask("answer", { model, case: { category, talk, question, excerpts, earlier_answers } }) as Promise<Answered>;
  }

  async close(): Promise<void> {
    this.#process.stdin.end();
    await this.#ended;
  }

  #ask(method: string, params?: object): Promise<unknown> {
    if (this.#process.exitCode !== null) return Promise.reject(new Error("The bridge is not running"));
    const id = ++this.#lastId;
    return new Promise((resolve, reject) => {
      this.#waiting.set(id, { resolve, reject });
      this.#process.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
    });
  }

  #receive(line: string): void {
    const { id, result, error } = JSON.parse(line);
    const waiting = this.#waiting.get(id);
    this.#waiting.delete(id);
    if (error === undefined) waiting?.resolve(result);
    else waiting?.reject(new Error(error));
  }
}
