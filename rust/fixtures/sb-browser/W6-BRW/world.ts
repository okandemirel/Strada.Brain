// The browser, the network and the resolver a scenario runs in. Every call the tool makes on
// them is written to the trace; the Rust replay (crates/sb-browser/tests/world) does the same.
import { mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

export type Reply = {
  status?: number;
  headers?: [string, string][];
  setCookie?: string[];
  body?: string;
  repeat?: number;
  fail?: string;
  /** How long the answer, and then its body, takes. */
  after?: number;
  slow?: number;
};
export type Sub = { url: string; type: string; method?: string; post?: string; referer?: string };
export type PageSpec = { title?: string; sub?: Sub[]; socket?: string; popup?: string; then?: string };
export type Scenario = {
  dns?: Record<string, string[] | null>;
  net?: Record<string, Reply[]>;
  pages?: Record<string, PageSpec>;
  clicks?: Record<string, string>;
  jar?: Record<string, unknown>[];
  fail?: Record<string, string>;
  content?: string;
  result?: unknown;
  download?: { name: string; chunks: string[]; repeat?: number; error?: string };
  /** How long a call takes, by the name `fail` uses for it, or `dns <host>`. */
  hold?: Record<string, number>;
  /** On the clock of `clock.ts`. */
  timed?: boolean;
  env?: Record<string, string>;
  /** Files are read while other calls run: only the results and what is left on disk are kept. */
  loose?: boolean;
  /** The microtasks between two calls are counted. */
  counted?: boolean;
  steps: Step[];
};
export type Exec = { exec: Record<string, unknown>; chat?: string; user?: string; session?: string; readOnly?: boolean };
export type Step =
  | Exec
  | { together: Exec[] }
  | { sleep: number }
  | { close: string }
  | { dispose: true };

export const trace: unknown[] = [];
let since: { n: number } | undefined;
/** From here on, or no more, an entry ends with the microtasks since the one before: 300 are many. */
export const count = (on: boolean) => void (since = on ? { n: 0 } : undefined);
export const note = (...entry: unknown[]) => {
  if (since) {
    const mine = { n: 0 };
    entry.push(since.n);
    since = mine;
    void (async () => {
      while (mine.n < 300) {
        await null;
        mine.n++;
      }
    })();
  }
  trace.push(entry);
};

const tick = async () => {
  for (let i = 0; i < 50; i++) await new Promise((r) => setImmediate(r));
};

export function world(scenario: Scenario) {
  const hits = new Map<string, number>();
  const jar: Record<string, unknown>[] = structuredClone(scenario.jar ?? []);
  const gate = (name: string): Promise<void> | undefined => {
    const message = scenario.fail?.[name];
    const held = scenario.hold?.[name];
    if (held !== undefined) {
      return new Promise((resolve, reject) => {
        setTimeout(() => (message === undefined ? resolve() : reject(new Error(message))), held);
      });
    }
    if (message !== undefined) throw new Error(message);
    return undefined;
  };
  // A call that is not held awaits nothing more.
  const held = (name: string, signal?: AbortSignal, ms = scenario.hold?.[name]) =>
    ms === undefined
      ? undefined
      : new Promise<void>((resolve, reject) => {
          setTimeout(resolve, ms);
          signal?.addEventListener("abort", () => reject(signal.reason), { once: true });
        });

  let wait: Promise<void> | undefined;

  const lookup = async (hostname: string) => {
    note("dns", hostname);
    if ((wait = held(`dns ${hostname}`))) await wait;
    const answers = scenario.dns && hostname in scenario.dns ? scenario.dns[hostname] : ["93.184.216.34"];
    if (answers === null) {
      throw Object.assign(new Error(`getaddrinfo ENOTFOUND ${hostname}`), { code: "ENOTFOUND" });
    }
    return answers!.map((address) => ({ address, family: address.includes(":") ? 6 : 4 }));
  };

  class Agent {
    constructor(readonly options: { connect: { lookup: Function } }) {
      note("agent");
    }
    async close() {
      note("agent.close");
    }
    async destroy() {
      note("agent.destroy");
    }
  }

  const fetch = async (url: string, options: any) => {
    let pinned: unknown;
    options.dispatcher.options.connect.lookup(new URL(url).hostname, { all: true }, (_e: unknown, a: unknown) => (pinned = a));
    const body = options.body == null ? null : Buffer.from(options.body).toString("utf8");
    note("fetch", url, options.method, { ...options.headers }, body, options.redirect, pinned);
    const replies = scenario.net?.[url] ?? [{ status: 404, body: "no such page" }];
    const at = hits.get(url) ?? 0;
    hits.set(url, at + 1);
    const reply = replies[Math.min(at, replies.length - 1)]!;
    if ((wait = held("", options.signal, reply.after))) await wait;
    if (reply.fail !== undefined) throw new Error(reply.fail);
    const headers = new Headers();
    for (const [name, value] of reply.headers ?? []) headers.append(name, value);
    for (const cookie of reply.setCookie ?? []) headers.append("set-cookie", cookie);
    const status = reply.status ?? 200;
    const text = (reply.body ?? "").repeat(reply.repeat ?? 1);
    const chunks = text ? [Buffer.from(text)] : [];
    const stream = [204, 205, 304].includes(status)
      ? null
      : new ReadableStream({
          pull(c) {
            const give = () => {
              const next = chunks.shift();
              if (next) c.enqueue(new Uint8Array(next));
              else c.close();
            };
            if (reply.slow !== undefined) options.signal?.addEventListener("abort", () => note("body.broken", url), { once: true });
            const slow = held("", options.signal, reply.slow);
            return slow ? slow.then(give) : give();
          },
          cancel() {
            note("body.cancel", url);
          },
        }, { highWaterMark: 0 });
    return { status, ok: status >= 200 && status <= 299, headers, body: stream };
  };

  type Handler = (arg: any) => unknown;
  let serial = 0;

  const chromium = {
    async launch(options: unknown) {
      note("chromium.launch", options);
      if ((wait = gate("launch"))) await wait;
      return browser();
    },
  };

  function browser() {
    return {
      async newContext(options: unknown) {
        note("browser.newContext", options);
        if ((wait = gate("newContext"))) await wait;
        return context();
      },
      async close() {
        note("browser.close");
        if ((wait = gate("browser.close"))) await wait;
      },
    };
  }

  function context() {
    const id = ++serial;
    let route: Handler | undefined;
    let socket: Handler | undefined;
    const listeners: Record<string, Handler[]> = {};
    const emit = (event: string, arg: unknown) => {
      for (const listener of listeners[event] ?? []) listener(arg);
    };

    function request(url: string, type: string, extra: Partial<Sub> = {}, from?: any) {
      const headers: Record<string, string> = { accept: "*/*", "user-agent": "ua" };
      if (extra.referer) headers["referer"] = extra.referer;
      const matching = jar.filter((c) => url.includes(String(c.domain ?? "").replace(/^\./, "")));
      if (matching.length) headers["cookie"] = matching.map((c) => `${c.name}=${c.value}`).join("; ");
      return {
        url: () => url,
        isNavigationRequest: () => type === "document",
        resourceType: () => type,
        method: () => extra.method ?? "GET",
        allHeaders: async () => {
          note("request.allHeaders", url);
          if ((wait = gate("allHeaders"))) await wait;
          return { ...headers };
        },
        postDataBuffer: () => (extra.post === undefined ? null : Buffer.from(extra.post)),
        redirectedFrom: () => from ?? null,
      };
    }

    // Returns what the handler decided; `undefined` when there is no handler.
    async function intercept(made: ReturnType<typeof request>) {
      if (!route) return { continued: true } as const;
      let decided: any;
      await route({
        request: () => made,
        async continue() {
          note("route.continue", made.url());
          if ((wait = gate("route.continue"))) await wait;
          decided = { continued: true };
        },
        async abort(code: string) {
          note("route.abort", made.url(), code);
          decided = { aborted: code };
        },
        async fulfill(response: any) {
          const out: Record<string, unknown> = { status: response.status, headers: Object.entries(response.headers ?? {}) };
          if (response.body !== undefined) out.body = describe(Buffer.from(response.body));
          if (response.path !== undefined) out.file = describe(readFileSync(response.path));
          if (response.contentType !== undefined) out.contentType = response.contentType;
          note("route.fulfill", made.url(), out);
          if ((wait = gate("route.fulfill"))) await wait;
          decided = { fulfilled: response };
        },
      });
      note("route.done", made.url(), decided ? Object.keys(decided)[0] : null);
      return decided;
    }

    function page() {
      let current = "about:blank";
      const frames: Handler[] = [];
      let waiting: ((d: unknown) => void) | undefined;

      async function navigate(url: string, api: string): Promise<void> {
        const made = request(url, "document");
        const decided: any = await intercept(made);
        if (decided?.aborted) {
          const code = decided.aborted === "blockedbyclient" ? "ERR_BLOCKED_BY_CLIENT" : "ERR_FAILED";
          await tick();
          throw new Error(`${api}: net::${code} at ${url}`);
        }
        current = url;
        emit("response", { url: () => url, request: () => made });
        for (const listener of frames) listener({ url: () => url });
        await tick();
        await load(url);
      }

      async function load(url: string) {
        const spec = scenario.pages?.[url];
        for (const sub of spec?.sub ?? []) {
          const made = request(sub.url, sub.type, sub);
          const decided: any = await intercept(made);
          if (!decided?.aborted) emit("response", { url: () => sub.url, request: () => made });
          await tick();
        }
        if (spec?.socket && socket) {
          await socket({
            url: () => spec.socket,
            async close(options: unknown) {
              note("webSocket.close", spec.socket, options);
            },
          });
          await tick();
        }
        if (spec?.popup) {
          emit("page", page().page);
          await tick();
        }
        if (spec?.then) await navigate(spec.then, "page").catch((e) => note("page.navigation.failed", e.message));
      }

      const action = (name: string) => async (selector: unknown, value?: unknown) => {
        note(`page.${name}`, selector, value === undefined ? null : value);
        if ((wait = gate(`page.${name}`))) await wait;
        const to = scenario.clicks?.[String(selector)];
        if (name === "click" && to !== undefined) {
          await navigate(to, "page").catch((e) => note("page.navigation.failed", e.message));
        }
      };

      const self = {
        on(event: string, listener: Handler) {
          if (event === "framenavigated") frames.push(listener);
        },
        async setExtraHTTPHeaders(headers: unknown) {
          note("page.setExtraHTTPHeaders", headers);
        },
        async goto(url: unknown, options: unknown) {
          note("page.goto", url, options);
          if ((wait = gate("page.goto"))) await wait;
          await navigate(String(url), "page.goto");
        },
        url: () => current,
        async title() {
          note("page.title");
          if ((wait = gate("page.title"))) await wait;
          return scenario.pages?.[current]?.title ?? "Untitled";
        },
        async waitForLoadState(state: unknown, options: unknown) {
          note("page.waitForLoadState", state, options);
          if ((wait = gate("page.waitForLoadState"))) await wait;
        },
        click: action("click"),
        type: action("type"),
        fill: action("fill"),
        selectOption: action("selectOption"),
        async evaluate(fn: Function, arg: unknown) {
          const text = fn.toString();
          const kind = text.includes("scrollBy")
            ? "scroll"
            : text.includes("innerText")
              ? "innerText"
              : text.includes("__stradaEvalResult")
                ? "script"
                : "anchor";
          note("page.evaluate", kind, arg === undefined ? null : arg);
          if ((wait = gate(`evaluate.${kind}`))) await wait;
          if (kind === "innerText") return scenario.content ?? "";
          if (kind === "script") return scenario.result;
          if (kind === "anchor" && waiting && scenario.download) waiting(download(scenario.download));
          return undefined;
        },
        async screenshot(options: unknown) {
          note("page.screenshot", options);
          if ((wait = gate("page.screenshot"))) await wait;
          return Buffer.from("PNG".repeat(3));
        },
        async content() {
          note("page.content");
          if ((wait = gate("page.content"))) await wait;
          return scenario.content ?? "<html></html>";
        },
        async waitForSelector(selector: unknown, options: unknown) {
          note("page.waitForSelector", selector, options);
          if ((wait = gate("page.waitForSelector"))) await wait;
        },
        async waitForTimeout(timeout: unknown) {
          note("page.waitForTimeout", timeout);
          if ((wait = gate("page.waitForTimeout"))) await wait;
        },
        waitForEvent(event: string) {
          note("page.waitForEvent", event);
          return new Promise((resolve, reject) => {
            const message = scenario.fail?.["waitForEvent"];
            if (message !== undefined) setImmediate(() => reject(new Error(message)));
            else waiting = resolve;
          });
        },
        async close() {
          note("page.close");
        },
      };
      return { page: self };
    }

    return {
      async route(pattern: string, handler: Handler) {
        note("context.route", pattern, id);
        route = handler;
      },
      async cookies(url: string) {
        note("context.cookies", url);
        if ((wait = gate("context.cookies"))) await wait;
        return structuredClone(jar);
      },
      async addCookies(cookies: Record<string, unknown>[]) {
        note("context.addCookies", cookies.map(relative));
        if ((wait = gate("context.addCookies"))) await wait;
      },
      async routeWebSocket(pattern: string, handler: Handler) {
        note("context.routeWebSocket", pattern);
        socket = handler;
      },
      on(event: string, listener: Handler) {
        (listeners[event] ??= []).push(listener);
      },
      async newPage() {
        note("context.newPage");
        if ((wait = gate("newPage"))) await wait;
        return page().page;
      },
      async close() {
        note("context.close");
        if ((wait = gate("context.close"))) await wait;
      },
    };
  }

  function download(spec: NonNullable<Scenario["download"]>) {
    return {
      suggestedFilename: () => spec.name,
      async createReadStream() {
        note("download.createReadStream");
        const { Readable } = await import("node:stream");
        return Readable.from(
          (async function* () {
            for (const chunk of spec.chunks) yield Buffer.from(chunk.repeat(spec.repeat ?? 1));
            if (spec.error !== undefined) throw new Error(spec.error);
          })(),
        );
      },
    };
  }

  return { chromium, Agent, fetch, lookup };
}

/**
 * A cookie with its keys in one order (the port's is a struct, and the order says nothing to
 * Playwright), and a near expiry counted from the recording's clock, to the nearest ten seconds.
 */
function relative(cookie: Record<string, unknown>) {
  const out: Record<string, unknown> = {};
  for (const key of ["name", "value", "url", "domain", "path", "secure", "httpOnly", "sameSite", "expires"]) {
    if (key in cookie) out[key] = cookie[key];
  }
  const extra = Object.keys(cookie).filter((key) => !(key in out));
  for (const key of extra) out[key] = cookie[key];
  const after = Number(out["expires"]) - Date.now() / 1000;
  if (Math.abs(after) < 1e6) out["expires"] = `now+${Math.round(after / 10) * 10 || 0}`;
  return out;
}

/** Bytes as the trace holds them: a large one by its size and ends. */
export function describe(bytes: Buffer) {
  const text = bytes.toString("utf8");
  return text.length <= 200 ? text : `${bytes.length} bytes ${text.slice(0, 8)}..${text.slice(-8)}`;
}

/** The files under the scenario's project folder. */
export function files(root: string, at = ""): unknown[] {
  return readdirSync(join(root, at))
    .sort()
    .flatMap((name) => {
      const path = at ? `${at}/${name}` : name;
      return statSync(join(root, path)).isDirectory()
        ? [[`${path}/`], ...files(root, path)]
        : [[path, describe(readFileSync(join(root, path)))]];
    });
}

export function project() {
  const root = mkdtempSync(join(tmpdir(), "brw-"));
  writeFileSync(join(root, "exists.txt"), "old");
  return { root, end: () => rmSync(root, { recursive: true, force: true }) };
}
