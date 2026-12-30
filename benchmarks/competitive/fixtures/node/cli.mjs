// Shared node-family fixture (competitive benchmark): a deterministic JSON
// report written to the output path.
//
// The output path is the first user argument: `node cli.mjs <out>` puts it at
// argv[2], while a compiled single binary (`bun build --compile`,
// `deno compile`, pkg, nexe) puts it at argv[1]. With no argument the
// document goes to stdout.
import { writeFileSync } from "node:fs";

const out = process.argv[2] ?? process.argv[1];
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
