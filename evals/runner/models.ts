import { readFileSync } from "node:fs";
import { parse } from "yaml";
import type { Bridge } from "./bridge.ts";

export interface Model {
  provider: string;
  model: string;
  base_url?: string;
}

interface ModelsFile {
  use: Record<string, string>;
  models: Record<string, Model>;
}

/** The model called `name`, or the one this block uses. */
export function readModel(file: string, block: string, name?: string): { name: string; model: Model } {
  const { use, models } = parse(readFileSync(file, "utf8")) as ModelsFile;
  const chosen = name ?? use[block];
  const model = models[chosen];
  if (!model) throw new Error(`models.yaml has no model "${chosen}". It has: ${Object.keys(models).join(", ")}`);
  return { name: chosen, model };
}

/** Finds a model that is missing or off before the cases, and has it loaded. */
export async function getReady(bridge: Bridge, model: Model): Promise<void> {
  const called = `The model ${model.model} (${model.provider})`;
  const noAnswer = (error: Error) => {
    throw new Error(`${called} does not answer: ${error.message}`);
  };
  const models = await bridge.models(model).catch(noAnswer);
  // LM Studio answers for a model it does not have with the one that is loaded.
  if (!models.includes(model.model)) throw new Error(`${called} is not on its server. It has: ${models.join(", ")}`);
  await bridge.classify(model, { talk: [], previous: null, target: "Hello." }).catch(noAnswer);
}
