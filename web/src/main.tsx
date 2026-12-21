// The dashboard's entry: its fonts (self-hosted, so the shell's CSP allows them), its styles and
// the app, mounted on #app.
import "@fontsource-variable/inter";
import "@fontsource/roboto-mono";
import "./styles/app.css";
import { render } from "preact";
import { App } from "./app.tsx";

const root = document.querySelector("#app");
if (root !== null) {
  render(<App />, root);
}
