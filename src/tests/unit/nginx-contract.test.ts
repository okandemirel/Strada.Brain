/**
 * nginx /health contract (14F2 / D71, second half).
 *
 * `location /health` answered `return 200 "healthy"` from nginx itself. A load
 * balancer, an orchestrator probe or an operator hitting that path therefore
 * got "healthy" while the backend behind it was dead, restarting or wedged —
 * the reverse proxy reported its own liveness under the application's health
 * path. The nginx-level check has its own path (`/nginx-health`), and `/health`
 * must reach the backend.
 *
 * Asserted over the config text: nginx cannot run in this environment, and the
 * property in question is which upstream a location routes to.
 */

import { describe, it, expect } from "vitest";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const conf = readFileSync(path.join(repoRoot, "nginx", "nginx.conf"), "utf8");

/** Every `location <match> { … }` body, brace-balanced. */
function locations(source: string, match: string): string[] {
  const found: string[] = [];
  const opener = new RegExp(`location\\s+(?:=\\s+)?${match.replace(/\//g, "\\/")}\\s*\\{`, "g");
  let hit: RegExpExecArray | null;
  while ((hit = opener.exec(source)) !== null) {
    let depth = 1;
    let i = hit.index + hit[0].length;
    const start = i;
    while (i < source.length && depth > 0) {
      if (source[i] === "{") depth++;
      else if (source[i] === "}") depth--;
      i++;
    }
    found.push(source.slice(start, i - 1));
  }
  return found;
}

