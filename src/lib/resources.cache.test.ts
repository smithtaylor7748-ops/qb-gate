// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";

async function resourcesFor(userAgent: string) {
  vi.resetModules();
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue(userAgent);
  return (await import("./resources")).R;
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("persisted report versions", () => {
  it("keeps the mainline cache versions in the Windows WebView", async () => {
    const R = await resourcesFor(
      "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36 Edg/128.0.0.0",
    );
    expect(R.egress.options.persistVersion).toBe(1);
    expect(R.signals.options.persistVersion).toBe(1);
    expect(R.dns.options.persistVersion).toBeUndefined();
    expect(R.checkup.options.persistVersion).toBeUndefined();
  });

  it("keeps the Mac preview cache versions in the macOS WebView", async () => {
    const R = await resourcesFor(
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)",
    );
    expect(R.egress.options.persistVersion).toBe(2);
    expect(R.signals.options.persistVersion).toBe(1);
    expect(R.dns.options.persistVersion).toBe(1);
    expect(R.checkup.options.persistVersion).toBe(1);
  });
});
