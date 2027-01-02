// Records what `src/security/auth-hardened.ts` and `src/security/communication.ts` do in the
// original. `sb-security/tests/w2_sec3_replay.rs` runs the same cases on the port.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-security/W2-SEC3/record.ts \
//     rust/fixtures/sb-security/W2-SEC3/cases.json
//
// Recorded with Node 26.15.0. SB_SEED draws other random inputs: `heldout.json` was made with one
// after the port. A case is a list of steps on fresh objects; its result is one entry a step: what
// came back or was thrown, and what was logged and drawn on the way. The clock steps by one at
// every read, so a read more or less shows. `certs.json` holds certificates made with the openssl
// tool for this unit; no key of theirs is kept. `$D` is the case's own folder.
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { maskDir, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogRingBuffer, getLogger } from "../../../../src/utils/logger.js";
import { readFixtureText } from "../../../crates/sb-replay/node/pack.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

// ── Pinned world ───────────────────────────────────────────────────────────
createLogger("debug", path.join(tmpdir(), "sb-security.log"));
// Only the ring: a file that has not flushed would hold every later line back.
for (const transport of [...getLogger().transports]) if (transport.constructor.name !== "RingBufferTransport") getLogger().remove(transport);

const T0 = Date.UTC(2030, 0, 1);
let base = T0;
let ticks = 0;
// Only the reads of the two files tick: the logger reads the clock too.
const tick = (): number => {
  const caller = new Error().stack?.split("\n")[3] ?? "";
  return /[\\/]src[\\/]security[\\/](auth-hardened|communication)\.ts/.test(caller) ? base + ticks++ : T0;
};
const RealDate = Date;
(globalThis as any).Date = class extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(tick());
    else super(...(args as [any]));
  }
  static override now(): number {
    return tick();
  }
};

// What happened on the way is read from the logger's own ring: the draws and the validator's calls
// are logged there too, so their order among the lines holds.
const MARK = "-- replay mark --";
const mark = () => getLogger().debug(MARK);
const plain = (v: any): any => {
  if (v instanceof RealDate) return { date: v.getTime() };
  if (v instanceof Error) return { error: { message: v.message, code: (v as any).code } };
  if (Array.isArray(v)) return v.map(plain);
  // An error's stack names the engine's frames and this machine's folders, which no port has.
  if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).filter(([k]) => k !== "stack").map(([k, x]) => [k, plain(x)]));
  return v;
};
const since = (): unknown[] => {
  const ring = getLogRingBuffer();
  let from = ring.length - 1;
  while (from >= 0 && ring[from]!.message !== MARK) from--;
  if (from < 0) throw new Error("the mark is gone");
  return ring.slice(from + 1).map((e) => [e.level, e.message, e.meta === undefined ? null : plain(e.meta)]);
};

let draws = 0;
const realRandomBytes = crypto.randomBytes;
(crypto as any).randomBytes = (size: number) => {
  const out = realRandomBytes(size);
  draws++;
  for (let j = 0; j < out.length; j++) out[j] = (draws * 37 + j * 11 + 5) & 255;
  getLogger().debug(`random ${out.length}`);
  return out;
};
syncBuiltinESMExports();

const auth = await import("../../../../src/security/auth-hardened.js");
const comm = await import("../../../../src/security/communication.js");

const record = recorder("sb-security/W2-SEC3");
const seed = Number(process.env.SB_SEED ?? 20261226);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const many = <T>(n: number, make: () => T): T[] => Array.from({ length: n }, make);
const scale = Number(process.env.SB_COUNT ?? 1);

const reset = () => {
  base = T0;
  ticks = 0;
  draws = 0;
  auth.resetAuthManagerForTests();
};

const thrown = (e: any) => ({ name: String(e?.name), message: String(e?.message) });
const done = (result: () => unknown): any => {
  let out: any;
  mark();
  try {
    out = { r: result() };
  } catch (e) {
    out = { threw: thrown(e) };
  }
  out.log = since();
  return out;
};
const doneAsync = async (result: () => unknown): Promise<any> => {
  let out: any;
  mark();
  try {
    out = { r: await result() };
  } catch (e) {
    out = { threw: thrown(e) };
  }
  out.log = since();
  return out;
};

let serial = 0;
async function scenario(op: string, input: any, steps: any[], run: (step: any[], at: number) => unknown): Promise<void> {
  const results: any[] = [];
  for (let i = 0; i < steps.length; i++) {
    const step = steps[i];
    if (step[0] === "advance") {
      base += step[1];
      results.push(null);
    } else if (step[0] === "clock") {
      base = step[1];
      ticks = 0;
      results.push(null);
    } else results.push(await doneAsync(() => run(step, i)));
  }
  record.case(`${op} ${serial++}`, op, { ...input, steps }, () => results);
}

/** The optional fields that are there. */
const present = (o: any) => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));

// ── Brute force ────────────────────────────────────────────────────────────
const keys = ["a", "b", "c", "10.0.0.1", "2001:db8::1", "é", "", "k1", "k2", "k3", "k4", "k5", "k6"];
const numbers = [undefined, 1, 2, 3, 5, 0, -1, 2.5, NaN, Infinity];
const brute = async (options: any, steps: any[]) => {
  reset();
  const guard = new auth.BruteForceProtection(options.max, options.lockout, present({
    forgetAfterMs: options.forget,
    maxTrackedKeys: options.cap,
  }));
  await scenario("brute", present(options), steps, ([what, key]) => {
    if (what === "can") return present(guard.canAttempt(key));
    if (what === "fail") return guard.recordFailure(key) ?? null;
    if (what === "success") return guard.recordSuccess(key) ?? null;
    if (what === "reset") return guard.reset(key) ?? null;
    if (what === "count") return guard.getAttemptCount(key);
    return guard.trackedKeyCount;
  });
};
const bruteStep = (pool: string[]) => (): any[] => {
  const what = pick(["can", "fail", "fail", "fail", "fail", "success", "reset", "count", "size", "advance"]);
  if (what === "advance") return [what, pick([1, 500, 999, 1000, 1001, 2000, 32000, 60000, 1_800_000, 57_600_000, -5000])];
  return [what, pick(pool)];
};
await brute({}, [...many(12, () => ["fail", "a"]), ["can", "a"], ["count", "a"]]);
await brute({ max: 2, lockout: 1000 }, many(60, bruteStep(["a", "b"])));
for (let i = 0; i < 60 * scale; i++) {
  await brute(
    {
      max: pick(numbers),
      lockout: pick([undefined, 0, 1, 1000, 60000, -1, NaN]),
      forget: pick([undefined, undefined, 0, 1000, 5000, NaN]),
      cap: pick([undefined, 1, 2, 3, 10, 12, 0, 2.5, NaN]),
    },
    many(20 + int(60), bruteStep(keys.slice(0, 2 + int(keys.length - 2)))),
  );
}

