// Stands where `scripts/source-launcher.mjs` does in an invented install and says what reached
// it. The first argument after the wrapper's own picks the scene.
const [scene, ...rest] = process.argv.slice(6);
const tty = [process.stdin, process.stdout, process.stderr].map((s) => Boolean(s.isTTY));
const say = (line) => process.stdout.write(`${line}\n`);

if (scene === "echo") {
  const chunks = [];
  for await (const chunk of process.stdin) chunks.push(chunk);
  say(
    JSON.stringify({
      pid: process.pid,
      argv: process.argv.slice(2),
      cwd: process.cwd(),
      probe: process.env.SB_PROBE ?? null,
      stdin: Buffer.concat(chunks).toString("hex"),
      tty,
    }),
  );
  process.stderr.write("on stderr\n");
  process.exitCode = Number(rest[0] ?? 0);
} else {
  // Leaves once the test says it has read what was written, or has no keyboard to say so: a
  // terminal throws away what is unread when its program goes.
  const leave = (code) => {
    process.stdin.on("data", () => process.exit(code));
    process.stdin.on("end", () => process.exit(code));
  };
  if (scene === "handles") {
    let interrupts = 0;
    process.on("SIGINT", () => {
      interrupts += 1;
      say("interrupted");
      // Long enough for a second delivery of the same key to arrive and be counted.
      setTimeout(() => {
        say(`interrupts ${interrupts}`);
        leave(42);
      }, 500);
    });
    for (const name of ["SIGTERM", "SIGHUP", "SIGQUIT"]) {
      process.on(name, () => {
        say(name);
        leave(7);
      });
    }
  }
  // Waits for the test, and not for ever: a failed test must not leave it behind.
  setTimeout(() => process.exit(99), 30_000);
  say(`ready ${process.pid} ${tty.join(",")}`);
}
