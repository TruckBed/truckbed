import { expect } from "@playwright/test";
import { test } from "./test";

/**
 * Which requests wait for a sign-in when the session is over, and what comes of them (DESIGN.md §17,
 * `src/api/client.ts`), without a page: it runs once, in the `logic` project (playwright.config.ts).
 */

/** The client's module watches the connection from its first load on: give it a `window` whose timers never run. */
async function loadClient() {
  if (!("window" in globalThis)) Object.assign(globalThis, { window: { addEventListener: () => {}, setTimeout: () => 0, clearTimeout: () => {} } });
  return import("../src/api/client");
}

const refusal = (code: string) => Response.json({ code, message: "no" }, { status: 401 });

/** A server that knows `session` or nobody. `got` are the requests in the order they came, each with whom it was answered for. */
function fakeServer() {
  const server = {
    session: null as string | null,
    got: [] as string[],
    /** Answers held back, by what was asked. */
    slow: new Map<string, Promise<void>>(),
    fetch: async (request: Request) => {
      request.signal.throwIfAborted();
      const what = `${request.method} ${(await request.text()) || new URL(request.url).pathname.replace("/api/v1", "")}`;
      const { session } = server;
      server.got.push(`${what} for ${session ?? "nobody"}`);
      await server.slow.get(what);
      return session ? Response.json({ made: what }) : refusal("unauthorized");
    },
  };
  return server;
}

/** Lets promise callbacks that are already due run (a macrotask turn, not a wait for time). */
const turn = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

test.afterEach(async () => {
  const { setAccount, setUnauthorizedHandler } = await loadClient();
  setUnauthorizedHandler(() => {});
  await setAccount(null);
});

test("a change refused because the session is over waits for its account, once; whatever else is refused fails at once", async () => {
  const { api, call, neverHeld, setAccount, setUnauthorizedHandler } = await loadClient();
  const server = fakeServer();
  const to = { baseUrl: "http://truckbed.invalid", fetch: server.fetch };
  /** What came of a request so far: its answer, or the status or name of its failure. */
  const watch = (request: Promise<unknown>) => {
    const seen = { came: "nothing yet" as unknown };
    request.then(
      (data) => (seen.came = data),
      (e: { status?: number; name: string }) => (seen.came = e.status ?? e.name),
    );
    return seen;
  };
  const make = (name: string, more: { signal?: AbortSignal; keepalive?: boolean; middleware?: (typeof neverHeld)[] } = {}) =>
    watch(call(api.POST("/api/v1/playlists", { body: { name }, ...to, ...more })));
  const sent = (name: string) => `POST {"name":"${name}"}`;
  /** Refusals the app was told of, each just before its change is kept. */
  let refusals = 0;
  setUnauthorizedHandler(() => void refusals++);
  const refused = async (times: number) => {
    await expect.poll(() => refusals).toBe(times);
    await turn();
  };

  await setAccount("sam");
  // Two changes, the first of which is refused last.
  let answerFirst = () => {};
  server.slow.set(sent("first"), new Promise((resolve) => (answerFirst = resolve)));
  const [first, second] = [make("first"), make("second")];
  const read = watch(call(api.GET("/api/v1/libraries", to)));
  const last = make("closing", { keepalive: true });
  const report = make("report", { middleware: [neverHeld] });
  const leaving = new AbortController();
  const left = make("left", { signal: leaving.signal });
  await expect.poll(() => [read.came, last.came, report.came], "what isn't kept").toEqual([401, 401, 401]);
  await refused(5);
  answerFirst();
  await refused(6);
  leaving.abort();
  await expect.poll(() => left.came, "given up by its caller").toBe("AbortError");
  await setAccount(null);
  expect([first.came, second.came]).toEqual(["nothing yet", "nothing yet"]);

  server.got.length = 0;
  server.session = "sam";
  await setAccount("sam");
  await expect.poll(() => [first.came, second.came]).toEqual([{ made: sent("first") }, { made: sent("second") }]);
  expect(server.got, "in the order they were made").toEqual([`${sent("first")} for sam`, `${sent("second")} for sam`]);

  // The session is over again by the time the change is sent once more.
  server.session = null;
  const twice = make("twice");
  await refused(7);
  await setAccount("sam");
  await expect.poll(() => twice.came, "refused twice").toBe(401);
  expect(server.got.filter((g) => g.startsWith(sent("twice")))).toHaveLength(2);

  // Somebody else signs in.
  const others = make("others");
  await refused(9);
  await setAccount(null);
  expect(others.came).toBe("nothing yet");
  server.session = "riley";
  await setAccount("riley");
  await expect.poll(() => others.came).toBe(401);
  await setAccount("sam");
  expect(server.got.filter((g) => g.startsWith(sent("others"))), "never for Riley, nor later").toEqual([`${sent("others")} for nobody`]);

  // A refusal that isn't about the session: a plugin's own route can answer 401 too.
  const plugin = watch(call(api.POST("/api/v1/plugins/{id}/http/{path}", { ...to, params: { path: { id: "probe", path: "x" } }, fetch: () => Promise.resolve(refusal("wrong_key")) })));
  await expect.poll(() => plugin.came).toBe(401);
});