// ── RBAC ───────────────────────────────────────────────────────────────────
const roles = ["superadmin", "admin", "developer", "viewer", "service"] as const;
const perms = [
  "system:full", "system:read", "system:write", "files:read", "files:write", "files:delete", "shell:execute",
  "config:read", "config:write", "users:manage", "audit:read", "agents:manage",
] as const;
for (const role of roles) {
  reset();
  await scenario("rbac", {}, [["role", role]], () => [...auth.getRolePermissions(role)]);
}
for (let i = 0; i < 60 * scale; i++) {
  reset();
  const held = many(int(4), () => pick(perms));
  const wanted = many(int(4), () => pick(perms));
  const user = { permissions: held } as any;
  await scenario("rbac", {}, [["has", held, pick(perms)], ["any", held, wanted], ["all", held, wanted]], ([what, , w]) => {
    if (what === "has") return auth.hasPermission(user, w);
    if (what === "any") return auth.hasAnyPermission(user, w);
    return auth.hasAllPermissions(user, w);
  });
}

// ── Passwords ──────────────────────────────────────────────────────────────
const passwords = ["", "correct-password", "pässwörd 🔑", "a\ud800b", "x".repeat(200), "with:colon", "\u0000"];
{
  reset();
  const hasher = new auth.PasswordHasher();
  const real = await hasher.hash("correct-password");
  const [, salt, derived] = real.split(":") as [string, string, string];
  const stored = [
    real, "", ":", "scrypt", "scrypt:", "scrypt::", `scrypt:${salt}:`, `scrypt::${derived}`, `bcrypt:${salt}:${derived}`,
    `scrypt:${salt}:${derived}:extra`, `scrypt:${salt.toUpperCase()}:${derived.toUpperCase()}`, `scrypt:${salt}:${derived}0`,
    `scrypt:${salt}:${derived}zz`, `scrypt:${salt}zz:${derived}`, `scrypt:${salt}:${derived.slice(2)}`,
    `scrypt:${salt}:ab`, `scrypt:zz:${derived}`, `scrypt:${salt}:zz`, `scrypt:${salt}:${"00".repeat(64)}`,
    `scrypt:${salt}:${derived.slice(0, 126)}g0`, `scrypt:İİ:${derived}`, `scrypt:${salt}:İ${derived.slice(1)}`,
    `scrypt:${salt}:０${derived.slice(1)}`,
  ];
  reset();
  const fresh = new auth.PasswordHasher();
  await scenario(
    "password",
    {},
    [
      ...passwords.map((p) => ["hash", p]),
      ...stored.map((s) => ["verify", "correct-password", s]),
      ...many(6 * scale, () => ["verify", pick(passwords), pick(stored)]),
    ],
    ([what, password, hash]) => (what === "hash" ? fresh.hash(password) : fresh.verify(password, hash)),
  );
}

// ── JWT ────────────────────────────────────────────────────────────────────
const secret = "invented-secret-of-the-recorded-cases";
const b64 = (s: string | Buffer) => Buffer.from(s as any).toString("base64url");
const sign = (header: string, payload: string, key = secret) =>
  `${header}.${payload}.${crypto.createHmac("sha256", key).update(`${header}.${payload}`).digest("base64url")}`;
