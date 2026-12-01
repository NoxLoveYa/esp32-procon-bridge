// Finds every src/**/*.test.ts, bundles each with esbuild (so `.ts` imports and the tsconfig work) and runs it with node.
// A test file is a plain module that throws on failure (node:assert), as in Better Cam.
import { build } from "esbuild";
import { spawnSync } from "node:child_process";
import { mkdirSync, readdirSync, rmSync } from "node:fs";
import { basename, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const out = join(root, "node_modules", ".cache", "tests");

function find(dir) {
  const found = [];
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) found.push(...find(p));
    else if (e.name.endsWith(".test.ts")) found.push(p);
  }
  return found;
}

const files = find(join(root, "src")).sort();
if (files.length === 0) {
  console.error("no *.test.ts files found under src/");
  process.exit(1);
}

rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

let failed = 0;
for (const file of files) {
  const name = relative(join(root, "src"), file).replace(/[\\/]/g, "__").replace(/\.ts$/, ".mjs");
  const outfile = join(out, name);
  await build({
    entryPoints: [file],
    bundle: true,
    platform: "node",
    format: "esm",
    logLevel: "warning",
    outfile,
    // bundled ESM that needs require() (react) still works under node
    banner: { js: "import { createRequire as __cr } from 'node:module'; const require = __cr(import.meta.url);" },
  });
  const r = spawnSync(process.execPath, [outfile], { stdio: "inherit", cwd: root });
  const rel = relative(root, file).replace(/\\/g, "/");
  if (r.status === 0) console.log(`ok   ${rel}`);
  else {
    failed++;
    console.log(`FAIL ${rel} (${basename(outfile)}, exit ${r.status})`);
  }
}

if (failed > 0) {
  console.error(`${failed} of ${files.length} test files failed`);
  process.exit(1);
}
console.log(`${files.length} test files passed`);
