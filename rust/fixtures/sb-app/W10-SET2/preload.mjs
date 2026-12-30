// Loaded into the recorded wizard: the provider calls are answered here by the key they carry,
// and each is written down. Calls to the setup server itself go through.
import { appendFileSync } from "node:fs";

const real = globalThis.fetch;
globalThis.fetch = async (input, init) => {
  const url = String(input?.url ?? input);
  if (url.startsWith("http://127.0.0.1:")) return real(input, init);
  appendFileSync(process.env.SB_REQUESTS, `${init?.method ?? "GET"} ${url}\n`);
  const sent = JSON.stringify(Object.fromEntries(new Headers(init?.headers ?? {}))) + url;
  if (sent.includes("hang")) {
    appendFileSync(process.env.SB_REQUESTS, "hanging\n");
    return new Promise(() => setInterval(() => {}, 1000));
  }
  if (sent.includes("refused")) return new Response('{"error":{"message":"bad key"}}', { status: 401 });
  return new Response('{"data":[{"id":"kimi-for-coding"}],"models":[{"name":"llama3"}]}', {
    status: 200,
    headers: { "content-type": "application/json" },
  });
};
