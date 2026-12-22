// The redaction modules on invented text. Every key below is made up and built from parts.
import {
  DEFAULT_SECRET_PATTERNS,
  applySecretPatterns,
  redactSecrets,
  redactSecretsDeep,
  sanitizeSecrets as sanitizeLeaf,
  sanitizeSecretsQuiet,
  setSanitizationCallback,
  stringifyRedacted,
} from "../../../src/security/secret-patterns.js";
import {
  SecretSanitizer,
  createSanitizationReport,
  hasSecrets,
  sanitizeError,
  sanitizeSecrets,
  sanitizeSecretsDeep,
} from "../../../src/security/secret-sanitizer.js";
import { redactSecretsInFileText, redactSensitiveText } from "../../../src/security/api-key-redaction.js";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { pack } from "./pack.mjs";

const seed = Number(process.env.SB_SEED ?? 1);
const record = recorder("sb-log redaction");
const add = (name: string, op: string, input: unknown[], call: () => unknown) =>
  record.case(name, op, pack(input), () => pack(call()));

let events: number[] = [];
setSanitizationCallback((n) => events.push(n));
const counted = <T>(call: () => T): [T, number[]] => {
  events = [];
  const out = call();
  return [out, events];
};

add("the table", "table", [], () =>
  DEFAULT_SECRET_PATTERNS.map((p) => [
    p.name,
    p.pattern.source,
    p.pattern.flags,
    typeof p.redaction === "string" ? p.redaction : "(function)",
  ]),
);

const join = (...parts: string[]) => parts.join("");
const r = (c: string, n: number) => c.repeat(n);
const alnum = "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6";
const keys: Array<[string, string]> = [
  ["openai project", join("sk-", "proj-", alnum)],
  ["openai", join("sk-", alnum)],
  ["openai dashed", join("sk-", "a-b_c-", alnum)],
  ["openai short", join("sk-", r("a", 19))],
  ["openai minimum", join("sk-", r("a", 20))],
  ["opencode", join("oc_", "sk_", alnum)],
  ["github", join("gh", "p_", alnum)],
  ["github o", join("gh", "o_", alnum)],
  ["github pat", join("github_", "pat_", alnum, "_", alnum)],
  ["slack bot", join("xo", "xb-", "fake-token-for-test")],
  ["slack app", join("xa", "pp-", "1-A-fake-token-for-test")],
  ["aws", join("AK", "IA", "IOSFODNN7EXAMPLE")],
  ["discord", join("N", "zAwMDAwMDAwMDAwMDAwMDAwN2FiY2Rl", ".ZZZZZZ.", r("x", 20))],
  ["discord no digit", join("N", r("abcd", 8), ".ZZZZZZ.", r("x", 20))],
  ["csharp namespace", "Newtonsoft.Json.Serialization.DefaultContractResolver"],
  ["telegram", join("12345", "67890:", "ABCdefGHIjklMNOpqrsTUVwxyz")],
  ["anthropic", join("sk-", "ant-", "api03-", alnum)],
  ["groq", join("gs", "k_", alnum)],
  ["gcp", join("AI", "za", r("Ab1-_", 7))],
  ["azure", join("AZURE_STORAGE_", "KEY=", alnum, "+/==")],
  ["azure dashed", join("azure-storage-", "key: '", alnum, "'")],
  ["meta", join("EA", "A", alnum)],
  ["firebase id", join('"private_', 'key_id": "', r("0a", 20), '"')],
  ["firebase mail", join('"client_', 'email" : "svc@invented', '.iam.gserviceaccount.com"')],
  ["jwt", join("ey", "Jhbg.", "ey", "Jzdw.", "sig_-1")],
  ["jwt empty parts", join("ey", "J.", "ey", "J.")],
  ["bearer", join("Bear", "er ", alnum)],
  ["bearer lower, nbsp", join("bear", "er\u00a0\u2003", alnum, "._-")],
  ["basic", join("Bas", "ic ", "QWxhZGRpbjpvcGVuIHNlc2FtZQ", "==")],
  ["webhook", join("https://hooks.", "slack.com/services/", "TFAKE/BFAKE/XXXXXXXXXXXX")],
  ["postgres", join("postgres://user:", "pw1xyz@db1.example.com:5432/app")],
  ["postgres at in password", join("postgres://admin:", "p@ss@db.internal:5432/app")],
  ["mysql dollar", join("mysql://u:", "p$&$1ss@h$&x.example")],
  ["mongodb upper", join("MongoDB://admin:", "secret123@mongo.example:27017/admin")],
  ["redis empty user", join("redis://:", "pw@localhost:6379")],
  ["postgresql scheme", join("postgresql://app:", "PW@db.example.com/x")],
  ["two urls", join("postgres://u:", "a1@h1.example and mysql://x:", "b2@h2.example")],
  ["aws secret", join("aws_secret_access_", "key=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY")],
  ["pem", join("-----BEGIN RSA PRIVATE", " KEY-----\nMIIEfake\n-----END RSA PRIVATE KEY-----\nafter")],
  ["pem open", join("-----BEGIN PRIVATE", " KEY-----\nMIIEfake\nmore")],
  ["pgp", join("-----BEGIN PGP PRIVATE", " KEY BLOCK-----\nfake\n-----END PGP PRIVATE KEY BLOCK-----")],
  ["password=", "Server=a;Password=mySecretPassword123;Database=b"],
  ["pwd short", "pwd=abc; pwd=abcd"],
  ["api_key", join('"api_', 'key": "', alnum, '"')],
  ["apikey", join("apikey = ", alnum)],
  ["env", "EXIT=1\nDEBUG=true\n_X9=a b c\nlower=kept\n X=indented"],
  ["env crlf", "A=1\r\nB=2\u2028C=3\u2029D=4"],
  ["token call", "var cacheKey = BuildCacheKeyForPlayerProfile(profile);"],
  ["token member", "CancellationToken token = cancellationTokenSource.Token;"],
  ["password quoted", 'password = "hunter2hunter2hunter2hunter2"'],
  ["secret yaml", join("secret: ", alnum)],
  ["lease path", "/var/x/strada-workspaces/task-2b4261e9f03c17f4abcd/Assets"],
  ["kelvin and long s", join("to\u212Aen=", alnum, " \u017Fecret=", alnum)],
  ["turkish", join("ŞİFRE=değer token=", alnum, " İstanbul")],
  ["emoji around", join("😀", "sk-", alnum, "😀")],
  ["lone surrogate", join("\ud800 pwd=\udc00\udc01\udc02\udc03 ", "\udfff")],
  ["nothing", "This is a normal log message with no sensitive data."],
  ["empty", ""],
];

