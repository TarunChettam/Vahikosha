import { describe, expect, it } from "vitest";
import { dmy, drCr, percent, qty, rupees } from "./money";

describe("money", () => {
  it("formats paise exactly with Indian grouping", () => {
    expect(rupees(123456789)).toBe("12,34,567.89");
    expect(rupees(-5)).toBe("-0.05");
    expect(rupees(0)).toBe("0.00");
    expect(drCr(-11845050)).toBe("1,18,450.50 Dr");
    expect(drCr(500000)).toBe("5,000.00 Cr");
  });
  it("formats quantities, rates and dates", () => {
    expect(qty(10500, "Nos")).toBe("10.5 Nos");
    expect(qty(1200000)).toBe("1,200");
    expect(percent(1800)).toBe("18%");
    expect(percent(250)).toBe("2.5%");
    expect(dmy("2024-11-05")).toBe("05-11-2024");
  });
});
