import type { VNode } from "preact";
import { Button } from "./button.tsx";
import type { ErrorBannerProps } from "./types.ts";

/** Error banner (Figma 1:113): what failed, what is unaffected, and an optional action (none for 403, 421). */
export const ErrorBanner = ({ title, explanation, action }: ErrorBannerProps): VNode => (
  <div
    className="border-status-danger bg-status-danger-tint flex flex-col gap-4 rounded-md border p-4 md:flex-row md:items-start"
    role="alert"
  >
    <div className="flex min-w-0 flex-1 flex-col gap-1">
      <p className="text-body text-text-primary font-semibold">{title}</p>
      <p className="text-label text-text-muted">{explanation}</p>
    </div>
    {action !== undefined && (
      <Button onClick={action.onClick} variant="secondary">
        {action.label}
      </Button>
    )}
  </div>
);
