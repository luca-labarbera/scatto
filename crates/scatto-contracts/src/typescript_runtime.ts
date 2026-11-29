export interface ClientConfig {
  readonly baseUrl: string | URL;
  readonly fetch: (url: URL, options: RequestInit) => Promise<Response>;
  readonly timeoutMs?: number;
  readonly maxPayloadBytes?: number;
}
export interface RequestOptions { readonly signal?: AbortSignal }
export interface BearerOptions extends RequestOptions { readonly bearerToken: string }
type ErrorKind = "Input" | "Auth" | "Transport" | "Cancelled" | "Timeout" | "Decode" | "Limit";
export type ClientError =
  | { readonly kind: ErrorKind; readonly message: string }
  | { readonly kind: "UnexpectedStatus"; readonly status: number };

type Wire =
  | { kind: "bool" | "string" | "i32" | "i64" | "f64" | "bytes" }
  | { kind: "ref"; name: string }
  | { kind: "array" | "map" | "option"; item: Wire };
type Shape =
  | { kind: "record"; fields: { name: string; type: Wire }[] }
  | { kind: "enum"; variants: { tag: string; value?: Wire }[] }
  | { kind: "scalar"; base: "string" | "i32" | "i64"; constraints: {
      min_int?: string; max_int?: string; min_utf8_bytes?: number; max_utf8_bytes?: number;
    } };
interface OperationSpec {
  method: string;
  path: string;
  security: "public" | "bearer";
  parameters: { name: string; location: "path" | "query"; required: boolean; type: Wire }[];
  body: Wire | null;
  responses: { status: number; body: Wire | null }[];
}
interface ContractSpec { types: ({ name: string } & Shape)[]; operations: OperationSpec[] }
type Http = { kind: "Http"; status: number; body: unknown };

class Failure extends Error {
  constructor(readonly kind: ErrorKind, message: string) { super(message); }
}

const MIN_I64 = -(1n << 63n);
const MAX_I64 = (1n << 63n) - 1n;
const MAX_DEPTH = 32;
const MAX_NODES = 1_048_576;
const textEncoder = new TextEncoder();
const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

function fail(kind: ErrorKind, message: string): never { throw new Failure(kind, message); }
function invalid(): never { return fail("Decode", "payload does not match the contract"); }
function wellFormed(value: string): boolean { return !/[\uD800-\uDFFF]/u.test(value); }
function emptyObject(): Record<string, unknown> { return Object.create(null) as Record<string, unknown>; }
function object(value: unknown): Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) invalid();
  const proto: unknown = Object.getPrototypeOf(value);
  if (proto !== null && proto !== Object.prototype) invalid();
  return value as Record<string, unknown>;
}
function own(record: Record<string, unknown>, key: string): unknown {
  return Object.hasOwn(record, key) ? record[key] : undefined;
}

function base64Encode(bytes: Uint8Array): string {
  const chunks: string[] = [];
  let chunk = "";
  for (let i = 0; i < bytes.length; i += 3) {
    const a = bytes[i]!;
    const b = bytes[i + 1] ?? 0;
    const c = bytes[i + 2] ?? 0;
    chunk += alphabet[a >> 2]! + alphabet[((a & 3) << 4) | (b >> 4)]!
      + (i + 1 < bytes.length ? alphabet[((b & 15) << 2) | (c >> 6)]! : "=")
      + (i + 2 < bytes.length ? alphabet[c & 63]! : "=");
    if (chunk.length >= 8192) { chunks.push(chunk); chunk = ""; }
  }
  chunks.push(chunk);
  return chunks.join("");
}