const wraps: Array<[string, (k: string) => string]> = [
  ["bare", (k) => k],
  ["after a word", (k) => `task${k}`],
  ["after a dot", (k) => `a.${k}`],
  ["in prose", (k) => `provider said: ${k} rejected`],
  ["twice", (k) => `${k} ${k}`],
  ["assigned", (k) => `MY_TOKEN=${k}`],
  ["json", (k) => JSON.stringify({ header: k, note: "keep" })],
];

const everything = (name: string, text: string) => {
  add(`${name}: apply`, "apply", [text, 8192], () => applySecretPatterns(text, DEFAULT_SECRET_PATTERNS, 8192));
  add(`${name}: entry points`, "entries", [text], () => [
    counted(() => redactSecrets(text)),
    counted(() => sanitizeLeaf(text)),
    counted(() => sanitizeSecretsQuiet(text)),
    counted(() => sanitizeSecrets(text)),
    counted(() => sanitizeError(new Error(text))),
    hasSecrets(text),
  ]);
  add(`${name}: api key`, "apikey", [text], () => [redactSensitiveText(text), redactSecretsInFileText(text)]);
};
for (const [name, key] of keys) for (const [how, wrap] of wraps) everything(`${name}, ${how}`, wrap(key));

// The prefixes of api-key-redaction.ts, each before word-like and key-like tails.
const prefixes = ["sk-", "key-", "token-", "api_key=", "api-key: ", "apikey ", "ghp_", "ghs_", "ghr_", "xoxa-", "Bearer ", "bearer\t", join("AK", "IAIOSFODNN7EXAMPLE"), join("-----BEGIN RSA PRIVATE", " KEY-----"), "mongodb://u:p@", "mongodb+srv://u:p@"];
const tails = ["", "short", "refresh-interval-seconds", "authentication_scheme", "binding-panel-root", r("a", 24), r("a", 23), "abcdefgh1jklmnop", "abcdefghijklmnop", "cluster0.example.net", "rest/of+==" ];
for (const [i, p] of prefixes.entries()) for (const t of tails) {
  const text = `x ${p}${t} y x${p}${t}`;
  // The case is named by the prefix's place in the list: its text stays out of the file.
  add(`prefix ${i} tail ${t}`, "apikey", [text], () => [redactSensitiveText(text), redactSecretsInFileText(text)]);
}

