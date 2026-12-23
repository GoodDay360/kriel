#!/usr/bin/env node
// Validates frontend environment wiring without any dependencies.
//
// Fails when:
//  1. A VITE_ key is used in src/ but missing from .env.template.
//  2. .env.template has a key that is not used in src/.
//  3. .env.template key set differs from what src/lib/env.ts declares (parsed
//     from its RawFrontendEnv interface and import.meta.env reads).
//  4. import.meta.env is used in src/ outside src/lib/env.ts.
//  5. .env templates / .env are malformed (duplicate, invalid key names).

import { readFileSync, readdirSync, statSync, existsSync } from "node:fs";
import { join, relative, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const srcDir = join(root, "src");
const templatePath = join(root, ".env.template");
const envTsPath = join(srcDir, "lib", "env.ts");

const errors = [];
const fail = (msg) => errors.push(msg);

function walk(dir, out = []) {
  for (const name of readdirSync(dir)) {
    const full = join(dir, name);
    const st = statSync(full);
    if (st.isDirectory()) walk(full, out);
    else if (/\.(ts|tsx|js|jsx|mjs|css|html)$/.test(name)) out.push(full);
  }
  return out;
}

function parseEnvTemplate(text, file) {
  const keys = [];
  const seen = new Set();
  for (const [i, rawLine] of text.split(/\r?\n/).entries()) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) continue;
    const m = /^([A-Z0-9_]+)\s*=(.*)$/.exec(line);
    if (!m) {
      fail(`${file}:${i + 1}: malformed line (expected KEY=value)`);
      continue;
    }
    const key = m[1];
    if (!/^VITE_[A-Z0-9_]+$/.test(key)) fail(`${file}:${i + 1}: key ${key} must start with VITE_`);
    if (seen.has(key)) fail(`${file}:${i + 1}: duplicate key ${key}`);
    seen.add(key);
    keys.push(key);
  }
  return keys;
}

if (!existsSync(templatePath)) {
  console.error("check-env: missing .env.template");
  process.exit(1);
}
if (!existsSync(envTsPath)) {
  console.error("check-env: missing src/lib/env.ts");
  process.exit(1);
}

const templateKeys = parseEnvTemplate(readFileSync(templatePath, "utf8"), ".env.template");
const templateSet = new Set(templateKeys);

// Validate the local .env (if present): it may override a subset of keys but
// must not invent keys that .env.template does not declare.
const dotEnvPath = join(root, ".env");
if (existsSync(dotEnvPath)) {
  const localKeys = parseEnvTemplate(readFileSync(dotEnvPath, "utf8"), ".env");
  for (const k of localKeys) if (!templateSet.has(k)) fail(`.env: extra key ${k} not present in .env.template`);
}

// Parse declared keys from env.ts: interface fields + import.meta.env reads.
const envTs = readFileSync(envTsPath, "utf8");
const declared = new Set();
for (const m of envTs.matchAll(/^\s*(VITE_[A-Z0-9_]+)\??\s*:/gm)) declared.add(m[1]);
for (const m of envTs.matchAll(/import\.meta\.env\.(VITE_[A-Z0-9_]+)/g)) declared.add(m[1]);

// Scan all source files.
const files = walk(srcDir);
const usedKeys = new Set();

for (const file of files) {
  const rel = relative(root, file);
  const text = readFileSync(file, "utf8");
  const isEnvTs = resolve(file) === resolve(envTsPath);

  // Strip comments conservatively? We keep code only for import.meta.env scan.
  if (!isEnvTs) {
    // Ignore line/block comments to avoid false positives in docs.
    const code = text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:])\/\/.*$/gm, "$1");
    if (/\bimport\.meta\.env\b/.test(code)) {
      fail(`${rel}: import.meta.env must only be used in src/lib/env.ts`);
    }
    // The bare token VITE_ in a string could be a prefix, only match full key names.
    for (const m of code.matchAll(/\bVITE_[A-Z0-9_]+\b/g)) {
      usedKeys.add(m[0]);
    }
  } else {
    for (const m of text.matchAll(/\bVITE_[A-Z0-9_]+\b/g)) usedKeys.add(m[0]);
  }
}

// 1 + 2: template vs usage.
for (const key of usedKeys) {
  if (!templateSet.has(key)) fail(`src uses ${key} but it is missing from .env.template`);
}
for (const key of templateSet) {
  if (!usedKeys.has(key)) fail(`.env.template declares unused key ${key}`);
}

// 3: template vs env.ts declaration.
for (const key of declared) {
  if (!templateSet.has(key)) fail(`src/lib/env.ts declares ${key} but it is missing from .env.template`);
}
for (const key of templateSet) {
  if (!declared.has(key)) fail(`.env.template has ${key} but src/lib/env.ts does not declare it`);
}

if (errors.length > 0) {
  console.error("check-env: FAILED");
  for (const e of errors) console.error(`  - ${e}`);
  process.exit(1);
}

console.log(`check-env: OK (${templateKeys.length} keys: ${templateKeys.join(", ")})`);
