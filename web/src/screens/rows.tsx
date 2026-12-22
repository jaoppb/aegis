import type { VNode } from "preact";
import { useCallback } from "preact/hooks";
import { HostRow } from "../components/host-row.tsx";
import { StackRow } from "../components/stack-row.tsx";
import type { HostLine, StackLine } from "../fleet.ts";
import { hostPath, stackPath } from "../route.ts";
import { isSyncing, useNavigation, useSyncing } from "../state.ts";
import { Rows } from "./parts.tsx";
import { statusWhileSyncing } from "./sync-actions.ts";

/** A stack row whose action opens the stack's diff. */
const StackLineRow = ({ line, label }: { readonly line: StackLine; readonly label: string }): VNode => {
  const { navigate } = useNavigation();
  const open = useCallback((): void => navigate(stackPath(line.host, line.stack)), [navigate, line]);
  return <StackRow action={{ label, onClick: open }} href={stackPath(line.host, line.stack)} {...line.row} />;
};

/** Stack rows, each opening its stack's diff with `label`. */
const StackLines = ({ lines, label }: { readonly lines: readonly StackLine[]; readonly label: string }): VNode => (
  <Rows>
    {lines.map((line) => (
      <StackLineRow key={line.row.directory} label={label} line={line} />
    ))}
  </Rows>
);

/** A host row whose name opens the Host screen and whose Sync syncs it. */
const HostLineRow = ({ line }: { readonly line: HostLine }): VNode => {
  const syncing = useSyncing();
  const { start } = syncing;
  const sync = useCallback((): void => void start({ host: line.host, kind: "host" }, [line.host]), [start, line]);
  return (
    <HostRow
      {...line}
      href={hostPath(line.host)}
      onSync={sync}
      status={statusWhileSyncing(syncing.run, line)}
      syncing={isSyncing(syncing)}
    />
  );
};

/** Host rows. */
const HostLines = ({ lines }: { readonly lines: readonly HostLine[] }): VNode => (
  <Rows>
    {lines.map((line) => (
      <HostLineRow key={line.host} line={line} />
    ))}
  </Rows>
);

export { HostLines, StackLines };
