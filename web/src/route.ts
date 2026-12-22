// The dashboard's client routes, the same paths the controller's shell serves index.html for
// (crates/adapters/src/api/shell, CLIENT_ROUTES).

/** A screen and what it is about. */
type Route =
  | { readonly screen: "events" }
  | { readonly screen: "host"; readonly host: string }
  | { readonly screen: "missing" }
  | { readonly screen: "overview" }
  | { readonly screen: "stack"; readonly host: string; readonly stack: string }
  | { readonly screen: "sync" };

const decoded = (segment: string): string => {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
};

const hostRoute = (parts: readonly string[]): Route => {
  const [, host, stacks, stack, ...rest] = parts;
  if (host === undefined || host === "") {
    return { screen: "overview" };
  }
  if (stacks === undefined) {
    return { host: decoded(host), screen: "host" };
  }
  if (stacks === "stacks" && stack !== undefined && stack !== "" && rest.length === 0) {
    return { host: decoded(host), screen: "stack", stack: decoded(stack) };
  }
  return { screen: "missing" };
};

/** The screens whose path is one segment. */
const singleScreens: ReadonlyMap<string, Route> = new Map<string, Route>([
  ["events", { screen: "events" }],
  ["sync", { screen: "sync" }],
]);

/** The route of `path`. */
const routeOf = (path: string): Route => {
  const parts = path.split("/").filter((part) => part !== "");
  const [first] = parts;
  if (first === undefined) {
    return { screen: "overview" };
  }
  if (first === "hosts") {
    return hostRoute(parts);
  }
  const single = singleScreens.get(first);
  if (single !== undefined && parts.length === 1) {
    return single;
  }
  return { screen: "missing" };
};

/** The path of a host's screen. */
const hostPath = (host: string): string => `/hosts/${encodeURIComponent(host)}`;

/** The path of a stack's diff screen (#353). */
const stackPath = (host: string, stack: string): string =>
  `/hosts/${encodeURIComponent(host)}/stacks/${encodeURIComponent(stack)}`;

export type { Route };
export { hostPath, routeOf, stackPath };
