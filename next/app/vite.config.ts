import { defineConfig } from "vite";
import preact from "@preact/preset-vite";
import { join, resolve } from "node:path";
import { appendFileSync } from "node:fs";
import { tmpdir } from "node:os";

/** The design jig's Send (src/jig.tsx): the dev server appends what it posts to a file, one JSON
 *  line a send, for the chat building the design to watch. Never part of a build. */
const jig = {
  name: "linflow-jig",
  apply: "serve" as const,
  configureServer(server: any) {
    server.middlewares.use("/__jig", (req: any, res: any) => {
      let body = "";
      req.on("data", (c: Buffer) => (body += c));
      req.on("end", () => {
        appendFileSync(process.env.JIG_OUT ?? join(tmpdir(), "linflow-jig.jsonl"), body.replace(/\n/g, " ") + "\n");
        res.end("ok");
      });
    });
  },
};

// Four pages, one per window: the dashboard, the pill, the toasts and the call tracker.
export default defineConfig({
  plugins: [preact(), jig],
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  build: {
    target: "es2022",
    outDir: "dist",
    emptyOutDir: true,
    rollupOptions: {
      input: {
        main: resolve(__dirname, "index.html"),
        pill: resolve(__dirname, "pill.html"),
        toast: resolve(__dirname, "toast.html"),
        tracker: resolve(__dirname, "tracker.html"),
      },
    },
  },
  test: { environment: "node" },
} as any);
