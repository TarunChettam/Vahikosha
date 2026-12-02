import { describe, expect, it } from "vitest";
import { toPaise } from "./shared";

describe("toPaise", () => {
  it("reads rupees as typed", () => {
    expect(toPaise("1500")).toBe(150000);
    expect(toPaise("1,500.5")).toBe(150050);
    expect(toPaise("₹ 12,34,567.89")).toBe(123456789);
    expect(toPaise("0.05")).toBe(5);
  });
  it("refuses what is not an amount", () => {
    expect(toPaise("")).toBeNull();
    expect(toPaise("-5")).toBeNull();
    expect(toPaise("1.234")).toBeNull();
    expect(toPaise("abc")).toBeNull();
  });
});
