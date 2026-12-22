// The axe check every component test runs on what it rendered.
import { axe } from "vitest-axe";

type Violations = Awaited<ReturnType<typeof axe>>["violations"];

/** The accessibility violations axe finds in `container`; a test expects none. */
export const violationsIn = async (container: Element): Promise<Violations> => {
  const { violations } = await axe(container);
  return violations;
};
