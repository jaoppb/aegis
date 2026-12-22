import type { ComponentChildren, VNode } from "preact";
import type { ButtonVariant } from "./types.ts";

interface ButtonProps {
  readonly variant: ButtonVariant;
  readonly children: ComponentChildren;
  readonly onClick?: () => void;
  readonly busy?: boolean;
  readonly label?: string;
}

const variantClasses: Readonly<Record<ButtonVariant, string>> = {
  ghost:
    "inline-flex min-h-control shrink-0 items-center justify-center whitespace-nowrap rounded-sm px-4 py-2 font-medium text-accent-text text-body outline-focus-ring focus-visible:outline-2 focus-visible:outline-offset-2 aria-disabled:cursor-not-allowed aria-disabled:opacity-60",
  primary:
    "inline-flex min-h-control shrink-0 items-center justify-center whitespace-nowrap rounded-sm bg-accent-solid px-4 py-2 font-medium text-accent-on-solid text-body outline-focus-ring focus-visible:outline-2 focus-visible:outline-offset-2 aria-disabled:cursor-not-allowed aria-disabled:opacity-60",
  secondary:
    "inline-flex min-h-control shrink-0 items-center justify-center whitespace-nowrap rounded-sm border border-border-strong bg-bg-raised px-4 py-2 font-medium text-body text-text-primary outline-focus-ring focus-visible:outline-2 focus-visible:outline-offset-2 aria-disabled:cursor-not-allowed aria-disabled:opacity-60",
};

/**
 * Button (Figma 1:87): 36px high, a 14px medium label, the variant's fill. While `busy` it stays
 * focusable but says it is disabled (aria-disabled) and ignores clicks.
 */
export const Button = ({ variant, children, onClick, busy = false, label }: ButtonProps): VNode => {
  const handleClick = (): void => {
    if (!busy) {
      onClick?.();
    }
  };
  return (
    <button
      aria-disabled={busy}
      aria-label={label}
      className={variantClasses[variant]}
      onClick={handleClick}
      type="button"
    >
      {children}
    </button>
  );
};
