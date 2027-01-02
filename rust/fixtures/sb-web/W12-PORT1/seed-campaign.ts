// Puts one invented campaign, waiting for its approval, into the daemon's campaign store before
// the daemon starts: the campaign card needs one, and starting a real one takes a model that
// plans. Run with tsx: `seed-campaign.ts <campaigns.db> <project>`.
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";

const [path, projectRoot] = process.argv.slice(2);
const storage = new CampaignStorage(path!);
const at = Date.now();
const milestone = (id: string, title: string) => ({ id, title, goalPrompt: `Build ${title}`, status: "pending", attempts: 0 });
storage.save({
  id: "campaign_seeded",
  chatId: "seeded-chat",
  channelType: "web",
  userId: "seeded-user",
  projectRoot: projectRoot!,
  state: "awaiting-approval",
  ideaText: "A tiny invented platformer",
  gddPath: "Docs/GDD.md",
  gddText: "# Invented design\n\n## Levels\nOne level.\n",
  draftAttempts: 1,
  milestones: [milestone("m1", "Milestone 1 — a level that loads"), milestone("m2", "Milestone 2 — a jumping player")],
  currentMilestone: 0,
  createdAt: at,
  updatedAt: at,
} as never);
storage.close();