const texts = ["user-1", "alice", "ünï 🔑", "a\"b\\c", "", "\u2028"];
const userOf = () => ({
  id: pick(texts),
  username: pick(texts),
  email: "u@invented.test",
  role: pick(roles),
  permissions: many(int(3), () => pick(perms)),
});
const claims = () => {
  const out: any = {};
  const maybe = (key: string, values: unknown[]) => {
    if (rand() < 0.85) out[key] = pick(values);
  };
  const near = T0 / 1000;
  maybe("sub", ["user-1", 1, null]);
  maybe("exp", [near + 900, near + 900, near + 900, near - 1, near, near + 1, String(near + 900), "x", null, true, [near + 900], [], [1, 2], {}, { toString: 1 }, { valueOf: 1 }]);
  maybe("iss", ["strada-brain", "strada-brain", "strada-brain", "other", 1, null]);
  maybe("aud", ["strada-brain-api", "strada-brain-api", "strada-brain-api#mfa-pending", "other", ["strada-brain-api"]]);
  maybe("jti", ["revoked-1", "j", 7, null, true, {}, []]);
  return out;
};
const mangle = (token: string): string => {
  const [h, p, s] = token.split(".") as [string, string, string];
  const last = s.at(-1)!;
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
  const near = alphabet[alphabet.indexOf(last) ^ 1]!;
  return pick([
    `${h}.${p}.${s.slice(0, -1)}${near}`,
    `${h}.${p}.${s}=`,
    `${h}.${p}.${s}==junk`,
    `${h}.${p}.${s.replaceAll("-", "+").replaceAll("_", "/")}`,
    `${h}.${p}.${s.slice(0, 10)} \n!${s.slice(10)}`,
    `${h}.${p}.${s.slice(0, 10)}İ${s.slice(10)}`,
    `${h}.${p}.${s.slice(0, 10)}ŁŁ${s.slice(10)}`,
    `${h}.${p}.${s.slice(0, 10)}=${s.slice(10)}`,
    `${h}.${p}.${s}A`,
    `${h}.${p}.${s}AA`,
    `${h}.${p}.${s.slice(0, -2)}`,
    `${h}.${p}.`,
    `${h}..${s}`,
    `.${p}.${s}`,
    `${h}.${p}`,
    `${h}.${p}.${s}.x`,
    `${h}.${p}x.${s}`,
    `${h}.${p}.!!!!`,
    "",
  ]);
};
const jwt = async (config: any, steps: any[]) => {
  reset();
  const manager = new auth.JwtManager(config);
  await scenario("jwt", { config }, steps, ([what, a, b]) => {
    if (what === "gen") return manager.generateToken(a, b ?? undefined);
    if (what === "verify") return present(manager.verifyToken(a, b ?? undefined));
    if (what === "revoke") return manager.revokeToken(a, b ?? undefined) ?? null;
    if (what === "cleanup") return manager.cleanupRevokedTokens() ?? null;
    return manager.generateRefreshToken();
  });
};
/** A token the original makes, to feed back to it. */
const madeBy = (config: any, user: any, purpose: string) => {
  reset();
  return new auth.JwtManager(config).generateToken(user, purpose as any);
};
for (let i = 0; i < 40 * scale; i++) {
  const config = present({
    jwtSecret: pick([secret, secret, secret, "k", ""]),
    jwtExpiresIn: pick([undefined, undefined, -1, 0, 60, 301, 1e21, 1.5, NaN]),
    issuer: pick([undefined, undefined, "other"]),
    audience: pick([undefined, undefined, "aud-2"]),
  });
  const user = userOf();
  const purpose = pick(["access", "mfa"]);
  const token = config.jwtSecret ? madeBy(config, user, purpose) : "a.b.c";
  await jwt(config, [
    ["gen", user, pick([null, "access", "mfa"])],
    ["verify", token, purpose],
    ["verify", token, pick([null, "access", "mfa"])],
    ...many(6, () => ["verify", mangle(token), purpose]),
    ["refresh"],
    ["advance", pick([1000, 59_000, 61_000, 301_000, 901_000])],
    ["verify", token, purpose],
  ]);
}
const header = b64('{"alg":"HS256","typ":"JWT"}');
for (let i = 0; i < 40 * scale; i++) {
  const payloads = many(8, () => b64(JSON.stringify(claims())));
  await jwt({ jwtSecret: secret }, [
    ["revoke", "revoked-1", null],
    ...payloads.map((p) => ["verify", sign(header, p), pick([null, null, "mfa"])]),
    ["advance", 901_000],
    ["cleanup"],
    ["verify", sign(header, payloads[0]!), null],
  ]);
}
await jwt({ jwtSecret: secret }, [
  ...["null", "1", "\"s\"", "[]", "{", "", "\ufeff{}", "{\"exp\":1e999,\"iss\":\"strada-brain\",\"aud\":\"strada-brain-api\"}"].map(
    (p) => ["verify", sign(header, b64(p)), null],
  ),
  ["verify", sign(header, b64(Buffer.from([0xff, 0xfe, 0x7b, 0x7d]))), null],
  ["verify", sign("not base64 !", b64("{}")), null],
  ["verify", sign(header, b64("{}"), "another"), null],
]);
{
  const user = userOf();
  const token = madeBy({ jwtSecret: secret }, user, "access");
  const jti = JSON.parse(Buffer.from(token.split(".")[1]!, "base64url").toString()).jti;
  await jwt({ jwtSecret: secret }, [
    ["revoke", jti, null], ["verify", token, null], ["cleanup"], ["verify", token, null],
    ["revoke", jti, T0 + 10], ["cleanup"], ["verify", token, null], ["revoke", jti, 0], ["advance", 20], ["cleanup"], ["verify", token, null],
  ]);
}

// ── MFA ────────────────────────────────────────────────────────────────────
const code = (secretText: string, at: number): string => {
  const normalized = secretText.replace(/[\s=-]/g, "").toUpperCase();
  let bits = 0;
  let value = 0;
  const bytes: number[] = [];
  for (const char of normalized) {
    value = (value << 5) | Math.max(0, "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(char));
    bits += 5;
    if (bits >= 8) {
      bytes.push((value >>> (bits - 8)) & 0xff);
      bits -= 8;
    }
  }
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(Math.max(0, Math.floor(at / 30000))));
  const digest = crypto.createHmac("sha1", Buffer.from(bytes)).update(counter).digest();
  const offset = digest[digest.length - 1]! & 0x0f;
  return String((digest.readUInt32BE(offset) & 0x7fffffff) % 1_000_000).padStart(6, "0");
};
const secrets = [
  "JBSWY3DPEHPK3PXP", "jbswy3dpehpk3pxp", "JBSW Y3DP-EHPK=3PXP", "\u00a0JBSWY3DP\u2028", "A", "AA", "MZXW6YTBOI", "", " = - ",
  "0189", "JBSWY3DP!", "ſſſſ", "ıııı", "ﬁﬁ", "Kkkk", "7".repeat(120),
];
const codeFor = (s: string): string => {
  const right = code(s, base + pick([-60000, -30000, 0, 0, 0, 30000, 60000]));
  return pick([right, right, right, ` ${right}\n`, `\ufeff${right}`, "000000", "12345", "1234567", "abcdef", "１２３４５６", ""]);
};
const mfa = async (steps: (manager: any) => any[]) => {
  reset();
  const manager = new auth.MfaManager();
  const list = steps(manager);
  reset();
  const fresh = new auth.MfaManager();
  await scenario("mfa", {}, list, ([what, a, b, c]) => {
    if (what === "secret") return fresh.generateSecret();
    if (what === "backup") return fresh.generateBackupCodes(a);
    if (what === "totp") return fresh.verifyTotp(a, b);
    return present(fresh.verifyMfa(a, b, c));
  });
};
await mfa(() => [["secret"], ["secret"], ...secrets.flatMap((s) => [["totp", s, code(s, T0)], ["totp", s, "000000"]])]);
for (let i = 0; i < 30 * scale; i++) {
  await mfa(() => {
    base = T0;
    const backups = (() => {
      const m = new auth.MfaManager();
      return m.generateBackupCodes("u1");
    })();
    const list: any[] = [["backup", "u1"]];
    for (let j = 0; j < 25; j++) {
      const what = pick(["mfa", "mfa", "mfa", "mfa", "totp", "advance"]);
      const s = pick(secrets);
      if (what === "advance") {
        const by = pick([1, 30000, 299_999, 300_000, 300_001]);
        base += by;
        list.push([what, by]);
      } else if (what === "totp") list.push([what, s, codeFor(s)]);
      else list.push([what, pick(["u1", "u1", "u2"]), s, rand() < 0.2 ? pick(backups) : codeFor(s)]);
    }
    return list;
  });
}
// Clocks the counter cannot hold.
for (const at of [0, 29_000, -1, -30_000, -1e16, NaN, Infinity, -Infinity, 4_294_967_296 * 30_000 + 60_000, -4_294_967_297 * 30_000, 1e300]) {
  reset();
  const fresh = new auth.MfaManager();
  await scenario("mfa", {}, [["clock", at], ["totp", "JBSWY3DP", "000000"], ["totp", "!", "000000"], ["mfa", "u", "JBSWY3DP", "000000"]], ([what, a, b, c]) =>
    what === "totp" ? fresh.verifyTotp(a, b) : present(fresh.verifyMfa(a, b, c)),
  );
}

