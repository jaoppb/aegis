// The error banners of DESIGN.md: each cause says what happened and what is unaffected, and only a
// cause a retry can fix offers one (403 and 421 do not).
import type { Failure } from "./api.ts";
import type { Action, ErrorBannerProps } from "./components/types.ts";

type Banner = Omit<ErrorBannerProps, "action">;

const unreachable: Banner = {
  explanation: "The dashboard could not reach the controller. Running stacks are unaffected.",
  title: "Controller unreachable",
};

/** The statuses the dashboard explains in its own words. */
const forbidden = 403;
const misdirected = 421;
const conflict = 409;
const badGateway = 502;

/** The refusals a retry cannot fix. */
const finalBanners: ReadonlyMap<number, Banner> = new Map([
  [
    forbidden,
    {
      explanation:
        "Your tailnet identity is not allowed to use the dashboard (403). Ask the operator of this controller for access.",
      title: "Not an operator",
    },
  ],
  [
    misdirected,
    {
      explanation:
        "The controller refused this Host name. Open the dashboard at the controller's own tailnet name, not an alias or an IP address.",
      title: "Wrong address (421)",
    },
  ],
]);

/** The refusals a retry may fix. */
const retriedBanners: ReadonlyMap<number, Banner> = new Map([
  [
    badGateway,
    {
      explanation: "No host was told to converge. Check the controller's git remote and credentials, then try again.",
      title: "Repository could not be fetched (502)",
    },
  ],
  [
    conflict,
    {
      explanation:
        "The controller has not loaded a commit yet, or the newest one cannot be read. No host was told to converge.",
      title: "No commit to sync (409)",
    },
  ],
]);

const withAction = (banner: Banner, action: Action | undefined): ErrorBannerProps => {
  if (action === undefined) {
    return banner;
  }
  return { ...banner, action };
};

/** The banner of a problem the dashboard has no words of its own for: the controller's own detail. */
const otherBanner = (failure: Extract<Failure, { kind: "problem" }>): Banner => ({
  explanation: failure.detail || "The controller could not answer. Running stacks are unaffected.",
  title: `Controller error (${failure.status})`,
});

/** The banner of a failed request; `retry`, when given, is its action unless retrying cannot help. */
const bannerOf = (failure: Failure, retry?: Action): ErrorBannerProps => {
  if (failure.kind === "unreachable") {
    return withAction(unreachable, retry);
  }
  const final = finalBanners.get(failure.status);
  if (final !== undefined) {
    return final;
  }
  return withAction(retriedBanners.get(failure.status) ?? otherBanner(failure), retry);
};

export { bannerOf };
