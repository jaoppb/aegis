import { useEffect, useState } from "preact/hooks";

interface Seen {
  readonly key: string | undefined;
  readonly version: number;
}

/** What is seen once `key` follows `last`; the first key counts as no change. */
const following = (last: Seen, key: string): Seen => {
  if (last.key === undefined) {
    return { key, version: last.version };
  }
  return { key, version: last.version + 1 };
};

/** A number that grows each time `key` turns into another one. */
const useVersion = (key: string | undefined): number => {
  const [seen, setSeen] = useState<Seen>({ key, version: 0 });
  useEffect(() => {
    if (key !== undefined && key !== seen.key) {
      setSeen(following(seen, key));
    }
  }, [key, seen]);
  return seen.version;
};

export { useVersion };
