import { describe, expect, it } from "vitest";
import { hostPath, routeOf, stackPath } from "./route.ts";

describe("the routes", () => {
  it.each([
    ["/", { screen: "overview" }],
    ["/hosts", { screen: "overview" }],
    ["/hosts/node.lan", { host: "node.lan", screen: "host" }],
    ["/hosts/jao-server/stacks/my.app", { host: "jao-server", screen: "stack", stack: "my.app" }],
    ["/events", { screen: "events" }],
    ["/sync", { screen: "sync" }],
    ["/hosts/a/b", { screen: "missing" }],
    ["/nowhere", { screen: "missing" }],
  ])("reads %s", (path, route) => {
    expect(routeOf(path)).toStrictEqual(route);
  });

  it("writes the paths it reads back", () => {
    expect(routeOf(hostPath("a b"))).toStrictEqual({ host: "a b", screen: "host" });
    expect(routeOf(stackPath("h", "s/t"))).toStrictEqual({ host: "h", screen: "stack", stack: "s/t" });
  });
});
