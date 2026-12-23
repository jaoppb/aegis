// The web pages GET /v1/fleet lists for the stacks, as the links a screen draws.
import type { Fleet, Schemas } from "./api.ts";
import type { ServedLink } from "./components/types.ts";

const scheme = /^https:\/\//u;

const linkOf = (served: Schemas["Served"]): ServedLink => ({
  address: served.url.replace(scheme, ""),
  service: served.service,
  url: served.url,
});

/** The pages of the stack in `directory`, only while its host reports it running. */
export const servedLinks = (fleet: Fleet, directory: string): readonly ServedLink[] => {
  const stacks = fleet.hosts.flatMap((host) => host.report?.stacks ?? []);
  if (stacks.every((stack) => !(stack.directory === directory && stack.state === "running"))) {
    return [];
  }
  return (fleet.served ?? []).filter((served) => served.stack === directory).map(linkOf);
};
