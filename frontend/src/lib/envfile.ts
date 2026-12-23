export interface ParsedEnvItem {
  key: string;
  value: string;
}

export interface ParsedEnv {
  items: ParsedEnvItem[];
  errors: string[];
}

const VALID_KEY = /^[A-Za-z_][A-Za-z0-9_]*$/;

/**
 * Small .env parser used by the browser so a .env file can be previewed/edited in the
 * new-app wizard before the app exists. Supports comments, blank lines, an optional
 * leading `export `, single/double quoted values (with backslash escapes in double
 * quotes) and inline comments after whitespace. No variable expansion is performed.
 * Invalid lines are reported with their line number; duplicate keys keep the last value.
 */
export function parseDotEnv(input: string): ParsedEnv {
  const items: ParsedEnvItem[] = [];
  const errors: string[] = [];
  const lines = input.replace(/^\uFEFF/, "").split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    let line = lines[i].trim();
    if (!line || line.startsWith("#")) continue;
    if (/^export\s+/.test(line)) line = line.replace(/^export\s+/, "").trim();
    const eq = line.indexOf("=");
    if (eq <= 0) {
      errors.push(`Line ${i + 1}: expected KEY=VALUE`);
      continue;
    }
    const key = line.slice(0, eq).trim();
    if (!VALID_KEY.test(key)) {
      errors.push(`Line ${i + 1}: "${key}" is not a valid variable name (use letters, digits and underscores; cannot start with a digit)`);
      continue;
    }
    const raw = line.slice(eq + 1).trim();
    let value = "";
    if (raw.startsWith('"')) {
      let out = "";
      let closed = false;
      let j = 1;
      for (; j < raw.length; j++) {
        const c = raw[j];
        if (c === "\\" && j + 1 < raw.length) {
          const next = raw[++j];
          out += next === "n" ? "\n" : next === "r" ? "\r" : next === "t" ? "\t" : next === "\\" ? "\\" : next === '"' ? '"' : `\\${next}`;
        } else if (c === '"') {
          closed = true;
          break;
        } else {
          out += c;
        }
      }
      if (!closed) {
        errors.push(`Line ${i + 1}: unterminated double-quoted value for ${key}`);
        continue;
      }
      const rest = raw.slice(j + 1).trim();
      if (rest && !rest.startsWith("#")) {
        errors.push(`Line ${i + 1}: unexpected text after the quoted value for ${key}`);
        continue;
      }
      value = out;
    } else if (raw.startsWith("'")) {
      let out = "";
      let closed = false;
      let j = 1;
      for (; j < raw.length; j++) {
        if (raw[j] === "'") {
          closed = true;
          break;
        }
        out += raw[j];
      }
      if (!closed) {
        errors.push(`Line ${i + 1}: unterminated single-quoted value for ${key}`);
        continue;
      }
      const rest = raw.slice(j + 1).trim();
      if (rest && !rest.startsWith("#")) {
        errors.push(`Line ${i + 1}: unexpected text after the quoted value for ${key}`);
        continue;
      }
      value = out;
    } else {
      let cut = raw.length;
      for (let j = 0; j < raw.length; j++) {
        if (raw[j] === "#" && (j === 0 || /\s/.test(raw[j - 1]))) {
          cut = j;
          break;
        }
      }
      value = raw.slice(0, cut).trim();
    }
    items.push({ key, value });
  }
  // Last value wins for duplicate keys, preserving first-seen order.
  const byKey = new Map<string, string>();
  for (const it of items) byKey.set(it.key, it.value);
  return { items: [...byKey.entries()].map(([key, value]) => ({ key, value })), errors };
}
