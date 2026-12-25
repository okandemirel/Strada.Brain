// The original's trust records, for the test that reads them beside the port.
//   driver.ts approve <project> <skillDir> | rows <project> | assess <project> <skillDir> <name>
import { approveWorkspaceSkill, assessWorkspaceSkillTrust, openSkillTrustStore, projectIdentity } from "../../../../src/skills/skill-trust.js";

const [what, project, dir, name] = process.argv.slice(2);
if (what === "approve") console.log(JSON.stringify((await approveWorkspaceSkill(project!, dir!)).sha256));
else if (what === "assess") console.log(JSON.stringify(await assessWorkspaceSkillTrust(project!, dir!, name!)));
else {
  const store = openSkillTrustStore();
  console.log(JSON.stringify(store.list(await projectIdentity(project!)).map((row) => [row.skillKey, row.record.sha256, row.record.fileCount])));
  store.close();
}
