// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";
export default defineConfig({
  plugins: [react()],
  resolve: { alias: { "@decky/ui": fileURLToPath(new URL("./preview/decky-ui.tsx", import.meta.url)),
    "@decky/api": fileURLToPath(new URL("./preview/decky-api.ts", import.meta.url)) } },
  test: { environment: "jsdom", include: ["tests/**/*.test.ts", "tests/**/*.test.tsx"], restoreMocks: true,
    // the shared panel parts import @decky/ui too: through the same alias
    server: { deps: { inline: [/@rayek[\\/]deckykit/] } } },
});