function base64Decode(value: string): Uint8Array {
  if (value.length % 4 !== 0) invalid();
  const padding = value.endsWith("==") ? 2 : value.endsWith("=") ? 1 : 0;
  const output = new Uint8Array(value.length / 4 * 3 - padding);
  for (let i = 0, offset = 0; i < value.length; i += 4, offset += 3) {
    const a = alphabet.indexOf(value[i]!);
    const b = alphabet.indexOf(value[i + 1]!);
    const c = alphabet.indexOf(value[i + 2]!);
    const d = alphabet.indexOf(value[i + 3]!);
    const last = i + 4 === value.length;
    if (a < 0 || b < 0 || (c < 0 && !(last && padding === 2))
      || (d < 0 && !(last && padding > 0))
      || (last && ((padding === 2 && (b & 15) !== 0) || (padding === 1 && (c & 3) !== 0)))) invalid();
    output[offset] = (a << 2) | (b >> 4);
    if (offset + 1 < output.length) output[offset + 1] = (b << 4) | (c >> 2);
    if (offset + 2 < output.length) output[offset + 2] = (c << 6) | d;
  }
  return output;
}

interface Budget { nodes: number; left: number; encoding: boolean }
function charge(budget: Budget, bytes: number): void {
  budget.left -= bytes;
  if (budget.left < 0) fail("Limit", "payload exceeds byte limit");
}

class WireNumber {
  constructor(readonly number: number, readonly token: string) {}

  isInteger(): boolean {
    const parts = /^-?([0-9]+)(?:\.([0-9]+))?(?:[eE]([+-]?[0-9]+))?$/.exec(this.token)!;
    const fraction = parts[2] ?? "";
    const decimalPlaces = fraction.length - Number(parts[3] ?? "0");
    if (decimalPlaces <= 0) return true;
    const digits = parts[1]! + fraction;
    let last = digits.length - 1;
    while (last >= 0 && digits[last] === "0") last--;
    return last < 0 || digits.length - 1 - last >= decimalPlaces;
  }
}

function scalar(kind: string, value: unknown, budget: Budget): unknown {
  switch (kind) {
    case "bool": if (typeof value !== "boolean") invalid(); return value;
    case "string":
      if (typeof value !== "string" || !wellFormed(value)) invalid();
      if (budget.encoding) {
        charge(budget, value.length);
        charge(budget, textEncoder.encode(value).length - value.length);
      }
      return value;
    case "i32":
      if (value instanceof WireNumber) {
        if (!value.isInteger()) invalid();
        value = value.number;
      }
      if (typeof value !== "number" || !Number.isInteger(value) || value < -2147483648 || value > 2147483647) invalid();
      return value;
    case "f64":
      if (value instanceof WireNumber) value = value.number;
      if (typeof value !== "number" || !Number.isFinite(value)) invalid();
      return value;
    case "i64": {
      if (!budget.encoding) {
        if (typeof value !== "string" || value.length > 20 || !/^(?:0|-?[1-9][0-9]{0,18})(?![\s\S])/.test(value)) invalid();
        value = BigInt(value);
      }
      if (typeof value !== "bigint" || value < MIN_I64 || value > MAX_I64) invalid();
      return budget.encoding ? value.toString() : value;
    }
    case "bytes":
      if (!budget.encoding) {
        if (typeof value !== "string") invalid();
        return base64Decode(value);
      }
      if (!(value instanceof Uint8Array)) invalid();
      charge(budget, Math.ceil(value.length / 3) * 4);
      return base64Encode(value);
    default: return invalid();
  }
}

function namedType(name: string): Shape {
  const shape = typesByName.get(name);
  if (shape === undefined) return invalid();
  return shape;
}