describe("nginx.conf", () => {
  it("declares a /health location in every server block", () => {
    const serverBlocks = conf.split(/\n\s{4}server\s*\{/).slice(1);
    expect(serverBlocks.length).toBeGreaterThanOrEqual(2);
    for (const block of serverBlocks) {
      expect(locations(block, "/health").length, "server block without /health").toBeGreaterThan(0);
    }
  });

  it("routes /health to the application backend, never answering from nginx", () => {
    const healthBlocks = locations(conf, "/health");
    expect(healthBlocks.length).toBeGreaterThan(0);
    for (const body of healthBlocks) {
      expect(body).toMatch(/proxy_pass\s+http:\/\/strata_backend/);
      expect(body).not.toMatch(/return\s+200/);
    }
  });

  it("keeps the nginx-level liveness check on its own path", () => {
    const own = locations(conf, "/nginx-health");
    expect(own.length).toBe(1);
    expect(own[0]).toMatch(/return\s+200/);
  });
});

/** Active (uncommented) configuration only. */
const active = conf
  .split("\n")
  .map((line) => line.replace(/#.*$/, ""))
  .join("\n");

describe("nginx.conf hardening (OPS-19)", () => {
  it("sends `Connection: upgrade` only for WebSocket handshakes", () => {
    // Forced on every request it defeated the upstream keepalive pool.
    expect(active).not.toMatch(/proxy_set_header\s+Connection\s+"upgrade"/);
    expect(active).toMatch(/map\s+\$http_upgrade\s+\$connection_upgrade\s*\{[^}]*default\s+upgrade;[^}]*''\s+'';/);
    // The portal's chat WebSocket connects on `/` of the HTTPS server.
    const httpsRoot = locations(active.slice(active.indexOf("listen 443")), "/")[0];
    expect(httpsRoot).toMatch(/proxy_set_header\s+Connection\s+\$connection_upgrade/);
  });

  it("keeps /metrics off the public internet", () => {
    const metrics = locations(active, "/metrics");
    expect(metrics.length).toBe(1);
    expect(metrics[0]).toMatch(/deny\s+all;/);
  });

  it("sends HSTS from the HTTPS server", () => {
    expect(active).toMatch(/add_header\s+Strict-Transport-Security\s+"max-age=\d+/);
  });

  it("allows eval in no Content-Security-Policy", () => {
    expect(active).not.toMatch(/'unsafe-eval'/);
  });

  it("sets a request body limit instead of the 1 MB default", () => {
    expect(active).toMatch(/client_max_body_size\s+\d+[kmg];/i);
  });

  it("uses no add_header inside a location of the HTTPS server (it would drop the security headers there)", () => {
    const https = active.slice(active.indexOf("listen 443"));
    const offenders = [...https.matchAll(/location\s+[^{]+\{([^{}]*)\}/g)]
      .filter((m) => /\badd_header\b/.test(m[1]!))
      .map((m) => m[0].split("{")[0]!.trim());
    expect(offenders).toEqual([]);
  });
});

/** A server block's text, and that text with its `location { … }` blocks cut out. */
function httpsServer(): { all: string; topLevel: string } {
  const all = active.slice(active.indexOf("listen 443"));
  return { all, topLevel: all.replace(/location\s+[^{}]+\{[^{}]*\}/g, "") };
}

/** Every `location <spec> { body }` of a config slice; no location here nests another. */
function allLocations(source: string): Array<{ spec: string; body: string }> {
  return [...source.matchAll(/location\s+([^{}]+?)\s*\{([^{}]*)\}/g)].map((m) => ({ spec: m[1]!, body: m[2]! }));
}

/**
 * authz-trust-004. The portal trusts the first identity it issues as the owner
 * and has no login of its own, and the shipped proxy asked for none.
 */
describe("nginx.conf asks for credentials (authz-trust-004)", () => {
  it("requires a password from the operator's file for every location of the HTTPS server", () => {
    const { topLevel } = httpsServer();
    expect(topLevel).toMatch(/^\s*auth_basic\s+"[^"]+";/m);
    expect(topLevel).toMatch(/^\s*auth_basic_user_file\s+\/etc\/nginx\/auth\/htpasswd;/m);
  });

  it("lifts it only for the health checks and the address-restricted metrics", () => {
    const { all } = httpsServer();
    const open = allLocations(all).filter((l) => /\bauth_basic\s+off;/.test(l.body));
    expect(open.map((l) => l.spec).sort()).toEqual(["/metrics", "= /health", "= /nginx-health"]);
    expect(open.find((l) => l.spec === "/metrics")!.body).toMatch(/deny\s+all;/);
    expect(all).not.toMatch(/\bsatisfy\s+any\b/);
    // Nothing overrides it with another realm or password file.
    for (const { spec, body } of allLocations(all)) {
      expect(body.replace(/\bauth_basic\s+off;/g, ""), spec).not.toMatch(/\bauth_basic/);
    }
  });

  it("sends the unauthenticated health check to the backend's /health and nowhere else", () => {
    // Without a URI in proxy_pass nginx forwards the request line as sent,
    // which the backend can read as another route than the location matched.
    const health = allLocations(active).filter((l) => l.spec.endsWith("/health") && !l.spec.endsWith("nginx-health"));
    expect(health.length).toBeGreaterThanOrEqual(2);
    for (const { spec, body } of health) {
      expect(spec).toBe("= /health");
      expect(body).toMatch(/proxy_pass\s+http:\/\/strata_backend\/health;/);
      // The query is appended to that URI, and the web channel answers its
      // health check only for the bare path.
      expect(body).toMatch(/set\s+\$args\s+"";/);
    }
  });

  it("proxies nothing but the health check over plain HTTP", () => {
    const http = active.slice(active.indexOf("listen 80"), active.indexOf("listen 443"));
    expect(allLocations(http).filter((l) => l.body.includes("proxy_pass")).map((l) => l.spec)).toEqual(["= /health"]);
  });

  it("keeps the proxy password away from the application", () => {
    // The web channel forwards a request's Authorization header to the
    // dashboard in place of the dashboard token.
    const proxied = allLocations(httpsServer().all).filter(
      (l) => l.body.includes("strata_backend") && l.spec !== "= /health",
    );
    expect(proxied.map((l) => l.spec).sort()).toEqual(["/", "/api/", "/ws"]);
    for (const { spec, body } of proxied) {
      expect(body, spec).toMatch(/proxy_set_header\s+Authorization\s+"";/);
    }
  });
});
