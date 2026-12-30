import { createClient, type ApiErrorBody } from "@truckbed/api-client";
import { reportReachable, reportUnreachable } from "./connection";

/** A request that can be made once more. The body of one can be read once, and a clone made before that turns it into a stream. */
class Repeatable extends Request {
  readonly again: () => Request;
  constructor(input: RequestInfo | URL, init?: RequestInit) {
    super(input, init);
    this.again = () => new Request(input, init);
  }
}

/**
 * The generated API client (DESIGN.md §18: every server call goes through `@/api`). The UI is
 * served by the server it talks to: same origin, and the session cookie authenticates.
 */
export const api = createClient({ Request: Repeatable });

/**
 * Requests whose 401 means "wrong input" (a password, a code, an expired sign-in step), not
 * "session expired": everything under `/auth/` (sign-in, sign-up, links, quick connect) and setup.
 */
const isAuthProbe = (path: string) => path.startsWith("/api/v1/auth/") || path === "/api/v1/setup";
let onUnauthorized: () => void = () => {};
let onMfaSetupRequired: () => void = () => {};
let onReadOnly: () => void = () => {};

/** What a demo server answers a visitor's change that isn't to their own data (403). */
export const DEMO_READ_ONLY = "demo_read_only";

/** Called whenever the server answers 401 outside of the auth probes: the session is gone. */
export function setUnauthorizedHandler(handler: () => void) {
  onUnauthorized = handler;
}

/**
 * Called when the server answers 403 `mfa_setup_required`: the sign-in policy now asks this
 * user for a second step (it can change while they're signed in), so `me` needs refetching.
 */
export function setMfaSetupRequiredHandler(handler: () => void) {
  onMfaSetupRequired = handler;
}

/**
 * Called when a demo server refuses a change (`DEMO_READ_ONLY`), whichever it was: here is the one
 * place that says so. The request still fails, and `errorText` has nothing to add to it.
 */
export function setReadOnlyHandler(handler: () => void) {
  onReadOnly = handler;
}

/**
 * What the fetch itself failed with. Its `TypeError` means no answer came, and only that marks
 * the server unreachable (AGENTS.md "Offline state"): the request fails with a `network`
 * `ApiError`. An abort is passed on.
 */
function noAnswer(error: unknown): ApiError | undefined {
  if (!(error instanceof TypeError)) return undefined;
  reportUnreachable();
  return new ApiError(0, "network", error.message);
}

/** Tells the app what an answer means for all of it. Resolves to whether the request was refused because the session is over. */
async function sessionOver(request: Request, response: Response): Promise<boolean> {
  reportReachable();
  if (response.status !== 401 && response.status !== 403) return false;
  const body: unknown = await response
    .clone()
    .json()
    .catch(() => null);
  const code = isErrorBody(body) ? body.code : null;
  if (response.status === 403) {
    if (code === "mfa_setup_required") onMfaSetupRequired();
    else if (code === DEMO_READ_ONLY) onReadOnly();
    return false;
  }
  if (isAuthProbe(pathOf(request))) return false;
  onUnauthorized();
  // Any other code is a refusal of the request itself, such as a plugin's own.
  return code === "unauthorized";
}

const pathOf = (request: Request) => new URL(request.url).pathname;

/**
 * Changes that outlive their session (DESIGN.md §17). One that the server refuses because the session
 * is over isn't failed: its caller waits, and once the same account is signed in again it is sent once
 * more, in the order the changes were made, and the caller gets that answer. For another account it
 * fails with the refusal it got. They are kept in memory only: a reload drops them.
 *
 * What only reads isn't kept, nor what goes out as the page closes (`keepalive`), nor a request with
 * `middleware: [neverHeld]`, for one that is wrong or of no use minutes later.
 */
type Change = {
  /** Its turn among the changes made. */
  nth: number;
  /** Who made it. */
  account: string;
  /** The same request, to be sent again. */
  again: () => Request;
};
type Held = Change & { fetch: typeof fetch; answer: (response: Response | Promise<Response> | undefined) => void };

/** Each change on its way, by the request that it went out as. */
const changes = new WeakMap<Request, Change>();
let made = 0;
let held: Held[] = [];
/** Who is signed in, as far as the app knows; `null` for nobody. */
let account: string | null = null;
let resending = false;

