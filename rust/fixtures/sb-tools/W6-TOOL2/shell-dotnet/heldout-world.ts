/** What each of the three readings of one line answered, or threw. */
export async function judged(
  mask: (s: string) => string,
  make: () => Promise<Record<"scan" | "predicate" | "exec", () => unknown>>,
): Promise<unknown> {
  const calls = await make();
  const out: Record<string, unknown> = {};
  for (const [name, call] of Object.entries(calls)) {
    try {
      const value: any = await call();
      out[name] = walk(JSON.parse(JSON.stringify(value)), mask);
    } catch (error: any) {
      out[name] = { thrown: { name: String(error?.name), message: mask(String(error?.message)) } };
    }
  }
  return out;
}

const walk = (value: unknown, text: (s: string) => string): any => {
  if (typeof value === "string") return text(value);
  if (Array.isArray(value)) return value.map((v) => walk(v, text));
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, walk(v, text)]));
  }
  return value;
};
