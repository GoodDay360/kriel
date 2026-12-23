import { describe, expect, it } from "vitest";
import { parseDotEnv } from "./envfile";

describe("parseDotEnv", () => {
  it("parses comments, blank lines, export prefixes and simple values", () => {
    const res = parseDotEnv(`
# database
export DATABASE_URL=postgres://user:pass@localhost/db   
GREETING=hello world
EMPTY=
`);
    expect(res.errors).toEqual([]);
    expect(res.items).toEqual([
      { key: "DATABASE_URL", value: "postgres://user:pass@localhost/db" },
      { key: "GREETING", value: "hello world" },
      { key: "EMPTY", value: "" },
    ]);
  });

  it("parses quoted values and inline comments", () => {
    const res = parseDotEnv([
      'DOUBLE="hello \\"world\\"\\nnext" # trailing comment',
      "SINGLE='literal # not a comment'",
      "PLAIN=value # comment here",
      "HASH=abc#def",
    ].join("\n"));
    expect(res.errors).toEqual([]);
    expect(res.items).toEqual([
      { key: "DOUBLE", value: 'hello "world"\nnext' },
      { key: "SINGLE", value: "literal # not a comment" },
      { key: "PLAIN", value: "value" },
      { key: "HASH", value: "abc#def" },
    ]);
  });

  it("deduplicates keys with last value wins and strips a BOM", () => {
    const res = parseDotEnv("\uFEFFA=1\nB=2\nA=3\n");
    expect(res.errors).toEqual([]);
    expect(res.items).toEqual([
      { key: "A", value: "3" },
      { key: "B", value: "2" },
    ]);
  });

  it("reports invalid lines with line numbers", () => {
    const res = parseDotEnv("GOOD=1\nNO_EQUALS\n1BAD=value\nBAD-KEY=x\nUNTERMINATED=\"oops\nNEXT=2\n");
    expect(res.items).toEqual([
      { key: "GOOD", value: "1" },
      { key: "NEXT", value: "2" },
    ]);
    expect(res.errors).toEqual([
      "Line 2: expected KEY=VALUE",
      'Line 3: "1BAD" is not a valid variable name (use letters, digits and underscores; cannot start with a digit)',
      'Line 4: "BAD-KEY" is not a valid variable name (use letters, digits and underscores; cannot start with a digit)',
      "Line 5: unterminated double-quoted value for UNTERMINATED",
    ]);
  });
});
