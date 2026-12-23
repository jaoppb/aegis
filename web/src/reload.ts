// A tab older than the controller may get a message it does not know: it loads the page again, so
// it runs the dashboard of that controller, at most once a minute so a cached page cannot loop.

const reloadedKey = "aegis.reloaded";
const minuteMilliseconds = 60_000;

/** Reload the page, unless it was reloaded for this within the last minute. */
const reloadOnce = (now: number): void => {
  const last = Number(sessionStorage.getItem(reloadedKey) ?? Number.NEGATIVE_INFINITY);
  if (now - last < minuteMilliseconds) {
    return;
  }
  sessionStorage.setItem(reloadedKey, String(now));
  globalThis.location.reload();
};

export { reloadOnce };
