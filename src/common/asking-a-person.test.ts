import { describe, it, expect, vi, afterEach } from "vitest";
import { startDeadline, whileAskingAPerson } from "./asking-a-person.js";

afterEach(() => {
  vi.useRealTimers();
});

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

describe("a deadline and a question to a person", () => {
  it("counts only the time nobody was being asked, of questions that overlap too", async () => {
    vi.useFakeTimers();
    const expire = vi.fn();
    const deadline = startDeadline(100, expire);
    const work = deadline.run(async () => {
      await sleep(40);
      await Promise.all([whileAskingAPerson(() => sleep(500)), whileAskingAPerson(() => sleep(900))]);
      await sleep(200);
    });

    // 40 ran, then the questions end at 940: 60 are left.
    await vi.advanceTimersByTimeAsync(999);
    expect(expire).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(expire).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(200);
    await work;
  });

  it("holds every deadline around the question, and a cleared one stays quiet", async () => {
    vi.useFakeTimers();
    const outer = vi.fn();
    const inner = vi.fn();
    const around = startDeadline(100, outer);
    const work = around.run(async () => {
      const within = startDeadline(50, inner);
      await within.run(() => whileAskingAPerson(async () => {
        within.clear();
        await sleep(400);
      }));
    });

    await vi.advanceTimersByTimeAsync(499);
    await work;
    expect([outer.mock.calls.length, inner.mock.calls.length]).toEqual([0, 0]);
    await vi.advanceTimersByTimeAsync(1);
    expect(outer).toHaveBeenCalledTimes(1);
  });
});
