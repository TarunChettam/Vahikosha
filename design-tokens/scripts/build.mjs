#!/usr/bin/env node
// Builds platform outputs from tokens.json and checks WCAG contrast.
//   node scripts/build.mjs          write dist/ (CSS, TypeScript, Kotlin)
//   node scripts/build.mjs --check  fail if dist/ is stale or any contrast pair is below 4.5:1
// No dependencies, so it runs anywhere Node 18+ runs.

import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const tokens = JSON.parse(readFileSync(join(root, "tokens.json"), "utf8"));
const check = process.argv.includes("--check");

// ---------- references like "{brand.ledgerBlue}" ----------
function resolve(value, seen = new Set()) {
  if (typeof value !== "string") return value;
  const m = value.match(/^\{([^}]+)\}$/);
  if (!m) return value;
  if (seen.has(m[1])) throw new Error(`circular token reference: ${m[1]}`);
  seen.add(m[1]);
  const target = m[1].split(".").reduce((o, k) => (o == null ? undefined : o[k]), tokens);
  if (target === undefined) throw new Error(`unknown token reference: ${value}`);
  return resolve(target, seen);
}

const themes = {};
for (const [theme, colors] of Object.entries(tokens.color)) {
  themes[theme] = Object.fromEntries(Object.entries(colors).map(([k, v]) => [k, resolve(v)]));
}

// ---------- contrast ----------
function luminance(hex) {
  const h = hex.replace("#", "");
  const [r, g, b] = [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16) / 255);
  const lin = (c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}