// ── Sessions ───────────────────────────────────────────────────────────────
const sessionOut = (s: any) => (s === undefined ? undefined : { ...s });
for (let i = 0; i < 40 * scale; i++) {
  const config = present({
    sessionTimeout: pick([undefined, 1000, 5000, 0, -1, NaN]),
    jwtRefreshExpiresIn: pick([undefined, 2, NaN]),
  });
  reset();
  const manager = new auth.SessionManager(config);
  const ids: string[] = [];
  const steps: any[] = [];
  const results: any[] = [];
  for (let j = 0; j < 30; j++) {
    const what = pick(["create", "create", "get", "validate", "validate", "invalidate", "invalidateUser", "cleanup", "userSessions", "advance", "kill"]);
    const id = ids.length && rand() < 0.85 ? pick(ids) : "no-such-session";
    const uid = pick(["user-1", "user-2", "nobody"]);
    let step: any[];
    let run: () => unknown;
    if (what === "create") {
      const user = { id: pick(["user-1", "user-2"]) } as any;
      step = [what, user.id, `t${j}`, `r${j}`, pick(["127.0.0.1", "::1"]), pick(["Agent", ""])];
      run = () => {
        const s = manager.createSession(user, step[2], step[3], step[4], step[5]);
        ids.push(s.id);
        return sessionOut(s);
      };
    } else if (what === "advance") {
      const by = pick([1, 500, 999, 1000, 1001, 5001, 1_800_001]);
      base += by;
      steps.push([what, by]);
      results.push(null);
      continue;
    } else if (what === "get") {
      step = [what, id];
      run = () => sessionOut(manager.getSession(id));
    } else if (what === "kill") {
      // A caller writes on the session it holds.
      step = [what, id];
      run = () => {
        const s = manager.getSession(id);
        if (s) s.isValid = false;
        return null;
      };
    } else if (what === "validate") {
      step = [what, id];
      run = () => {
        const v = manager.validateSession(id);
        return present({ valid: v.valid, session: sessionOut(v.session), error: v.error });
      };
    } else if (what === "invalidate") {
      step = [what, id];
      run = () => manager.invalidateSession(id) ?? null;
    } else if (what === "invalidateUser") {
      step = [what, uid];
      run = () => manager.invalidateUserSessions(uid);
    } else if (what === "cleanup") {
      step = [what];
      run = () => manager.cleanupExpiredSessions();
    } else {
      step = [what, uid];
      run = () => manager.getUserSessions(uid).map(sessionOut);
    }
    steps.push(step);
    results.push(done(run));
  }
  record.case(`session ${serial++}`, "session", { config, steps }, () => results);
}

// ── The manager ────────────────────────────────────────────────────────────
const userOut = (u: any) =>
  u === undefined
    ? undefined
    : present({
        id: u.id, username: u.username, email: u.email, role: u.role,
        permissions: u.permissions === undefined ? undefined : [...u.permissions],
        mfaEnabled: u.mfaEnabled, mfaSecret: u.mfaSecret, passwordHash: u.passwordHash,
        failedLoginAttempts: u.failedLoginAttempts, lockedUntil: u.lockedUntil, lastLoginAt: u.lastLoginAt, createdAt: u.createdAt,
      });
const resultOut = (r: any) =>
  present({
    success: r.success, user: userOut(r.user), session: sessionOut(r.session), tokens: r.tokens,
    requiresMfa: r.requiresMfa, mfaToken: r.mfaToken, error: r.error, retryAfter: r.retryAfter,
  });

/** What the steps made, for the steps that follow to use. */
interface Made {
  users: any[];
  sessions: any[];
  mfaTokens: string[];
}
const runManager = (manager: any, made: Made) => async (step: any[]): Promise<unknown> => {
  const [what, a, b, c, d, e] = step;
  const note = (r: any) => {
    if (r.session) made.sessions.push(r.session);
    if (r.mfaToken) made.mfaTokens.push(r.mfaToken);
    return resultOut(r);
  };
  const registered = (r: any) => {
    if (r.user) made.users.push(r.user);
    return present({ success: r.success, user: userOut(r.user), error: r.error });
  };
  switch (what) {
    case "register":
      return registered(await manager.registerUser(a, b, c, d ?? undefined, e === null ? undefined : { allowPrivilegedRoleAssignment: e }));
    case "registerBoth": {
      const both = await Promise.all([a, b].map((r: any[]) => manager.registerUser(r[0], r[1], r[2])));
      return both.map(registered);
    }
    case "login":
      return note(await manager.authenticate(a, b, c, d));
    case "loginBoth": {
      const both = await Promise.all([a, b].map((r: any[]) => manager.authenticate(r[0], r[1], r[2], r[3])));
      return both.map(note);
    }
    case "mfaLogin":
      return note(manager.verifyMfaAndAuthenticate(a, b, c, d));
    case "refresh":
      return note(manager.refreshToken(a, b));
    case "logout":
      return manager.logout(a);
    case "logoutAll":
      return manager.logoutAll(a);
    case "enableMfa":
      return present(manager.enableMfa(a));
    case "can":
      return manager.hasPermission(manager.getUser(a) ?? { permissions: [] }, b);
    case "getUser":
      return userOut(manager.getUser(a)) ?? null;
    case "all":
      return manager.getAllUsers().map(userOut);
    case "cleanup":
      return manager.cleanup();
    case "set": {
      const user = manager.getUser(a);
      if (user) user[b] = c;
      return null;
    }
    case "grant": {
      manager.getUser(a)?.permissions.push(b);
      const list = [...auth.getRolePermissions(c)];
      auth.getRolePermissions(c).length = step[4];
      return list;
    }
    default:
      throw new Error(`unknown step ${what}`);
  }
};