// The caps: around 8192 and 64 KiB, a surrogate pair across the cut.
for (const max of [0, 1, 5, 100, 8191, 8192, 65536]) {
  for (const [name, text] of [
    ["plain", r("a", max + 3)],
    ["exact", r("b", max)],
    ["pair", `${r("c", Math.max(0, max - 1))}😀tail`],
    ["secret past the cut", `${r("d ", max)}${join("gh", "p_", alnum)}`],
  ] as const) {
    add(`cap ${max} ${name}`, "apply", [text, max], () => applySecretPatterns(text, DEFAULT_SECRET_PATTERNS, max));
  }
}
for (const max of [-5, 2.5, NaN, Infinity]) {
  add(`cap odd ${max}`, "apply", ["pwd=abcd and more", max], () => applySecretPatterns("pwd=abcd and more", DEFAULT_SECRET_PATTERNS, max));
}
add("sanitizeSecrets cuts", "entries", [`${r("x", 9000)}`], () => [
  counted(() => redactSecrets(r("x", 9000))),
  counted(() => sanitizeLeaf(r("x", 9000))),
  counted(() => sanitizeSecretsQuiet(r("x", 9000))),
  counted(() => sanitizeSecrets(r("x", 9000))),
  counted(() => sanitizeError(new Error(r("x", 9000)))),
  hasSecrets(r("x", 9000)),
]);

// Text large enough that V8 runs out of backtracking stack, and large text where it does not.
const huge: Array<[string, string, string, number]> = [
  ["openai", "sk-", "a", 6_000_000],
  ["discord", "N", "a1", 3_000_000],
  ["private key", join("-----BEGIN PRIVATE", " KEY-----"), "a", 2_000_000],
  ["env", "A=", "a", 2_000_000],
  ["spaces after bearer", "Bearer", " ", 2_000_000],
  ["long key", "sk-", "a", 5_500_000],
];
for (const [name, head, fill, count] of huge) {
  const text = head + fill.repeat(count);
  record.case(`huge ${name}`, "huge", [pack(head), fill, count], () => {
    const out = applySecretPatterns(text, DEFAULT_SECRET_PATTERNS, 100);
    return pack(out);
  });
}

// The class: options, statistics, non-global and function additions.
const custom = (name: string, source: string, flags: string, redaction: string) => ({ name, source, flags, redaction });
const optionSets = [
  {},
  { maxLength: 100 },
  { maxLength: 0 },
  { excludePatterns: ["openai_api_key"] },
  { excludePatterns: ["openai_api_key", "github_token", "env_value", "no_such"] },
  { additionalPatterns: [custom("custom_secret", "CUSTOM_[A-Z_]{10,}", "g", "[CUSTOM_REDACTED]")] },
  { additionalPatterns: [custom("first_only", "(a)(b)", "", "$2$1$$")] },
  { additionalPatterns: [custom("grow", "k", "gi", "$&$&$&")], maxLength: 40 },
  { additionalPatterns: [custom("env_value", "x+", "g", "")] },
  { additionalPatterns: [custom("shout", "secret\\w*", "g", "fn")] },
];
const build = (o: any) => ({
  ...o,
  ...(o.additionalPatterns && {
    additionalPatterns: o.additionalPatterns.map((p: any) => ({
      name: p.name,
      pattern: new RegExp(p.source, p.flags),
      redaction: p.redaction === "fn" ? (m: string) => m.toUpperCase() + "$&" : p.redaction,
    })),
  }),
});
const samples = [
  "",
  "normal text",
  join("Custom: CUSTOM_SECRET_KEY and sk-", alnum),
  "abab secretly secret_two kkk xxxx",
  "pwd=abcd",
  r("x", 160),
  `${r("y", 98)}😀😀`,
  join(`a ${"sk-"}`, alnum, "\n  gh", "p_", alnum, "\nPassword: secret12345"),
  keys.map(([, k]) => k).join(" | "),
];
optionSets.forEach((options, i) =>
  samples.forEach((text, j) => {
    add(`sanitizer ${i}.${j}`, "sanitizer", [options, text], () => {
      const s = new SecretSanitizer(build(options));
      return [s.sanitize(text), s.containsSecrets(text), s.getActivePatterns()];
    });
    add(`sanitize with ${i}.${j}`, "with", [options, text], () => counted(() => sanitizeSecrets(text, build(options))));
  }),
);
for (const list of [[], [0], [1, 2], [0, 1, 2, 3, 4, 5, 6, 7, 8]]) {
  const texts = list.map((i) => samples[i]!);
  add(`report ${list.join("")}`, "report", [texts, "test-batch"], () =>
    createSanitizationReport(texts.map((t) => new SecretSanitizer().sanitize(t)), "test-batch"),
  );
}

