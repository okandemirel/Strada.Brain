// Records the functions of `browser-automation.ts` that need no browser, on drawn inputs
// (`SB_SEED` draws others).
import { registerHooks } from "node:module";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const inner = ["looksLikeExpression", "originOf", "isSafeCookieField", "defaultCookiePath", "normalizeUrl", "schemeOf", "mayFlattenRedirect"];
registerHooks({
  load(url, context, next) {
    const loaded = next(url, context);
    if (!url.endsWith("/src/agents/tools/browser-automation.ts")) return loaded;
    return { ...loaded, source: `${loaded.source}\nexport { ${inner.join(", ")} };\n` };
  },
});
const original: any = await import("../../../../src/agents/tools/browser-automation.js");
// The answer with an expiry that `Max-Age` counts from now as `{ from: seconds }`.
const parse = (header: string, hop: string) => {
  const real = Date.now;
  const at = (seconds: number) => {
    Date.now = () => seconds * 1000;
    return original.parseSetCookie(header, hop);
  };
  const [cookie, later] = [at(1_000_000), at(2_000_000)];
  Date.now = real;
  if (cookie?.expires !== later?.expires) cookie.expires = { from: cookie.expires - 1_000_000 };
  // In one order of keys: the port's cookie is a struct.
  const keys = ["name", "value", "url", "domain", "path", "sameSite", "httpOnly", "secure", "expires"];
  return cookie && Object.fromEntries(keys.filter((key) => key in cookie).map((key) => [key, cookie[key]]));
};

const seed = Number(process.env.SB_SEED ?? 5);
const next = random(seed);
const count = seed === 5 ? 40 : 4000;
const one = <T>(items: T[]): T => items[Math.floor(next() * items.length)]!;
const some = <T>(items: T[], most: number) => Array.from({ length: Math.floor(next() * (most + 1)) }, () => one(items));

const hosts = ["a.example", "A.Example.", "www.a.example", "b.example", "example", "co.uk", "x.co.uk", "y.x.co.uk", "github.io", "u.github.io", "127.0.0.1", "[::1]", "xn--bcher-kva.example", "bücher.example", "a.com.au", "İ.example", "a..b", "com", ""];
const host = () => (next() < 0.4 ? one(["a.example", "www.a.example", "example"]) : one(hosts));
const parts = ["/", "a", "b/", "%2e%2e", "..", ".", "é", " ", "?q=1", "#f", ";v", "//", "\\", "index.html"];
const url = () => (next() < 0.1 ? one(["", "nope", "about:blank", "data:text/html,x", "blob:https://a.example/1", "HTTP://a", "//a.example/", "x:y:z", "a:", "https://", "file:///etc/x"]) : `${one(["http", "https", "HTTPS", "ws"])}://${one(["", "", "u:p@"])}${host()}${one(["", "", ":443", ":80", ":8080"])}${next() < 0.9 ? "/" : ""}${some(parts, 4).join("")}`);
const path = () => one(["", "/", "/a", "/a/", "/a/b", "a", "/A", "/ab", "//", "/a%20", "/é"]);
const space = () => one(["", "", " ", "\t", "  ", "\u00a0", "\n"]);
const text = () => some(["a", "B", "1", "=", ";", ",", " ", '"', "\\", "é", "𝔸", "\r", "\u0000", "\u007f", "\u001f", "\t", "\ufeff", "%3D", "-", "_", ":"], 6).join("");
const date = () => one(["Wed, 01 Jan 2070 00:00:00 GMT", "Wed, 01-Jan-2070 00:00:00 GMT", "0", "soon", "2070-01-01", "Thu, 01 Jan 1970 00:00:00 GMT", "1 Jan 2070", "Jan 1 2070 10:00 +0200", "", "2070-13-01", "99999999999999", "Wed, 01 Jan 69 00:00:00 GMT", "Wed, 01 Jan 2070 00:00:00.500 UTC", "-1", "2070"]);
const attribute = () => {
  const [name, value] = one<[string, () => string]>([
    ["Path", path], ["Domain", () => one(["", "."]) + host()], ["Expires", date],
    ["Max-Age", () => one(["0", "10", "-5", "+7", "1.5", "abc", "", "1e3", "0x10", "99999999999999999999", " 12 ", "-0", "12abc", "٣"])],
    ["Secure", () => one(["", "no"])], ["HttpOnly", () => ""], ["SameSite", () => one(["Lax", "strict", "NONE", "none ", "odd", ""])], ["Partitioned", () => ""], ["Priority", () => "High"],
  ]);
  const key = one([name, name.toLowerCase(), name.toUpperCase()]);
  return `;${space()}${key}${space()}${next() < 0.9 ? `=${space()}${value()}${space()}` : ""}`;
};
const setCookie = () => `${space()}${one(["sid", "a", "__Host-x", "__Secure-y", "__host-z", "", text()])}${space()}${next() < 0.95 ? "=" : ""}${space()}${text()}${Array.from({ length: Math.floor(next() * 5) }, attribute).join("")}`;
const maybe = <T>(make: () => T) => (next() < 0.7 ? make() : undefined);
const jarCookie = (hop: string) => JSON.parse(JSON.stringify({
  name: one(["n", "n", "n", "", "a b", text()]), value: one(["v", "v", "", text()]), domain: maybe(() => one(["", "."]) + (next() < 0.6 ? new URL(original.originOf(hop) === "null" || !URL.canParse(hop) ? "http://a.example" : hop).hostname : host())), path: maybe(() => one([path(), "/"])),
  expires: maybe(() => one([-1, 0, 1, 0.5, 1e12])), httpOnly: maybe(() => next() < 0.5),
  secure: maybe(() => next() < 0.5), sameSite: maybe(() => one(["Strict", "Lax", "None"])),
}));
const request = (hop: string) => JSON.parse(JSON.stringify({ requestedUrl: next() < 0.5 ? hop : url(), method: one(["GET", "POST", "head", "HEAD", "get", "TRACE", "PUT", ""]), topLevelNavigation: next() < 0.5, secFetchSite: maybe(() => one(["same-origin", "same-site", "cross-site", "none", "odd", ""])) }));
const code = ["eval", "(", ")", " ", "\n", "new Function", "import", "fetch", "XMLHttpRequest", "WebSocket", "document", ".", "cookie", "write", "innerHTML", "=", "window", "open", "location", "href", "[", "]", "'", '"', "`", "\\", "//", "/*", "*/", "{", "}", ";", "return", "const", "x", "é", "𝔸", "top", "parent", "frames", "self", "globalThis", "constructor", "__proto__", "Reflect", "Proxy", "navigator", "sendBeacon", "postMessage", "$", "${", "if", "class", "\u2028", "\u00a0", "1", ",", "eval (", "['fetch']", '["cookie"]', "atob", "String.fromCharCode", "\\u0065val"];
const script = () => some(code, 9).join(one(["", "", " "]));

