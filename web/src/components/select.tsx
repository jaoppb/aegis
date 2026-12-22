import type { VNode } from "preact";
import { useCallback } from "preact/hooks";

interface SelectProps {
  readonly label: string;
  readonly value: string;
  readonly options: readonly string[];
  readonly onChange: (value: string) => void;
  readonly busy?: boolean;
}

/** Select (Figma 21:17): a native select for a sync scope, its accessible name saying what it picks. */
export const Select = ({ label, value, options, onChange, busy = false }: SelectProps): VNode => {
  const handleChange = useCallback(
    (event: Event): void => {
      const { target } = event;
      if (target instanceof HTMLSelectElement) {
        onChange(target.value);
      }
    },
    [onChange],
  );
  return (
    <select
      aria-disabled={busy}
      aria-label={label}
      className="min-h-control min-w-col-160 border-border-strong bg-bg-raised text-body text-text-primary outline-focus-ring rounded-sm border py-2 pr-2 pl-3 focus-visible:outline-2 focus-visible:outline-offset-2 aria-disabled:opacity-60"
      onChange={handleChange}
      value={value}
    >
      {options.map((option) => (
        <option key={option} value={option}>
          {option}
        </option>
      ))}
    </select>
  );
};
