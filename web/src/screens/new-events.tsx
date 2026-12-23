import type { VNode } from "preact";
import { Button } from "../components/button.tsx";

/** The note that newer events wait, which reads them when used. */
const NewEvents = ({
  isBehind,
  isBusy,
  newest,
}: {
  readonly isBehind: boolean;
  readonly isBusy: boolean;
  readonly newest: () => void;
}): VNode | null => {
  if (!isBehind) {
    return null;
  }
  return (
    <div className="self-start">
      <Button busy={isBusy} onClick={newest} variant="secondary">
        New events · show newest
      </Button>
    </div>
  );
};

export { NewEvents };