// Structured values.
const k = join("sk-", "proj-", alnum);
const values: unknown[] = [
  "plain", k, 0, false, null, undefined,
  [], {},
  { token: "abcdefghijklmnopqrstuvwxyz", note: "keep me" },
  { password: "abcdefghijklmnopqrstuvwx", api_key: "abcdefghijklmnopqrstuvwx", other: "abcdefghijklmnopqrstuvwx" },
  { password: "short", secret: 12345678901234567890, key: ["abcdefghijklmnopqrstuvwxyz"] },
  [{ toolName: "file_read", output: "line\n".repeat(4000), input: { path: "a.cs", auth: join("Bear", "er ", k) } }],
  { list: [`use ${k}`], nested: { [k]: 1 } },
  { [`a ${k}`]: 1, [`a ${join("sk-", "proj-", alnum, "z")}`]: 2, last: 3 },
  JSON.parse('{"__proto__":{"a":1},"b":2,"10":"x","2":"y"}'),
  { "quote\"key": join("to", "ken=") + alnum, "uni\u{1F600}": "\ud800", "\udc00": "lone" },
  { key: "abcdefghij\nklmnopqrstuvwxyz0123", pwd: "a\"bcdefghijklmnopqrstuvwxyz" },
  { deep: { deeper: { deepest: [[[[[[[[[[[[k]]]]]]]]]]]] } } },
  { quota: null, gone: undefined, list: [undefined, 1.5, -0, 1e21] },
];
values.forEach((value, i) =>
  add(`deep ${i}`, "deep", [value], () => [
    counted(() => redactSecretsDeep(value)),
    counted(() => stringifyRedacted(value)),
    counted(() => sanitizeSecretsDeep(value)),
  ]),
);

// Where the deep walks give up. Node's own boundary moves with the caller's depth and with how
// warm the function is (cold, from a module's top level: 3,125 nested objects, 1,562 arrays; by
// this point of this recording 5,000 objects still pass), so both sides stay well clear.
for (const [kind, n] of [["object", 2500], ["object", 16_000], ["array", 1000], ["array", 8000]] as const) {
  add(`depth ${kind} ${n}`, "depth", [kind, n], () => {
    let value: unknown = "x";
    for (let i = 0; i < n; i++) value = kind === "array" ? [value] : { next: value };
    return [redactSecretsDeep, sanitizeSecretsDeep].map((walk) => {
      try {
        walk(value);
        return "ok";
      } catch (error: any) {
        return `${error.name}: ${error.message}`;
      }
    });
  });
}

// Text assembled at random from fragments of what the patterns look for.
const fragments = [
  "sk-", "proj-", "ant-api03-", "oc_sk_", "ghp_", "github_pat_", "xoxb-", "AKIA", "N", "M", ".", ":", "@", "/", "//", "\\", " ", "\n", "\t", "=", '"', "'", ";", "&", "(", "$&", "-", "_", "+", "eyJ", "Bearer", "basic ", "postgres://", "mongodb://", "redis://",
  "password", "pwd", "token", "secret", "key", "api_key", "aws_secret", "AZURE_X_KEY", "private_key_id", "client_email", "-----BEGIN ", "-----END ", "PRIVATE KEY", "-----", "KEY", "A_B", "123456789", "0", "a", "Z", "ü", "😀", "gsk_", "EAA", "AIza",
  "abcdefghijklmnopqrstuvwxyz", "0123456789abcdef0123456789abcdef01234567", "ABCDEF", "https:", "hooks.slack.com/services/T1/B2/", ".iam.gserviceaccount.com",
];
const next = random(seed);
const pick = () => fragments[Math.floor(next() * fragments.length)]!;
for (let i = 0; i < 700; i++) {
  const text = Array.from({ length: 1 + Math.floor(next() * 14) }, pick).join("");
  add(`random ${seed}.${i}`, "random", [text], () => [
    applySecretPatterns(text, DEFAULT_SECRET_PATTERNS, 120),
    redactSensitiveText(text),
    redactSecretsInFileText(text),
  ]);
}

