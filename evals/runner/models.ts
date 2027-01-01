import { readFileSync } from "node:fs";
import { parse } from "yaml";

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
