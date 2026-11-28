import { describe, expect, it } from "vitest";
import { gstinError, isGstin, loginIdError, normaliseFingerprint, panError, parsePairingQr, passwordError, stateFromGstin } from "./validate";

describe("validation mirrors the server", () => {
  it("accepts a real-format GSTIN with a correct check character and rejects a wrong one", () => {
    expect(isGstin("27AAPFU0939F1ZV")).toBe(true);
    expect(isGstin("27AAPFU0939F1ZW")).toBe(false);
    expect(gstinError("")).toBeNull();
    expect(gstinError("27AAPFU0939F1Z")).toMatch(/15 characters/);
    expect(stateFromGstin("27aapfu0939f1zv")).toBe("27");
  });
  it("checks PAN shape", () => {
    expect(panError("ABCDE1234F")).toBeNull();
    expect(panError("ABCD1234F")).not.toBeNull();
  });
  it("checks user IDs and passwords", () => {
    expect(loginIdError("Asha.K")).toBeNull();
    expect(loginIdError("a b")).not.toBeNull();
    expect(loginIdError("ab")).not.toBeNull();
    expect(passwordError("short")).not.toBeNull();
    expect(passwordError("a long enough phrase")).toBeNull();
  });
  it("reads pairing QR text and fingerprints", () => {
    const fp = "ab".repeat(32);
    const qr = parsePairingQr(JSON.stringify({ v: 1, code: "ABCDE-FGHJK", cert_sha256: fp, hosts: ["192.168.1.20"], port: 8471 }));
    expect(qr?.hosts).toEqual(["192.168.1.20"]);
    expect(parsePairingQr("hello")).toBeNull();
    expect(normaliseFingerprint("AB AB:" + "ab".repeat(30))).toBe(fp);
  });
});
