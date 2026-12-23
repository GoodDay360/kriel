const FLAVORS = ["latte", "frappe", "macchiato", "mocha"];
const ACCENTS = ["rosewater","flamingo","pink","mauve","red","maroon","peach","yellow","green","teal","sky","sapphire","blue","lavender"];

const palettes = {
  latte: {
    rosewater: "#dc8a78", flamingo: "#dd7878", pink: "#ea76cb", mauve: "#8839ef", red: "#d20f39",
    maroon: "#e64553", peach: "#fe640b", yellow: "#df8e1d", green: "#40a02b", teal: "#179299",
    sky: "#04a5e5", sapphire: "#209fb5", blue: "#1e66f5", lavender: "#7287fd",
    text: "#4c4f69", subtext1: "#5c5f77", subtext0: "#6c6f85", overlay2: "#7c7f93",
    overlay1: "#8c8fa1", overlay0: "#9ca0b0", surface2: "#acb0be", surface1: "#bcc0cc",
    surface0: "#ccd0da", base: "#eff1f5", mantle: "#e6e9ef", crust: "#dce0e8",
  },
  frappe: {
    rosewater: "#f2d5cf", flamingo: "#eebebe", pink: "#f4b8e4", mauve: "#ca9ee6", red: "#e78284",
    maroon: "#ea999c", peach: "#ef9f76", yellow: "#e5c890", green: "#a6d189", teal: "#81c8be",
    sky: "#99d1db", sapphire: "#85c1dc", blue: "#8caaee", lavender: "#babbf1",
    text: "#c6d0f5", subtext1: "#b5bfe2", subtext0: "#a5adce", overlay2: "#949cbb",
    overlay1: "#838ba7", overlay0: "#737994", surface2: "#626880", surface1: "#51576d",
    surface0: "#414559", base: "#303446", mantle: "#292c3c", crust: "#232634",
  },
  macchiato: {
    rosewater: "#f4dbd6", flamingo: "#f0c6c6", pink: "#f5bde6", mauve: "#c6a0f6", red: "#ed8796",
    maroon: "#ee99a0", peach: "#f5a97f", yellow: "#eed49f", green: "#a6da95", teal: "#8bd5ca",
    sky: "#91d7e3", sapphire: "#7dc4e4", blue: "#8aadf4", lavender: "#b7bdf8",
    text: "#cad3f5", subtext1: "#b8c0e0", subtext0: "#a5adcb", overlay2: "#939ab7",
    overlay1: "#8087a2", overlay0: "#6e738d", surface2: "#5b6078", surface1: "#494d64",
    surface0: "#363a4f", base: "#24273a", mantle: "#1e2030", crust: "#181926",
  },
  mocha: {
    rosewater: "#f5e0dc", flamingo: "#f2cdcd", pink: "#f5c2e7", mauve: "#cba6f7", red: "#f38ba8",
    maroon: "#eba0ac", peach: "#fab387", yellow: "#f9e2af", green: "#a6e3a1", teal: "#94e2d5",
    sky: "#89dceb", sapphire: "#74c7ec", blue: "#89b4fa", lavender: "#b4befe",
    text: "#cdd6f4", subtext1: "#bac2de", subtext0: "#a6adc8", overlay2: "#9399b2",
    overlay1: "#7f849c", overlay0: "#6c7086", surface2: "#585b70", surface1: "#45475a",
    surface0: "#313244", base: "#1e1e2e", mantle: "#181825", crust: "#11111b",
  },
};

// Keep TypeScript happy that every accent exists in every palette.
for (const flavor of FLAVORS) {
  for (const accent of ACCENTS) {
    if (!palettes[flavor][accent]) throw new Error(`missing ${accent} in ${flavor}`);
  }
}

const lines = [];
lines.push("/* Generated Catppuccin palette variables. Flavors on html[data-flavor], accents on html[data-accent]. */");

for (const flavor of FLAVORS) {
  lines.push(`html[data-flavor="${flavor}"] {`);
  for (const [name, value] of Object.entries(palettes[flavor])) {
    lines.push(`  --ctp-${name}: ${value};`);
  }
  lines.push(`  --accent-fg: ${flavor === "latte" ? "#ffffff" : "var(--ctp-crust)"};`);
  lines.push("}");
  lines.push("");
}

for (const accent of ACCENTS) {
  lines.push(`html[data-accent="${accent}"] {`);
  lines.push(`  --accent: var(--ctp-${accent});`);
  lines.push(`  --accent-hover: color-mix(in srgb, var(--ctp-${accent}) 86%, var(--ctp-text));`);
  lines.push(`  --accent-soft: color-mix(in srgb, var(--ctp-${accent}) 15%, var(--ctp-base));`);
  lines.push(`  --accent-softer: color-mix(in srgb, var(--ctp-${accent}) 8%, var(--ctp-base));`);
  lines.push(`  --accent-border: color-mix(in srgb, var(--ctp-${accent}) 45%, var(--ctp-surface1));`);
  lines.push(`  --accent-ring: color-mix(in srgb, var(--ctp-${accent}) 65%, transparent);`);
  lines.push("}");
}

lines.push("");
lines.push(`:root, html {
  --bg: var(--ctp-base);
  --bg-mantle: var(--ctp-mantle);
  --bg-crust: var(--ctp-crust);
  --bg-elevated: var(--ctp-surface0);
  --surface0: var(--ctp-surface0);
  --surface1: var(--ctp-surface1);
  --surface2: var(--ctp-surface2);
  --border: var(--ctp-surface1);
  --border-strong: var(--ctp-surface2);
  --text: var(--ctp-text);
  --text-muted: var(--ctp-subtext0);
  --text-faint: var(--ctp-overlay1);
  --text-on-accent: var(--accent-fg);
  --color-green: var(--ctp-green);
  --color-yellow: var(--ctp-yellow);
  --color-peach: var(--ctp-peach);
  --color-red: var(--ctp-red);
  --color-blue: var(--ctp-blue);
  --color-teal: var(--ctp-teal);
  --color-mauve: var(--ctp-mauve);
  --color-sky: var(--ctp-sky);
  --color-pink: var(--ctp-pink);
  --color-lavender: var(--ctp-lavender);
  --shadow-color: color-mix(in srgb, var(--ctp-crust) 55%, transparent);
}
`);

// color-scheme is per-flavor, override generic above.
const last = lines.length - 1;
lines[last] = lines[last].replace('color-scheme: var(--scheme);', '');
for (const flavor of FLAVORS) {
  lines.push(`html[data-flavor="${flavor}"] { color-scheme: ${flavor === "latte" ? "light" : "dark"}; }`);
}

console.log(lines.join("\n"));