/** Builds a case one step at a time, so that a step can name what an earlier one made. */
async function managerCase(config: any, script: (go: (...step: any[]) => Promise<any>, made: Made) => Promise<void>) {
  reset();
  const manager = new auth.HardenedAuthManager(config);
  const made: Made = { users: [], sessions: [], mfaTokens: [] };
  const run = runManager(manager, made);
  const steps: any[] = [];
  const results: any[] = [];
  const go = async (...step: any[]) => {
    steps.push(step);
    if (step[0] === "advance") {
      base += step[1];
      results.push(null);
      return null;
    }
    const out = await doneAsync(() => run(step));
    results.push(out);
    return out;
  };
  await script(go, made);
  record.case(`manager ${serial++}`, "manager", { config, steps }, () => results);
}

const baseConfig = { jwtSecret: secret, passwordMinLength: 8, maxLoginAttempts: 3, lockoutDuration: 60_000 };
await managerCase(baseConfig, async (go, made) => {
  await go("register", "alice", "alice@invented.test", "correct-password", "developer", true);
  await go("register", "alice", "x@invented.test", "correct-password", null, null);
  await go("register", "x", "alice@invented.test", "correct-password", null, null);
  await go("register", "bob", "bob@invented.test", "short", "viewer", null);
  await go("register", "bob", "bob@invented.test", "🔑🔑🔑🔑", "admin", false);
  await go("register", "bob", "bob@invented.test", "12345678", "superadmin", null);
  await go("registerBoth", ["twin", "t@invented.test", "correct-password"], ["twin", "t@invented.test", "correct-password"]);
  await go("all");
  const id = made.users[0].id;
  await go("login", "alice", "correct-password", "127.0.0.1", "Agent");
  await go("loginBoth", ["alice", "wrong-password", "1.1.1.1", "A"], ["alice", "correct-password", "1.1.1.1", "B"]);
  const session = made.sessions[0];
  await go("refresh", "nope", session.id);
  await go("refresh", session.refreshToken, "nope");
  await go("refresh", session.refreshToken, session.id);
  await go("advance", 1_800_001);
  await go("refresh", session.refreshToken, session.id);
  await go("enableMfa", id);
  await go("enableMfa", "nobody");
  await go("login", "alice", "correct-password", "127.0.0.1", "Agent");
  const token = made.mfaTokens.at(-1)!;
  const s = made.users[0].mfaSecret;
  await go("mfaLogin", token, "000000", "ip", "ua");
  await go("mfaLogin", "a.b.c", "000000", "ip", "ua");
  await go("mfaLogin", token, code(s, base), "ip", "ua");
  await go("mfaLogin", token, code(s, base), "ip", "ua");
  await go("can", id, "files:read");
  await go("can", id, "users:manage");
  await go("can", "nobody", "files:read");
  await go("logout", made.sessions.at(-1).id);
  await go("logout", "nope");
  await go("logoutAll", id);
  await go("logoutAll", "nobody");
  await go("cleanup");
  await go("getUser", "nobody");
  await go("grant", id, "system:full", "developer", 6);
  await go("getUser", id);
  await go("set", id, "passwordHash", "scrypt:ab:cd");
  await go("login", "alice", "correct-password", "2.2.2.2", "Agent");
  await go("set", id, "passwordHash", "");
  await go("login", "alice", "correct-password", "2.2.2.2", "Agent");
});
await managerCase(baseConfig, async (go) => {
  await go("register", "carol", "carol@invented.test", "correct-password", null, null);
  for (let i = 0; i < 4; i++) await go("login", "carol", "wrong-password", "3.3.3.3", "A");
  await go("login", "carol", "correct-password", "3.3.3.3", "A");
  await go("login", "carol", "correct-password", "4.4.4.4", "A");
  await go("advance", 60_001);
  await go("login", "carol", "wrong-password", "4.4.4.4", "A");
  await go("login", "carol", "correct-password", "3.3.3.3", "A");
  await go("advance", 120_001);
  await go("login", "carol", "correct-password", "3.3.3.3", "A");
  for (let i = 0; i < 4; i++) await go("login", "nobody", "x", "3.3.3.3", "A");
});
for (const extra of [
  { requireMfa: true },
  { jwtSecret: "" },
  { maxLoginAttempts: 0, lockoutDuration: 0 },
  { passwordMinLength: NaN, jwtExpiresIn: -5 },
  { passwordMinLength: 1e21, jwtRefreshExpiresIn: -1 },
]) {
  await managerCase({ ...baseConfig, ...extra }, async (go, made) => {
    await go("register", "dan", "dan@invented.test", "correct-password", "service", true);
    await go("login", "dan", "correct-password", "5.5.5.5", "A");
    if (made.users[0]) await go("enableMfa", made.users[0].id);
    await go("login", "dan", "correct-password", "5.5.5.5", "A");
    if (made.users[0] && made.mfaTokens.length) await go("mfaLogin", made.mfaTokens[0], code(made.users[0].mfaSecret, base), "ip", "ua");
    if (made.sessions.length) await go("refresh", made.sessions[0].refreshToken, made.sessions[0].id);
    await go("login", "dan", "wrong-password", "5.5.5.5", "A");
    await go("login", "dan", "correct-password", "5.5.5.5", "A");
  });
}
for (let i = 0; i < 3 * scale; i++) {
  await managerCase({ ...baseConfig, maxLoginAttempts: 1 + int(3) }, async (go, made) => {
    await go("register", "u0", "u0@invented.test", "correct-password", null, null);
    for (let j = 0; j < 14; j++) {
      const what = pick(["login", "login", "login", "mfaLogin", "refresh", "logout", "enableMfa", "advance", "cleanup"]);
      if (what === "login") await go(what, pick(["u0", "u0", "no"]), pick(["correct-password", "correct-password", "bad"]), pick(["1.1.1.1", "2.2.2.2"]), "A");
      else if (what === "advance") await go(what, pick([1000, 60_001, 300_001, 1_800_001, 700_000_000]));
      else if (what === "cleanup") await go(what);
      else if (what === "enableMfa") await go(what, made.users[0].id);
      else if (what === "mfaLogin" && made.mfaTokens.length) {
        await go(what, pick(made.mfaTokens), rand() < 0.6 ? code(made.users[0].mfaSecret, base) : "111111", "ip", "ua");
      } else if (what === "refresh" && made.sessions.length) {
        const s = pick(made.sessions);
        await go(what, s.refreshToken, s.id);
      } else if (what === "logout" && made.sessions.length) await go(what, pick(made.sessions).id);
    }
  });
}

