// The route table probe over the built React portal. Not part of the committed fixture: its
// bytes follow the portal build. From the repository root, after `npm run build` in web-portal:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" TZ=UTC LANG=en_US.UTF-8 node --import tsx \
//     rust/fixtures/sb-web/W10-WEB1/record.ts /tmp/portal.json rust/fixtures/sb-web/W10-WEB1/portal.ts
//   (cd rust && SB_FIXTURE=/tmp/portal.json cargo test -p sb-web --test w10_web1_scenarios)
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve } from "node:path";

const portal = resolve(import.meta.dirname, "../../../../web-portal");
const dist = join(portal, "dist");
const walk = (dir: string): string[] =>
  readdirSync(dir).flatMap((name) => (statSync(join(dir, name)).isDirectory() ? walk(join(dir, name)) : [join(dir, name)]));
const files = walk(dist).map((path) => `/${relative(dist, path).split("\\").join("/")}`).sort();

const sources = walk(join(portal, "src"))
  .filter((path) => /\.tsx?$/.test(path) && !path.includes(".test."))
  .map((path) => readFileSync(path, "utf8"))
  .join("\n");
const found = (pattern: RegExp) => [...new Set([...sources.matchAll(pattern)].map((m) => m[1]!))].sort();
const apis = found(/["'`](\/api\/[a-zA-Z0-9/_-]+)/g);
const pages = found(/path="(\/?[a-z0-9/_-]*)"/g).map((path) => (path.startsWith("/") ? path : `/${path}`));

const same = "http://127.0.0.1:{{port}}";
const get = (path: string, headers: string[] = []) => ({ http: `GET ${path} HTTP/1.1`, headers, wait: 1 });
const send = (json: unknown) => ({ send: "a", json });

export const scenarios = [
  {
    name: "portal static",
    setup: { staticDir: dist },
    steps: [...["/", ...files, ...pages, "/?strada-setup=1&x=2"].map((path) => get(path))],
  },
  {
    name: "portal api",
    setup: { staticDir: dist },
    steps: [
      ...apis.map((path) => get(path, [`Origin: ${same}`, `Referer: ${same}/`])),
      ...apis.flatMap((path) =>
        ["POST", "PUT", "DELETE"].map((method) => ({ http: `${method} ${path} HTTP/1.1`, headers: [`Origin: ${same}`], body: "{}", wait: 1 })),
      ),
    ],
  },
  {
    name: "portal chat",
    setup: { staticDir: dist },
    steps: [
      { open: "a", headers: { Origin: same } },
      send({ type: "session_init" }),
      send({ type: "message", text: "hello", clientMessageId: "p-1" }),
      send({ type: "provider_switch", provider: "claude", model: "m" }),
      send({ type: "cancel_task" }),
    ],
  },
];
