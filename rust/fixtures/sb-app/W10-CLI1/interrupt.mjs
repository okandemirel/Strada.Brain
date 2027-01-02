// Preloaded on Windows into a command that is to be interrupted: `child.kill("SIGINT")` ends the
// process outright there, while a person's Ctrl+C raises the event. This raises the event.
const write = process.stderr.write.bind(process.stderr);
let seen = "";
let raised = false;
process.stderr.write = (chunk, ...rest) => {
  const done = write(chunk, ...rest);
  seen += String(chunk);
  if (!raised && seen.includes("Waiting for job")) {
    raised = true;
    setImmediate(() => process.emit("SIGINT"));
  }
  return done;
};