// ── The singleton ──────────────────────────────────────────────────────────
{
  reset();
  const seen: any[] = [];
  await scenario(
    "singleton",
    {},
    [
      ["get"], ["configure", { jwtSecret: "" }], ["get"], ["configure", { jwtSecret: secret, passwordMinLength: 10 }], ["get"], ["get"],
      ["proxy"], ["register", "short-pw"], ["configure", { jwtSecret: secret, passwordMinLength: 14, requireMfa: true }], ["get"],
      ["register", "short-pw"], ["jwt", {}], ["jwt", { jwtSecret: "own" }], ["reset"], ["get"], ["jwt", {}],
    ],
    async ([what, a]) => {
      if (what === "configure") return auth.configureAuthManager(a) ?? null;
      if (what === "reset") return auth.resetAuthManagerForTests() ?? null;
      if (what === "jwt") return new auth.JwtManager(a).generateToken({ id: "i", username: "n", role: "viewer", permissions: [] } as any);
      if (what === "register") {
        const r = await auth.getAuthManager().registerUser("s", "s@invented.test", a);
        return present({ success: r.success, error: r.error });
      }
      const manager = auth.getAuthManager();
      if (!seen.includes(manager)) seen.push(manager);
      if (what === "proxy") return auth.authManager.getAllUsers.call(auth.authManager).length;
      return seen.indexOf(manager);
    },
  );
}

// ── Tokens and pins ────────────────────────────────────────────────────────
const words = ["", "a", "abc", "token-1", "token-2", "tökén", "🔑", "a\ud800", "a\udc00", "a\ufffd", "x".repeat(100), "a b", "\u0000"];
for (let i = 0; i < 40 * scale; i++) {
  reset();
  const a = pick(words);
  const b = rand() < 0.4 ? a : pick(words);
  const bytes = Buffer.from(many(int(90), () => int(256)));
  await scenario(
    "tokens",
    {},
    [["hash", a], ["compare", a, b], ["generate", pick([null, 0, 1, 2, 3, 4, 16, 33])], ["fingerprint", bytes.toString("hex")], ["pin", bytes.toString("hex")]],
    ([what, x, y]) => {
      if (what === "hash") return comm.hashToken(x);
      if (what === "compare") return comm.compareTokens(x, y);
      if (what === "generate") return comm.generateSecureToken(x ?? undefined);
      if (what === "fingerprint") return comm.extractPublicKeyFingerprint(Buffer.from(x, "hex"));
      return comm.generateCertificatePin(Buffer.from(x, "hex"));
    },
  );
}
reset();
await scenario(
  "tokens",
  {},
  [-1, -0.5, 1.5, NaN, Infinity, -Infinity, 2147483648, 4294967296, 4294967297, -4294967297, 1e21, 2 ** 53].map((n) => ["generate", n]),
  ([, n]) => comm.generateSecureToken(n),
);

// ── TLS ────────────────────────────────────────────────────────────────────
const dir = fs.mkdtempSync(path.join(tmpdir(), "sec3-"));
fs.writeFileSync(path.join(dir, "cert.pem"), "invented certificate bytes\n");
fs.writeFileSync(path.join(dir, "key.pem"), Buffer.from([0, 1, 2, 255]));
fs.writeFileSync(path.join(dir, "ca.pem"), "invented ca\n");
fs.writeFileSync(path.join(dir, "empty"), "");
fs.mkdirSync(path.join(dir, "folder"));
const mask = (v: any): any => JSON.parse(maskDir(JSON.stringify(v), dir, "$D"));
const files = [undefined, "", "cert.pem", "key.pem", "ca.pem", "empty", "missing", "folder", "cert.pem/below"];
const at = (name: string | undefined) => (name ? path.join(dir, name) : name);
const suites = ["", "TLS_AES_256_GCM_SHA384", "ECDHE-RSA-AES256-GCM-SHA384", "ECDHE-RSA-CHACHA20-POLY1305", "ecdhe-rsa-chacha20-poly1305",
  "ECDHE-ECDSA-CHACHA20-POLY1305", "AES-CCM", "TLS_AES_128_CCM", "rc4-x", "my-low-suite", "tlsv1-like", "İCM", "PLAIN", "Des"];
