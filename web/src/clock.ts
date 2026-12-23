// The time the screens write ages against ("checked 40 s ago"), read in an effect, never in a render.
import { useEffect, useState } from "preact/hooks";

/** How often the ages are written again. */
const tickMilliseconds = 5000;

/** The current time, refreshed every few seconds. */
const useNow = (): number => {
  const [now, setNow] = useState(0);
  useEffect(() => {
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), tickMilliseconds);
    return (): void => clearInterval(timer);
  }, []);
  return now;
};

const millisecondsPerSecond = 1000;

/** The seconds from `then` to `now`, never below zero. */
const secondsBetween = (then: number, now: number): number => Math.max(0, (now - then) / millisecondsPerSecond);

/** The whole seconds since `then`, 0 while it or the clock is unknown. */
const useElapsed = (then: number | undefined): number => {
  const now = useNow();
  if (then === undefined || now === 0) {
    return 0;
  }
  return Math.floor(secondsBetween(then, now));
};

export { secondsBetween, useElapsed, useNow };