function convert(ty: Wire, value: unknown, budget: Budget, depth = 0): unknown {
  if (depth > MAX_DEPTH || ++budget.nodes > MAX_NODES) fail("Limit", "payload exceeds structural limits");
  if (budget.encoding) charge(budget, 1);
  switch (ty.kind) {
    case "option": return value === null ? null : convert(ty.item, value, budget, depth);
    case "array": {
      if (!Array.isArray(value)) invalid();
      if (value.length > MAX_NODES - budget.nodes) fail("Limit", "array exceeds node limit");
      const decoded = [];
      for (let i = 0; i < value.length; i++) {
        if (!Object.hasOwn(value, i)) invalid();
        decoded.push(convert(ty.item, value[i], budget, depth + 1));
      }
      return decoded;
    }
    case "map": {
      const input = object(value);
      const result = emptyObject();
      for (const key of Object.keys(input).sort()) {
        scalar("string", key, budget);
        result[key] = convert(ty.item, input[key], budget, depth + 1);
      }
      return result;
    }
    case "ref": {
      const shape = namedType(ty.name);
      if (shape.kind === "scalar") {
        const converted = scalar(shape.base, value, budget);
        const c = shape.constraints;
        if (shape.base === "string") {
          if (c.min_utf8_bytes !== undefined || c.max_utf8_bytes !== undefined) {
            const length = textEncoder.encode(converted as string).length;
            if (length < (c.min_utf8_bytes ?? 0) || length > (c.max_utf8_bytes ?? Infinity)) invalid();
          }
        } else {
          const n = BigInt(converted as number | string | bigint);
          if ((c.min_int !== undefined && n < BigInt(c.min_int))
            || (c.max_int !== undefined && n > BigInt(c.max_int))) invalid();
        }
        return converted;
      }
      const input = object(value);
      const result = emptyObject();
      if (shape.kind === "record") {
        if (budget.encoding && Object.keys(input).length !== shape.fields.length) invalid();
        for (const field of shape.fields) {
          if (!Object.hasOwn(input, field.name)) invalid();
          result[field.name] = convert(field.type, input[field.name], budget, depth + 1);
        }
      } else {
        const variant = shape.variants.find(candidate => candidate.tag === own(input, "tag"));
        if (variant === undefined) invalid();
        result.tag = variant.tag;
        if (budget.encoding && Object.keys(input).length !== (variant.value ? 2 : 1)) invalid();
        if (variant.value !== undefined) result.value = convert(variant.value, own(input, "value"), budget, depth + 1);
        else if (Object.hasOwn(input, "value")) invalid();
      }
      return result;
    }
    default: return scalar(ty.kind, value, budget);
  }
}

