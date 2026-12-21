// Writes the placeholder build of the dashboard: web/placeholder copied into web/dist, the directory
// the controller serves from AEGIS_WEB_DIR. The app's real build replaces this script (#350).
import { cpSync, rmSync } from "node:fs";
import { fileURLToPath } from "node:url";

const web = fileURLToPath(new URL("..", import.meta.url));
rmSync(`${web}/dist`, { recursive: true, force: true });
cpSync(`${web}/placeholder`, `${web}/dist`, { recursive: true });