const certBytes = ["", "00", "0123456789abcdef", Buffer.from("invented certificate").toString("hex")];
const hosts = ["a.test", "b.test", ""];
const tlsConfig = () => {
  const boolean = () => pick([undefined, true, false]);
  return present({
    certPath: pick(files), keyPath: pick(files), caPath: pick(files),
    certChainPath: pick([undefined, "chain"]),
    minVersion: pick([undefined, "TLSv1.2", "TLSv1.3"]), maxVersion: pick([undefined, undefined, "TLSv1.2", "TLSv1.3"]),
    cipherSuites: pick([undefined, undefined, [], ["AES-CCM", "rc4-x"], ["ECDHE-RSA-CHACHA20-POLY1305"]]),
    requestCert: boolean(), rejectUnauthorized: boolean(), hstsEnabled: boolean(),
    hstsMaxAge: pick([undefined, 0, 60, -1, 1.5, 1e21, NaN, Infinity]),
    hstsIncludeSubdomains: boolean(), hstsPreload: boolean(),
  });
};
for (let i = 0; i < 50 * scale; i++) {
  const config: any = i === 0 ? {} : i === 1 ? { certPath: "cert.pem", keyPath: "key.pem", caPath: "ca.pem", requestCert: true } : tlsConfig();
  reset();
  const real = { ...config };
  for (const k of ["certPath", "keyPath", "caPath"]) if (k in real) real[k] = at(real[k]);
  const manager = new comm.TlsSecurityManager(real);
  const steps: any[] = [["options"], ["hsts"], ["headers"],
    ...["TLSv1.2", "TLSv1.3", "TLSv1.1", "TLSv1", "toString", "__proto__", ""].map((v) => ["version", v]),
    ...suites.map((c) => ["cipher", c])];
  for (let j = 0; j < 8; j++) {
    const host = pick(hosts);
    const bytes = pick(certBytes);
    const fingerprint = pick([crypto.createHash("sha256").update(Buffer.from(bytes, "hex")).digest("hex"), "00ff"]);
    steps.push(
      pick([
        ["pin", { hostname: host, fingerprint, expiresAt: pick([T0 - 1, T0 + 1_000_000_000, T0 + 3, NaN]) }],
        ["unpin", host],
        ["verify", host, bytes],
        ["verify", host, bytes],
      ]),
    );
  }
  const results: any[] = [];
  for (const [what, a, b] of steps) {
    results.push(
      mask(
        done(() => {
          if (what === "options") {
            const o: any = manager.getHttpsOptions();
            for (const k of ["cert", "key", "ca"]) if (o[k]) o[k] = o[k].toString("hex");
            return o;
          }
          if (what === "hsts") return manager.getHstsHeader();
          if (what === "headers") return Object.entries(manager.getSecurityHeaders());
          if (what === "version") return manager.isTlsVersionAcceptable(a);
          if (what === "cipher") return manager.isCipherSecure(a);
          if (what === "pin") return manager.pinCertificate({ ...a, expiresAt: new Date(a.expiresAt) }) ?? null;
          if (what === "unpin") return manager.unpinCertificate(a);
          const r: any = manager.verifyCertificate(a, Buffer.from(b, "hex"));
          if (r.certificate) {
            r.certificate = { ...r.certificate, validFrom: r.certificate.validFrom.getTime(), validTo: r.certificate.validTo.getTime() };
          }
          return r;
        }),
      ),
    );
  }
  record.case(`tls ${serial++}`, "tls", { config, steps: encodeNaN(steps) }, () => results);
}
function encodeNaN(v: any): any {
  if (typeof v === "number" && Number.isNaN(v)) return { $js: "NaN" };
  if (Array.isArray(v)) return v.map(encodeNaN);
  if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, encodeNaN(x)]));
  return v;
}
fs.rmSync(dir, { recursive: true, force: true });

// ── WebSocket ──────────────────────────────────────────────────────────────
const headerValues = [undefined, "", " ", "Bearer good", "bearer   good  ", "BEARER\tgood", "Bearer good\n", "Bearer a\nb", "Bearer ",
  "Bearergood", "good", "  good\u00a0", "Bearer bad", "Basic good", "Bearer \u2028x", ["Bearer good", "bad"], [], [""], ["good"]];
const requestOf = () => {
  const headers: any = {};
  const name = pick(["authorization", "Authorization", "AUTHORIZATION", "x-other"]);
  const value = pick(headerValues);
  if (value !== undefined) headers[name] = value;
  if (rand() < 0.2) headers.Authorization = pick(["Bearer good", "Bearer second"]);
  return present({ secure: rand() < 0.85, origin: pick([undefined, "", "https://a.test", "https://b.test"]), headers });
};
for (let i = 0; i < 60 * scale; i++) {
  const boolean = () => pick([undefined, undefined, true, false]);
  const config: any = present({
    requireSecure: boolean(), allowedOrigins: pick([undefined, undefined, [], ["https://a.test"], [""]]),
    maxMessageSize: pick([undefined, 4, 0, NaN]), rateLimitPerMinute: pick([undefined, 0, 1, 3, 2.5]),
    connectionTimeout: pick([undefined, 1000, 0, NaN]), pingInterval: pick([undefined, 100, 0]),
    requireAuth: boolean(), authToken: pick([undefined, "good", "good", ""]),
    validator: pick([undefined, undefined, "good", "secure", "throws"]),
  });
  reset();
  const { validator, ...rest } = config;
  if (validator) {
    rest.authTokenValidator = (token: string, request: any) => {
      getLogger().debug("validator", { sent: token, secure: request.secure });
      if (validator === "throws") throw new Error("validator failed");
      return validator === "secure" ? request.secure : token === "good";
    };
  }
  const manager = new comm.SecureWebSocketManager(rest);
  const ids: string[] = [];
  const steps: any[] = [];
  const results: any[] = [];
  for (let j = 0; j < 30; j++) {
    const what = pick(["connect", "connect", "connect", "message", "message", "message", "message", "health", "close", "stats", "cleanup", "advance"]);
    const id = ids.length && rand() < 0.9 ? pick(ids) : "no-such-connection";
    if (what === "advance") {
      const by = pick([1, 99, 101, 999, 1001, 2001, 30001, 60001]);
      base += by;
      steps.push([what, by]);
      results.push(null);
      continue;
    }
    let step: any[];
    let run: () => unknown;
    if (what === "connect") {
      const request: any = requestOf();
      const token = pick([null, null, null, "good", "bad", ""]);
      step = [what, request, token];
      run = () => {
        const r = manager.validateConnection(request, token ?? undefined);
        if (r.connectionId) ids.push(r.connectionId);
        return present(r);
      };
    } else if (what === "message") {
      const text = pick(["", "abcd", "abcde", "éé", "ééé", "🔑", "🔑a", "a\ud800", "x".repeat(50)]);
      const kind = pick(["text", "bytes", "huge"]);
      step = [what, id, kind, text];
      run = () => present(manager.validateMessage(id, kind === "text" ? text : kind === "bytes" ? Buffer.from(text) : Buffer.alloc(10 * 1024 * 1024 + 1)));
    } else if (what === "health") {
      step = [what, id];
      run = () => present(manager.checkConnectionHealth(id));
    } else if (what === "close") {
      step = [what, id];
      run = () => manager.closeConnection(id) ?? null;
    } else if (what === "stats") {
      step = [what];
      run = () => manager.getStats();
    } else {
      step = [what];
      run = () => manager.cleanup();
    }
    steps.push(step);
    results.push(done(run));
  }
  record.case(`ws ${serial++}`, "ws", { config, steps }, () => results);
}