// Preserve object membership before materialization, including escaped keys.
// Native JSON.parse decodes individual strings only, after the scanner bounds structure.
function parsePayload(text: string): unknown {
  let offset = 0;
  let nodes = 0;
  const whitespace = /[\t\n\r ]*/y;
  const stringText = /[^"\\\u0000-\u001f]+/y;
  const atoms = /(?:null|true|false|-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)/y;
  const read = (pattern: RegExp): string | undefined => {
    pattern.lastIndex = offset;
    const match = pattern.exec(text);
    if (match) offset = pattern.lastIndex;
    return match?.[0];
  };
  const space = () => { read(whitespace); };
  const take = (char: string) => {
    space();
    if (text[offset] !== char) return false;
    offset++;
    return true;
  };
  const string = () => {
    const start = offset++;
    while (true) {
      read(stringText);
      if (text[offset] === '"') { offset++; break; }
      if (text[offset] !== "\\" || offset + 1 === text.length) invalid();
      offset += 2;
    }
    let decoded: string;
    try { decoded = JSON.parse(text.slice(start, offset)) as string; }
    catch { return invalid(); }
    if (!wellFormed(decoded)) invalid();
    return decoded;
  };
  function value(depth: number): unknown {
    if (depth > MAX_DEPTH || ++nodes > MAX_NODES) fail("Limit", "payload exceeds structural limits");
    space();
    if (take("{")) {
      const result = emptyObject();
      if (take("}")) return result;
      do {
        space();
        const key = string();
        if (Object.hasOwn(result, key)) fail("Decode", "duplicate JSON member");
        if (!take(":")) invalid();
        result[key] = value(depth + 1);
      } while (take(","));
      if (!take("}")) invalid();
      return result;
    }
    if (take("[")) {
      const result: unknown[] = [];
      if (take("]")) return result;
      do { result.push(value(depth + 1)); } while (take(","));
      if (!take("]")) invalid();
      return result;
    }
    if (text[offset] === '"') return string();
    const token = read(atoms);
    if (token === "null") return null;
    if (token === "true" || token === "false") return token === "true";
    if (token === undefined) invalid();
    const number = Number(token);
    if (!Number.isFinite(number)) invalid();
    return Number.isInteger(number) && /[.eE]/.test(token) ? new WireNumber(number, token) : number;
  }
  const result = value(0);
  space();
  if (offset !== text.length) invalid();
  return result;
}

async function decodeBody(response: Response, ty: Wire | null, cap: number, signal: AbortSignal): Promise<unknown> {
  const length = response.headers.get("content-length");
  if (length !== null) {
    if (!/^[0-9]+(?![\s\S])/.test(length)) fail("Decode", "invalid Content-Length");
    if (response.body !== null && Number(length) > cap) fail("Limit", "response exceeds byte limit");
  }
  if (ty !== null) {
    const mediaType = response.headers.get("content-type")?.split(";", 1)[0]?.trim().toLowerCase();
    if (mediaType !== "application/json") fail("Decode", "expected application/json");
  }
  const reader = response.body?.getReader();
  if (!reader) {
    if (ty === null) return undefined;
    return fail("Decode", "missing JSON response body");
  }
  const chunks: string[] = [];
  const pending: string[] = [];
  let pendingLength = 0;
  const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
  let received = 0;
  let complete = false;
  const cancel = () => { void reader.cancel().catch(() => {}); };
  signal.addEventListener("abort", cancel, { once: true });
  if (signal.aborted) cancel();
  const decode = (chunk?: Uint8Array) => {
    try { return decoder.decode(chunk, { stream: chunk !== undefined }); }
    catch { return fail("Decode", "response must use UTF-8"); }
  };
  try {
    while (true) {
      const chunk = await reader.read();
      if (signal.aborted) throw signal.reason;
      if (chunk.done) { complete = true; break; }
      received += chunk.value.byteLength;
      if (received > cap) fail("Limit", "response exceeds byte limit");
      if (ty === null && received > 0) fail("Decode", "response must have no body");
      if (chunk.value.byteLength === 0) continue;
      const fragment = decode(chunk.value);
      if (fragment.length === 0) continue;
      pending.push(fragment);
      pendingLength += fragment.length;
      if (pendingLength >= 8192) {
        chunks.push(pending.join(""));
        pending.length = 0;
        pendingLength = 0;
      }
    }
  } finally {
    signal.removeEventListener("abort", cancel);
    if (!complete) cancel();
    reader.releaseLock();
  }
  if (ty === null) return undefined;
  pending.push(decode());
  chunks.push(pending.join(""));
  return convert(ty, parsePayload(chunks.join("")), { nodes: 0, left: cap, encoding: false });
}

function bounded(value: number, max: number): number {
  if (!Number.isSafeInteger(value) || value < 1 || value > max) fail("Input", "client limit is out of range");
  return value;
}

function prepare(config: ClientConfig, op: OperationSpec, rawInput: unknown, options: RequestOptions | undefined, cap: number) {
  const input = object(rawInput);
  const locations = new Set(op.parameters.map(param => param.location));
  for (const key of Object.keys(input)) {
    if (!(key === "body" && op.body !== null) && !locations.has(key as "path" | "query")) invalid();
  }
  for (const location of locations) {
    const supplied = own(input, location);
    if (supplied === undefined) continue;
    for (const name of Object.keys(object(supplied))) {
      if (!op.parameters.some(param => param.location === location && param.name === name)) invalid();
    }
  }
  const url = new URL(config.baseUrl);
  if ((url.protocol !== "http:" && url.protocol !== "https:") || url.username || url.password || url.search || url.hash) {
    fail("Input", "base URL must be HTTP(S) without credentials, query, or fragment");
  }
  const path = new Map<string, string>();
  const budget = { nodes: 0, left: cap, encoding: true };
  for (const param of op.parameters) {
    const supplied = own(input, param.location);
    const value = supplied === undefined ? undefined : own(object(supplied), param.name);
    if (value === undefined && !param.required) continue;
    const wire = String(convert(param.type, value, budget));
    if (param.location === "path") {
      // URL normalizes both literal and percent-encoded dot segments.
      if (wire === "" || wire === "." || wire === "..") fail("Input", "invalid path parameter segment");
      path.set(param.name, encodeURIComponent(wire));
    } else {
      url.searchParams.append(param.name, wire);
    }
  }
  url.pathname = url.pathname.replace(/\/$/, "") + op.path.replace(/\{(\w+)\}/g, (_, name: string) => path.get(name)!);
  const headers = new Headers({ accept: "application/json" });
  if (op.security === "bearer") {
    const token = options && "bearerToken" in options ? options.bearerToken : undefined;
    if (typeof token !== "string" || !/^[A-Za-z0-9._~+/-]+=*(?![\s\S])/.test(token)) {
      fail("Auth", "a valid bearer token is required");
    }
    headers.set("authorization", "Bearer " + token);
  }
  let body: string | null = null;
  if (op.body !== null) {
    body = JSON.stringify(convert(op.body, own(input, "body"), budget));
    if (textEncoder.encode(body).length > cap) fail("Limit", "request exceeds byte limit");
    headers.set("content-type", "application/json");
  }
  return { url, headers, body };
}

async function execute(config: ClientConfig, op: OperationSpec, input: unknown, options?: RequestOptions): Promise<Http | ClientError> {
  let timeout: number;
  let cap: number;
  let request: ReturnType<typeof prepare>;
  if (options?.signal?.aborted) return { kind: "Cancelled", message: "request cancelled" };
  try {
    timeout = bounded(config.timeoutMs ?? 30000, 300000);
    cap = bounded(config.maxPayloadBytes ?? 4 * 1024 * 1024, 64 * 1024 * 1024);
    request = prepare(config, op, input, options, cap);
  } catch (error) {
    if (error instanceof Failure && error.kind !== "Decode") return { kind: error.kind, message: error.message };
    return { kind: "Input", message: "request does not match the contract or client configuration" };
  }

  const controller = new AbortController();
  const cancel = () => { controller.abort(new Failure("Cancelled", "request cancelled")); };
  const expiry = setTimeout(() => { controller.abort(new Failure("Timeout", "request timed out")); }, timeout);
  options?.signal?.addEventListener("abort", cancel, { once: true });
  if (options?.signal?.aborted) cancel();
  let response: Response | undefined;
  let onAbort: (() => void) | undefined;
  const cancelBody = (reply?: Response) => {
    if (reply?.body && !reply.body.locked) void reply.body.cancel().catch(() => {});
  };
  const abort = new Promise<never>((_, reject) => {
    onAbort = () => { reject(controller.signal.reason); };
    controller.signal.addEventListener("abort", onAbort, { once: true });
    if (controller.signal.aborted) onAbort();
  });
  try {
    const exchange = async (): Promise<Http | ClientError> => {
      if (controller.signal.aborted) throw controller.signal.reason;
      response = await config.fetch(request.url, {
        method: op.method, headers: request.headers, body: request.body,
        signal: controller.signal, redirect: "manual", credentials: "omit",
      });
      if (controller.signal.aborted) {
        cancelBody(response);
        throw controller.signal.reason;
      }
      if (response.type === "opaqueredirect") fail("Decode", "transport hid the redirect status");
      const expected = op.responses.find(item => item.status === response!.status);
      if (!expected) return { kind: "UnexpectedStatus", status: response.status };
      const body = await decodeBody(response, expected.body, cap, controller.signal);
      return { kind: "Http", status: response.status, body };
    };
    return await Promise.race([abort, exchange()]);
  } catch (error) {
    const cause: unknown = controller.signal.aborted ? controller.signal.reason : error;
    if (cause instanceof Failure) return { kind: cause.kind, message: cause.message };
    return { kind: "Transport", message: "transport failed" };
  } finally {
    clearTimeout(expiry);
    options?.signal?.removeEventListener("abort", cancel);
    if (onAbort) controller.signal.removeEventListener("abort", onAbort);
    cancelBody(response);
  }
}