const record = recorder("sb-browser/pure");
const validate = original.BrowserAutomationTool.prototype.validateScript;
const draw = (op: string, times: number, make: () => unknown[], call: (...args: any[]) => unknown) => {
  for (let i = 0; i < count * times; i++) {
    const input = make();
    record.case(`${op} ${i}`, op, input, () => call(...input) ?? null);
  }
};
draw("parseSetCookie", 4, () => [setCookie(), url()], parse);
draw("cookieAppliesTo", 3, () => { const hop = url(); return [jarCookie(hop), hop, request(hop)]; }, original.cookieAppliesTo);
draw("cookieDomainMatches", 1, () => [host(), one(["", "."]) + host()], original.cookieDomainMatches);
draw("cookiePathMatches", 1, () => [path(), path()], original.cookiePathMatches);
draw("isLikelyPublicSuffix", 1, () => [some(["co", "com", "uk", "example", "github", "io", "a", "gov", "éé", "𝔸𝔸", ""], 3).join(".")], original.isLikelyPublicSuffix);
draw("isSameSiteUrl", 1, () => [url(), url()], original.isSameSiteUrl);
draw("isSafeCookieField", 1, () => [text()], original.isSafeCookieField);
draw("urls", 3, () => [url()], (u) => [original.normalizeUrl(u), original.originOf(u), original.schemeOf(u), original.relativeBaseOf(u)]);
draw("mayFlattenRedirect", 1, () => [url(), url(), one(["image", "script", "stylesheet", "font", "media", "document", "fetch", ""])], original.mayFlattenRedirect);
draw("credentialHeadersForRequest", 1, () => { const u = url(); return [{ origin: next() < 0.7 ? original.originOf(u) : url(), headers: one([{}, { a: "1" }]) }, u, one([null, "same-origin", "cross-site", "none", "same-site", ""])]; }, (c, u, s) => original.credentialHeadersForRequest(c, u, s ?? undefined));
draw("script", 6, () => [script()], (s) => [validate.call(null, s), original.looksLikeExpression(s)]);
record.write();
process.exit(0);
