import { describe, expect, it } from "vitest";
import { bannerOf } from "./errors.ts";

const retry = { label: "Retry", onClick: (): void => undefined };
const forbidden = 403;
const misdirected = 421;
const unavailable = 503;

describe("the error banners", () => {
  it("offer a retry when the controller cannot be reached", () => {
    expect(bannerOf({ kind: "unreachable" }, retry).action).toBe(retry);
  });

  it.each([forbidden, misdirected])("offer no retry for a %i", (status) => {
    expect(bannerOf({ detail: "", kind: "problem", problem: "", status }, retry).action).toBeUndefined();
  });

  it("say the controller's own words for another problem", () => {
    const banner = bannerOf({
      detail: "no commit has loaded yet",
      kind: "problem",
      problem: "not_ready",
      status: unavailable,
    });
    expect(banner).toStrictEqual({ explanation: "no commit has loaded yet", title: "Controller error (503)" });
  });
});
