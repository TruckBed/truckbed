import { expect } from "@playwright/test";
import { onlineManager } from "@tanstack/react-query";
import { test } from "./test";

/**
 * Asking the server whether it is there (`src/api/connection.ts`), without a page: it runs once, in
 * the `logic` project (playwright.config.ts). The page's timers run a hundred times as fast.
 */

const real = { window: Object.getOwnPropertyDescriptor(globalThis, "window"), fetch: globalThis.fetch };

test.afterEach(() => {
  onlineManager.setOnline(true);
  globalThis.fetch = real.fetch;
  if (real.window) Object.defineProperty(globalThis, "window", real.window);
  else Reflect.deleteProperty(globalThis, "window");
});

type Answer = (signal?: AbortSignal | null) => Promise<Response>;
const up: Answer = () => Promise.resolve(new Response("ok"));
const proxyError: Answer = () => Promise.resolve(new Response("<h1>Bad Gateway</h1>", { status: 502 }));
const gone: Answer = () => Promise.reject(new TypeError("Failed to fetch"));
/** No answer, for as long as it is waited for. */
const silent: Answer = (signal) => new Promise((_, reject) => signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError"))));

/** What comes back for `/health`: `asked` counts the asks, and `answer` is changed as the server comes and goes. `waiting` are the page's timers. */
function fakeServer() {
  const waiting = new Set<NodeJS.Timeout>();
  const server: { asked: number; answer: Answer; waiting: ReadonlySet<NodeJS.Timeout> } = { asked: 0, answer: up, waiting };
  globalThis.fetch = (_input, init) => {
    server.asked++;
    return server.answer(init?.signal);
  };
  const page = {
    addEventListener: () => {},
    setTimeout: (fn: () => void, ms: number) => {
      const id = setTimeout(() => {
        waiting.delete(id);
        fn();
      }, ms / 100);
      waiting.add(id);
      return id;
    },
    clearTimeout: (id: NodeJS.Timeout) => {
      clearTimeout(id);
      waiting.delete(id);
    },
  };
  Object.defineProperty(globalThis, "window", { configurable: true, value: page });
  return server;
}

test("a restart that is waited for says whether the server can be reached, as any request does", async () => {
  const server = fakeServer();
  const { waitForRestart } = await import("../src/api/live");
  /** Two more asks have been answered, so what the first of them said has been taken in. */
  const askedAgain = async () => {
    const before = server.asked;
    await expect.poll(() => server.asked).toBeGreaterThan(before + 2);
  };

  // A proxy answers for the server: it isn't back, and it isn't out of reach either.
  server.answer = proxyError;
  let restarted = waitForRestart();
  await askedAgain();
  expect(onlineManager.isOnline(), "a proxy's error page is an answer").toBe(true);
  server.answer = up;
  await restarted;

  // Nothing answers, then the proxy does, then the server.
  server.answer = gone;
  let back = false;
  restarted = waitForRestart().then(() => void (back = true));
  await expect.poll(() => onlineManager.isOnline(), "no answer at all").toBe(false);
  server.answer = proxyError;
  await askedAgain();
  expect(onlineManager.isOnline(), "the proxy isn't the server").toBe(false);
  expect(back).toBe(false);
  server.answer = up;
  await restarted;
  expect(onlineManager.isOnline(), "the server is back").toBe(true);

  // A try that is never answered is given up, and the next one is made.
  server.answer = silent;
  restarted = waitForRestart();
  await expect.poll(() => onlineManager.isOnline(), "no answer in time").toBe(false);
  server.answer = up;
  await restarted;
  expect(onlineManager.isOnline()).toBe(true);
  await expect.poll(() => server.waiting.size, "the server is there: nothing asks for it any more").toBe(0);
});
