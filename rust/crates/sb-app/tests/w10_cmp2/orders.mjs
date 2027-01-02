// The order in which timers fire after a leap of the clock, by case. Without `SB_CLOCK_FILE`
// Node itself leaps: its loop is kept busy until every timer is late.
import fs from "node:fs";

const fired = [];
const say = (name) => () => fired.push(name);
const passed = (ms) => performance.now() + ms;
const busy = (until) => {
  while (performance.now() < until);
};

const cases = {
  // The list of 600 stays where its cleared head put it.
  cleared_head() {
    const head = setTimeout(say("head"), 600);
    busy(passed(20));
    setTimeout(say("610"), 610);
    busy(passed(20));
    setTimeout(say("600"), 600);
    clearTimeout(head);
  },
  cleared_unref_head() {
    const head = setTimeout(say("head"), 600);
    head.unref();
    clearTimeout(head);
    busy(passed(20));
    setTimeout(say("610"), 610);
    busy(passed(20));
    setTimeout(say("600"), 600);
  },
  interval() {
    const every = setInterval(say("interval"), 100);
    setTimeout(() => {
      fired.push("300");
      clearInterval(every);
    }, 300);
  },
  abort_timeout() {
    AbortSignal.timeout(500).addEventListener("abort", say("abort"));
    setTimeout(say("400"), 400);
    setTimeout(say("600"), 600);
  },
};

const file = process.env.SB_CLOCK_FILE;
cases[process.argv[2]]();
if (file) fs.writeFileSync(file, "1000 1");
else busy(passed(1000));
// Long enough for the clock to be looked at, and too short for a timer that did not leap.
const end = passed(300);
(function wait() {
  if (performance.now() < end) setImmediate(wait);
  else {
    console.log(fired.join(" "));
    process.exit();
  }
})();