/** For a request's `middleware`: it fails like any other when the session is over. */
export const neverHeld = { onRequest: ({ request }: { request: Request }) => void changes.delete(request) };

/** Waits for whoever made `change` to sign in again: then for its new answer, or `undefined` when it stays refused. */
async function hold(change: Change, fetch: Held["fetch"], signal: AbortSignal): Promise<Response | undefined> {
  signal.throwIfAborted();
  const response = await new Promise<Response | undefined>((answer) => {
    const waiting: Held = { ...change, fetch, answer };
    held = [...held, waiting].sort((a, b) => a.nth - b.nth);
    // The caller has given up.
    signal.addEventListener("abort", () => {
      held = held.filter((h) => h !== waiting);
      answer(undefined);
    });
  });
  signal.throwIfAborted();
  return response;
}

/** Says who is signed in (any text that tells accounts apart), each time the server has said so. The changes held go on, or fail. */
export async function setAccount(now: string | null) {
  account = now;
  if (resending) return;
  resending = true;
  // Read anew each time: somebody else can have signed in while one was on its way.
  for (let next = held[0]; next && account !== null; next = held[0]) {
    held = held.slice(1);
    const again = next.account === account ? resend(next) : undefined;
    next.answer(again);
    await again?.catch(() => undefined);
  }
  resending = false;
}

/** Sends a held change once more. Refused again, it stays refused. */
async function resend({ again, fetch }: Held): Promise<Response> {
  try {
    const request = again();
    const response = await fetch(request);
    await sessionOver(request, response);
    return response;
  } catch (e) {
    throw noAnswer(e) ?? e;
  }
}

api.use({
  onRequest({ request }) {
    if (!(request instanceof Repeatable) || account === null) return;
    if (request.method === "GET" || request.method === "HEAD" || request.keepalive || isAuthProbe(pathOf(request))) return;
    changes.set(request, { nth: made++, account, again: request.again });
  },
  /** A request that couldn't be made or an answer that couldn't be read doesn't come through here, and is thrown as it is. */
  onError: ({ error }) => noAnswer(error),
  async onResponse({ request, response, options }) {
    const over = await sessionOver(request, response);
    const change = changes.get(request);
    // Made by an account that isn't the one signed in any more: nothing to wait for.
    if (!over || !change || (account !== null && account !== change.account)) return undefined;
    return hold(change, options.fetch, request.signal);
  },
});

/**
 * A failed request. `code` is the server's machine-readable code (or `network`/`http`);
 * `message` is the server's technical text, shown only under "Details" (DESIGN.md §14).
 */
export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
    readonly response?: Response,
  ) {
    super(message);
  }
}

function isErrorBody(value: unknown): value is ApiErrorBody {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as { code?: unknown }).code === "string" &&
    typeof (value as { message?: unknown }).message === "string"
  );
}

type Result<T> = { data?: T; error?: unknown; response: Response };

/** Await an openapi-fetch call and return its data, or throw an `ApiError`. */
export async function call<T>(request: Promise<Result<T>>): Promise<T> {
  const { data, error, response } = await request;
  if (!response.ok) {
    if (isErrorBody(error)) throw new ApiError(response.status, error.code, error.message, response);
    throw new ApiError(response.status, "http", `HTTP ${response.status}`, response);
  }
  return data as T;
}

/** Like `call`, with the response status, for endpoints whose answers differ by status (200/202). */
export async function callStatus<T>(request: Promise<Result<T>>): Promise<{ data: T; status: number }> {
  let status = 0;
  const data = await call(
    request.then((r) => {
      status = r.response.status;
      return r;
    }),
  );
  return { data, status };
}

/** Whether `e` is an `ApiError` with this machine-readable `code`. */
export function hasCode(e: unknown, code: string): e is ApiError {
  return e instanceof ApiError && e.code === code;
}

/** Seconds from a 429's `Retry-After`, if it said. */
export function retryAfter(e: unknown): number | null {
  if (!(e instanceof ApiError)) return null;
  const n = Number(e.response?.headers.get("Retry-After"));
  return n > 0 ? n : null;
}

export function isApiError(e: unknown, status?: number): e is ApiError {
  return e instanceof ApiError && (status === undefined || e.status === status);
}