// Sticky patterns, lengths that are no whole number of characters, and a name that is no key.
const oddOptions: any[] = [
  { additionalPatterns: [custom("sticky", "a", "y", "S")] },
  { additionalPatterns: [custom("sticky all", "a", "gy", "S")] },
  { additionalPatterns: [custom("sticky folded", "A(b)?", "yi", "$1S")] },
  { additionalPatterns: [custom("sticky function", "a", "y", "fn")] },
  { additionalPatterns: [custom("__proto__", "qqq", "g", "R")] },
  { additionalPatterns: [custom("toString", "qqq", "g", "R"), custom("7", "q", "g", "r"), custom("constructor", "r", "g", "c")] },
  { maxLength: -Infinity },
  { maxLength: -1e300 },
  { maxLength: 10.5 },
  { maxLength: -5 },
  { maxLength: -0.5 },
  { maxLength: 0.5 },
  { maxLength: NaN },
  { maxLength: Infinity },
];
const oddTexts = ["", "hello", "aay", "aaa", "baa", "aab", "ab ab", "qqqqqq", "hello world and more text here", join("sk-", r("a", 50))];
oddOptions.forEach((options, i) => {
  oddTexts.forEach((text, j) => {
    add(`odd sanitizer ${i}.${j}`, "sanitizer", [options, text], () => {
      const s = new SecretSanitizer(build(options));
      return [s.sanitize(text), s.containsSecrets(text), s.getActivePatterns()];
    });
    if (options.additionalPatterns) {
      add(`odd apply ${i}.${j}`, "applyWith", [options, text, 8192], () => applySecretPatterns(text, build(options).additionalPatterns, 8192));
    }
  });
  add(`odd report ${i}`, "reportWith", [options, oddTexts, "odd"], () =>
    createSanitizationReport(oddTexts.map((t) => new SecretSanitizer(build(options)).sanitize(t)), "odd"),
  );
});
[undefined, null, "", "x", 0, [undefined], { a: undefined }].forEach((value, i) =>
  add(`stringify ${i}`, "stringify", [value], () => stringifyRedacted(value)),
);

// Additions of the caller's own, at random: every flag, empty matches and replacement tokens.
const other = random(seed + 1);
const oneOf = <T>(list: T[]) => list[Math.floor(other() * list.length)]!;
const sources = ["a", "a+", "a*", "^a", "a$", "(a)(b)?", "\\b", "$", "(?<n>a)", ".", "x|", "é", "\\ud83d", "😀", "[^a]*", "(?=a)", "(?<=a)b"];
const flagSets = ["", "g", "y", "gy", "i", "yi", "m", "gm", "s", "u", "gu", "yu", "gyu"];
const templates = ["S", "", "$1", "$2", "$&$&", "$<n>", "$`", "$'", "$$", "$0", "fn"];
const atoms = ["a", "b", "A", "\n", " ", "x", "é", "😀", "\ud800", "pwd=abcd", join("sk-", alnum)];
for (let i = 0; i < 800; i++) {
  const options: any = {
    additionalPatterns: Array.from({ length: 1 + Math.floor(other() * 2) }, (_, n) =>
      custom(`own${n}`, oneOf(sources), oneOf(flagSets), oneOf(templates)),
    ),
  };
  if (other() < 0.4) options.maxLength = oneOf([0, 1, 3, 7.5, -1, -2.5, 20, 1e9]);
  const text = Array.from({ length: Math.floor(other() * 9) }, () => oneOf(atoms)).join("");
  add(`random class ${seed}.${i}`, "sanitizer", [options, text], () => {
    const s = new SecretSanitizer(build(options));
    return [s.sanitize(text), s.containsSecrets(text), s.getActivePatterns()];
  });
}
setSanitizationCallback(null);
record.write();
