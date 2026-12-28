// Shared node-cli fixture: deterministic JSON report to argv[2] (or stdout).
import { writeFileSync } from "node:fs";

const out = process.argv[2];
const records = [];
let acc = 0;
for (let i = 0; i < 200; i += 1) {
  acc = (acc * 131 + i * 17) % 100003;
  records.push({ i, acc });
}
const doc = JSON.stringify({ fixture: "node-cli", count: records.length, last: acc }, null, 2);
if (out) {
  writeFileSync(out, doc + "\n");
} else {
  process.stdout.write(doc + "\n");
}
