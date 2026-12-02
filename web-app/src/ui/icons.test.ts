import { describe, expect, it } from "vitest";
import * as lucide from "lucide-react";
import spec from "../../../design-tokens/icons.json";
import { ICONS } from "./icons";

const pascal = (s: string) => s.split("-").map((p) => p[0]!.toUpperCase() + p.slice(1)).join("");

describe("icon map", () => {
  it("has exactly the product icons listed in design-tokens/icons.json", () => {
    expect(Object.keys(ICONS).sort()).toEqual(Object.keys(spec.icons).sort());
  });
  it("uses the Lucide glyph named in icons.json for every product icon", () => {
    for (const [name, glyph] of Object.entries(spec.icons)) {
      const expected = (lucide as Record<string, unknown>)[pascal(glyph)];
      expect(expected, `Lucide has no glyph "${glyph}"`).toBeTruthy();
      expect(ICONS[name as keyof typeof ICONS], name).toBe(expected);
    }
  });
});
