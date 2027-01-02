// The original's prompt section over one framework database: `prompt.ts <db> <out.txt>`.
import { writeFileSync } from "node:fs";
import { FrameworkKnowledgeStore } from "../../../../src/intelligence/framework/framework-knowledge-store.js";
import { FrameworkPromptGenerator } from "../../../../src/intelligence/framework/framework-prompt-generator.js";

const [db, out] = process.argv.slice(2);
const store = new FrameworkKnowledgeStore(db!);
store.initialize();
writeFileSync(out!, new FrameworkPromptGenerator(store).buildFrameworkKnowledgeSection() ?? "");
store.close();