// ── The module's own managers and lists ────────────────────────────────────
reset();
await scenario("exports", {}, [["lists"], ["tls"], ["ws"]], ([what]) => {
  if (what === "lists") return [comm.TLS13_CIPHERS, comm.TLS12_CIPHERS, comm.FORBIDDEN_CIPHERS];
  if (what === "tls") return [comm.tlsSecurity.getHstsHeader(), comm.tlsSecurity.isCipherSecure("ECDHE-RSA-CHACHA20-POLY1305")];
  return present(comm.wsSecurity.validateConnection({ secure: true, headers: {} }));
});

// ── Certificate chains ─────────────────────────────────────────────────────
const certs: Record<string, string> = JSON.parse(
  readFixtureText(new URL("./certs.json", import.meta.url)),
);
const names = Object.keys(certs);
const der = (name: string) => new crypto.X509Certificate(certs[name]!).raw;
const pem = (name: string) => Buffer.from(certs[name]!);
/** Every place `from` is, replaced by `to` of the same length. */
const patch = (bytes: Buffer, from: string, to: string): Buffer => Buffer.from(bytes.toString("hex").split(from).join(to), "hex");
const forms: Array<[string, (name: string) => Buffer]> = [
  ["pem", pem],
  ["der", der],
  ["pem with text before", (n) => Buffer.from(`Subject: invented\n\n${certs[n]}`)],
  ["pem with text after", (n) => Buffer.from(`${certs[n]}trailing`)],
  ["two in one", (n) => Buffer.from(`${certs[n]}${certs.rsa_root}`)],
  ["der with a tail", (n) => Buffer.concat([der(n), Buffer.from("tail")])],
  ["x509 label", (n) => Buffer.from(certs[n]!.replaceAll("CERTIFICATE", "X509 CERTIFICATE"))],
  ["crlf", (n) => Buffer.from(certs[n]!.replaceAll("\n", "\r\n"))],
];
const chain = async (list: Buffer[], cas: Buffer[]) => {
  reset();
  await scenario(
    "chain",
    {},
    [["validate", list.map((b) => b.toString("base64")), cas.map((b) => b.toString("base64"))]],
    () => present(comm.validateCertificateChain(list, cas)),
  );
};
const byName = (list: string[], cas: string[]) => chain(list.map(pem), cas.map(pem));
await byName([], []);
await byName([], ["rsa_root"]);
await byName(["rsa_root"], []);
for (const n of names) {
  await byName([n], [n]);
  await byName([n], ["rsa_root"]);
}
for (const t of ["rsa", "p256", "p521", "ed", "pss", "rsa1024", "noaki", "case", "nonca", "nosign", "kuonly", "v1"]) {
  await byName([`${t}_leaf`, `${t}_root`], [`${t}_root`]);
}
await byName(["rsa_leaf2", "rsa_inter", "rsa_root"], ["rsa_root"]);
await byName(["rsa_leaf2", "rsa_inter"], ["rsa_inter"]);
await byName(["rsa_leaf2", "rsa_root"], ["rsa_root"]);
await byName(["rsa_leaf", "rsa_leaf"], ["rsa_root"]);
await byName(["rsa_leaf", "twin_root"], ["twin_root"]);
await byName(["noaki_leaf", "noaki_twin"], ["noaki_twin"]);
await byName(["case_leaf", "case_alias"], ["case_root"]);
await byName(["rsa_leaf", "trusted_root"], ["rsa_root"]);
await byName(["rsa_leaf", "rsa_root"], ["p256_root", "trusted_root"]);
for (const [, form] of forms) {
  await chain([form("rsa_leaf"), form("rsa_root")], [form("rsa_root")]);
  await chain([pem("rsa_leaf"), pem("rsa_root")], [form("trusted_root")]);
}
for (const bad of [Buffer.alloc(0), Buffer.from("junk"), Buffer.from("-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n"), der("rsa_root").subarray(0, 40)]) {
  await chain([bad, pem("rsa_root")], [pem("rsa_root")]);
  await chain([pem("rsa_root"), bad], [bad]);
  await chain([pem("rsa_root")], [pem("rsa_root"), bad]);
}
// Algorithms nobody knows: of the key, of the curve, of the signature.
const rsaKey = "06092a864886f70d0101010500";
const unknown = [
  patch(der("rsa_root"), rsaKey, "06092a864886f70d01016e0500"),
  patch(der("p256_root"), "06082a8648ce3d030107", "06082a8648ce3d03017f"),
  patch(der("p256_root"), "06072a8648ce3d0201", "06072a8648ce3d027f"),
  patch(der("ed_root"), "06032b6570032100", "06032b657f032100"),
  patch(der("rsa_root"), "06092a864886f70d01010b", "06092a864886f70d01017b"),
];
for (const u of unknown) {
  await chain([u], [u]);
  await chain([pem("rsa_leaf"), u], [u]);
}
for (let i = 0; i < 150 * scale; i++) {
  const [leaf, root] = pick([["rsa_leaf", "rsa_root"], ["p256_leaf", "p256_root"], ["ed_leaf", "ed_root"], ["pss_leaf", "pss_root"], ["v1_leaf", "v1_root"]]);
  const flip = (bytes: Buffer) => {
    const out = Buffer.from(bytes);
    const where = int(out.length);
    out[where] = out[where]! ^ (1 << int(8));
    return out;
  };
  const changed = int(2);
  const list = [der(leaf!), der(root!)].map((b, k) => (k === changed ? flip(b) : b));
  await chain(list, [list[1]!]);
}

record.write();
