// Preloaded into the smoke's children: every fetch goes to the mock server on loopback
// (mock_kimi_hook.rs), which says what it does.
const originalFetch = globalThis.fetch?.bind(globalThis);
const origin = process.env.STRADA_SMOKE_MOCK_ORIGIN;
const logPath = process.env.STRADA_MOCK_LOG_PATH;

function asUrl(input) {
  if (typeof input === "string") return input;
  if (input instanceof URL) return input.toString();
  return input?.url ?? String(input);
}

if (origin) {
  globalThis.fetch = async function mockFetch(input, init) {
    const url = asUrl(input);
    const text = typeof init?.body === "string";
    const answer = await originalFetch(origin, {
      method: "POST",
      headers: {
        "x-mock-url": encodeURIComponent(url.toWellFormed()),
        "x-mock-body": text ? "string" : "none",
        ...(logPath ? { "x-mock-log": encodeURIComponent(logPath) } : {}),
      },
      ...(text ? { body: init.body } : {}),
    });
    const kind = answer.headers.get("x-mock");
    if (kind === "pass") return originalFetch(input, init);
    if (kind === "reject") {
      const { message, cause } = await answer.json();
      throw new TypeError(message, cause === undefined ? undefined : { cause: new Error(cause) });
    }
    const headers = new Headers(answer.headers);
    for (const name of ["x-mock", "connection", "content-length"]) headers.delete(name);
    return new Response(await answer.arrayBuffer(), { status: answer.status, headers });
  };
}