export function contrast(a, b) {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

const failures = [];
for (const [theme, c] of Object.entries(themes)) {
  for (const [fg, bg] of tokens.contrastPairs.pairs) {
    if (!c[fg] || !c[bg]) throw new Error(`contrast pair uses unknown colour: ${fg} on ${bg}`);
    const ratio = contrast(c[fg], c[bg]);
    if (ratio < 4.5) failures.push(`${theme}: ${fg} ${c[fg]} on ${bg} ${c[bg]} = ${ratio.toFixed(2)}:1`);
  }
}

// ---------- outputs ----------
const kebab = (s) => s.replace(/([a-z0-9])([A-Z])/g, "$1-$2").toLowerCase();
const header = "Generated from design-tokens/tokens.json by scripts/build.mjs. Do not edit by hand.";

function css() {
  const lines = [`/* ${header} */`, ":root {", "  color-scheme: light;"];
  for (const [k, v] of Object.entries(tokens.brand)) lines.push(`  --vk-brand-${kebab(k)}: ${v};`);
  for (const [k, v] of Object.entries(themes.light)) lines.push(`  --vk-color-${kebab(k)}: ${v};`);
  lines.push(`  --vk-font-sans: ${tokens.typography.fontFamily.sans};`);
  lines.push(`  --vk-font-mono: ${tokens.typography.fontFamily.mono};`);
  for (const [k, [size, lh, weight]] of Object.entries(tokens.typography.styles).map(([k, v]) => [k, v.desktop])) {
    lines.push(`  --vk-type-${kebab(k)}: ${weight} ${size}px/${lh}px var(--vk-font-sans);`);
  }
  for (const [k, v] of Object.entries(tokens.spacingPx)) lines.push(`  --vk-space-${k}: ${v}px;`);
  for (const [k, v] of Object.entries(tokens.radiusPx)) lines.push(`  --vk-radius-${k}: ${v}px;`);
  for (const [k, v] of Object.entries(tokens.borderWidthPx)) lines.push(`  --vk-border-${k}: ${v}px;`);
  for (const [k, v] of Object.entries(tokens.shadow)) lines.push(`  --vk-shadow-${k}: ${v};`);
  for (const [k, v] of Object.entries(tokens.sizePx)) lines.push(`  --vk-size-${kebab(k)}: ${v}px;`);
  lines.push(`  --vk-icon-stroke: ${tokens.iconStroke};`);
  lines.push(`  --vk-motion-fast: ${tokens.motion.fastMs}ms;`);
  lines.push(`  --vk-motion-normal: ${tokens.motion.normalMs}ms;`);
  lines.push(`  --vk-motion-slow: ${tokens.motion.slowMs}ms;`);
  lines.push(`  --vk-ease-standard: ${tokens.motion.standardEasing};`);
  lines.push("}", "");
  const dark = Object.entries(themes.dark).map(([k, v]) => `  --vk-color-${kebab(k)}: ${v};`);
  lines.push(":root[data-theme=\"dark\"] {", "  color-scheme: dark;", ...dark, "}", "");
  lines.push("@media (prefers-color-scheme: dark) {", "  :root:not([data-theme=\"light\"]) {", "    color-scheme: dark;",
    ...dark.map((l) => "  " + l), "  }", "}", "");
  lines.push("@media (prefers-reduced-motion: reduce) {", "  :root {", "    --vk-motion-fast: 0ms;",
    "    --vk-motion-normal: 0ms;", "    --vk-motion-slow: 0ms;", "  }", "}", "");
  return lines.join("\n");
}

function ts() {
  const t = {
    brand: tokens.brand,
    color: themes,
    typography: tokens.typography,
    spacingPx: tokens.spacingPx,
    radiusPx: tokens.radiusPx,
    sizePx: tokens.sizePx,
    breakpointPx: tokens.breakpointPx,
    iconStroke: tokens.iconStroke,
    motion: tokens.motion,
  };
  return `// ${header}\nexport const tokens = ${JSON.stringify(t, null, 2)} as const;\nexport type ColorToken = keyof typeof tokens.color.light;\n`;
}

function kotlin() {
  const argb = (hex) => `Color(0xFF${hex.replace("#", "").toUpperCase()})`;
  const colorBlock = (name, c) =>
    `    val ${name} = VkColors(\n` +
    Object.entries(c).map(([k, v]) => `        ${k} = ${argb(v)},`).join("\n") + "\n    )\n";
  const fields = Object.keys(themes.light).map((k) => `    val ${k}: Color,`).join("\n");
  const type = Object.entries(tokens.typography.styles)
    .map(([k, v]) => {
      const [size, lh, w] = v.mobile;
      return `    val ${k} = TextStyle(fontSize = ${size}.sp, lineHeight = ${lh}.sp, fontWeight = FontWeight(${w}), fontFeatureSettings = "tnum")`;
    })
    .join("\n");
  const dp = (obj, prefix) =>
    Object.entries(obj).map(([k, v]) => `    val ${prefix}${/^\d/.test(k) ? "_" : ""}${k} = ${v}.dp`).join("\n");
  return `// ${header}
package com.vahikosha.design

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

data class VkColors(
${fields}
)

object VkTokens {
${colorBlock("Light", themes.light)}
${colorBlock("Dark", themes.dark)}
}

object VkType {
${type}
}

object VkSpace {
${dp(tokens.spacingPx, "s")}
}

object VkRadius {
${dp(tokens.radiusPx, "")}
}

object VkSize {
${dp(tokens.sizePx, "")}
}
`;
}

const outputs = {
  "dist/vahikosha.css": css(),
  "dist/tokens.ts": ts(),
  "dist/VkTokens.kt": kotlin(),
};

let stale = [];
for (const [rel, content] of Object.entries(outputs)) {
  const path = join(root, rel);
  if (check) {
    let current = "";
    try { current = readFileSync(path, "utf8"); } catch {}
    if (current !== content) stale.push(rel);
  } else {
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, content);
  }
}

if (failures.length) {
  console.error("Contrast below WCAG AA (4.5:1):\n  " + failures.join("\n  "));
}
if (stale.length) {
  console.error("Generated files are out of date (run node scripts/build.mjs):\n  " + stale.join("\n  "));
}
if (failures.length || stale.length) process.exit(1);
const pairs = tokens.contrastPairs.pairs.length * Object.keys(themes).length;
console.log(`${check ? "Checked" : "Built"}: ${Object.keys(outputs).length} outputs, ${pairs} contrast pairs pass AA.`);
