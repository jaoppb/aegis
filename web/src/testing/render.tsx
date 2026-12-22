// Render the whole dashboard at a path, as a reader would open it.
import { render } from "@testing-library/preact";
import { App } from "../app.tsx";

/** Render the App at `path`. */
const renderAt = (path: string): ReturnType<typeof render> => {
  globalThis.history.replaceState(null, "", path);
  return render(<App />);
};

export { renderAt };
