// Many requests at once: the sink's log has to read the same on every run.
const ask = (i) =>
  fetch(`${process.env.SB_SINK_ORIGIN}/r${i}`, { method: "POST", body: `${i}`.repeat(i * 100) });
const answers = await Promise.all(Array.from({ length: 24 }, (_, i) => ask(i).then((r) => r.status)));
console.log(answers.join(" "));
