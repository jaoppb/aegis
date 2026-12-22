// How the dashboard writes durations and ages.

const secondsPerMinute = 60;
const secondsPerHour = 3600;
const secondsPerDay = 86_400;
const millisecondsPerSecond = 1000;

/** A duration the agent measured: "820 ms" under a second, "1.4 s" above. */
const durationOf = (milliseconds: number | null | undefined): string => {
  if (milliseconds === null || milliseconds === undefined) {
    return "-";
  }
  if (milliseconds < millisecondsPerSecond) {
    return `${milliseconds} ms`;
  }
  return `${(milliseconds / millisecondsPerSecond).toFixed(1)} s`;
};

/** How long ago something was: "40 s ago", "2 min ago", "3 h ago", "2 d ago". */
const ageOf = (seconds: number): string => {
  if (seconds < secondsPerMinute) {
    return `${Math.max(0, Math.round(seconds))} s ago`;
  }
  if (seconds < secondsPerHour) {
    return `${Math.floor(seconds / secondsPerMinute)} min ago`;
  }
  if (seconds < secondsPerDay) {
    return `${Math.floor(seconds / secondsPerHour)} h ago`;
  }
  return `${Math.floor(seconds / secondsPerDay)} d ago`;
};

/** "1 stack", "3 stacks". */
const stacksOf = (count: number): string => {
  if (count === 1) {
    return "1 stack";
  }
  return `${count} stacks`;
};

/** "1 stack needs attention", "3 stacks need attention". */
const attentionOf = (count: number): string => {
  if (count === 1) {
    return "1 stack needs attention";
  }
  return `${count} stacks need attention`;
};

export { ageOf, attentionOf, durationOf, stacksOf };
