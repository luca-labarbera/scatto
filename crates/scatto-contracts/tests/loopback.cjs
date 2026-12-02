"use strict";

const assert = require("node:assert/strict");
const { createServer } = require("node:http");
const { once } = require("node:events");
const { createClient, parse_ProjectId } = require("./sdk.js");

const token = { bearerToken: "local-test" };
const project = { id: "9223372036854775807", title: "Progetto", archived: false,
  description: null, newField: true };
let requests = 0;
let fixtureError;
const json = (res, status, body) => {
  res.writeHead(status, { "content-type": "application/json" });
  res.end(JSON.stringify(body));
};

async function serve(req, res) {
  requests++;
  const url = new URL(req.url, "http://localhost");
  if (url.pathname.startsWith("/api/echo/")) {
    assert.equal(req.headers.authorization, undefined);
    assert.equal(req.headers["content-type"], "application/json");
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const body = JSON.parse(Buffer.concat(chunks));
    assert.equal(body.quantity, 100);
    if (url.pathname === "/api/echo/rounded") {
      return res.writeHead(200, { "content-type": "application/json" })
        .end(JSON.stringify(body).replace('"quantity":100', '"quantity":100.0000000000000001'));
    }
    if (url.pathname === "/api/echo/bad-base64") {
      return json(res, 200, { ...body, bytes: "AB==" });
    }
    if (url.pathname === "/api/echo/bad-int") {
      return json(res, 200, { ...body, big: "-0" });
    }
    if (url.pathname === "/api/echo/missing-field") {
      const { quantity, ...incomplete } = body;
      assert.equal(quantity, 100);
      return json(res, 200, incomplete);
    }
    assert.equal(url.pathname, "/api/echo/a%2Fb%20%3F%F0%9F%8C%8D");
    assert.equal(url.searchParams.get("text"), "q + / 🌍");
    assert.equal(body.big, "-9223372036854775808");
    assert.equal(body.bytes, "AAH+/w==");
    assert.equal(Object.hasOwn(body.labels, "__proto__"), true);
    return res.writeHead(200, { "content-type": "application/json" })
      .end(JSON.stringify({ ...body, newField: "ignored" }).replace('"quantity":100', '"quantity":1e2'));
  }
  assert.equal(req.headers.authorization, "Bearer local-test");
  if (url.pathname === "/api/projects") {
    if (req.method === "GET") {
      if (url.searchParams.get("limit") === "1") return json(res, 500, { tag: "Internal" });
      assert.equal(url.search, "");
      return json(res, 200, [project]);
    }
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const body = JSON.parse(Buffer.concat(chunks));
    assert.deepEqual(Object.keys(body), ["description", "title"]);
    if (body.title === "") return json(res, 422, { tag: "InvalidInput", value: "empty title" });
    return json(res, 201, project);
  }
  switch (url.pathname) {
    case "/api/projects/9223372036854775807":
      if (req.method === "DELETE") return res.writeHead(204).end();
      return json(res, 200, project);
    case "/api/projects/1": return json(res, 404, { tag: "NotFound" });
    case "/api/projects/2": return json(res, 400, { tag: "InvalidInput", value: "invalid" });
    case "/api/projects/3": return json(res, 418, { tag: "Internal" });
    case "/api/projects/4": return res.writeHead(200, { "content-type": "text/plain" }).end("bad");
    case "/api/projects/5":
      return res.writeHead(200, { "content-type": "application/json" })
        .end('{"id":"1","\\u0069d":"2","title":"x","archived":false,"description":null}');
    case "/api/projects/6": return json(res, 200, { ...project, id: "9223372036854775808" });
    case "/api/projects/7": {
      res.writeHead(200, { "content-type": "application/json" });
      res.write("{");
      const timer = setTimeout(() => res.end("}"), 500);
      res.once("close", () => clearTimeout(timer));
      return;
    }
    case "/api/projects/8": return res.writeHead(200, { "content-type": "application/json", "content-length": 300 }).end("x".repeat(300));
    case "/api/projects/9": return json(res, 404, { tag: "FutureVariant" });
    case "/api/projects/10": return res.writeHead(200, { "content-type": "application/json" }).end("[".repeat(40) + "0" + "]".repeat(40));
    case "/api/projects/11":
      res.writeHead(200, { "content-type": "application/json" });
      res.write("x".repeat(80));
      res.end("x".repeat(80));
      return;
    case "/api/projects/12": return json(res, 404, { tag: "NotFound", value: "unexpected" });
    case "/api/projects/13": return json(res, 400, { tag: "InvalidInput" });
    default: throw new Error("unexpected route " + url.pathname);
  }
}

function id(value) {
  const result = parse_ProjectId(value);
  assert.equal(result.ok, true);
  return result.value;
}

async function main() {
  const server = createServer((req, res) => {
    void serve(req, res).catch(error => { fixtureError = error; res.destroy(); });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const baseUrl = "http://127.0.0.1:" + server.address().port + "/api";
  const client = createClient({ baseUrl, fetch });
  const get = (n, options = token) => client.op_getProject({ path: { id: id(n) } }, options);
  try {
    const full = await get(9223372036854775807n);
    assert.equal(full.status, 200);
    assert.equal(full.body.id, 9223372036854775807n);
    const list = await client.op_listProjects({}, token);
    assert.equal(list.status, 200);
    assert.equal(list.body[0].newField, undefined);
    assert.equal((await client.op_listProjects({ query: { limit: 1 } }, token)).status, 500);
    assert.equal((await client.op_createProject({ body: { title: "x", description: null } }, token)).status, 201);
    assert.equal((await client.op_createProject({ body: { title: "", description: null } }, token)).status, 422);
    assert.deepEqual(await client.op_deleteProject({ path: { id: id(9223372036854775807n) } }, token),
      { kind: "Http", status: 204, body: undefined });
    assert.equal((await get(1n)).status, 404);
    assert.equal((await get(2n)).status, 400);
    assert.deepEqual(await get(3n), { kind: "UnexpectedStatus", status: 418 });
    const futureVariant = await get(9n);
    assert.equal(futureVariant.kind, "Decode");
    for (const n of [4n, 5n, 6n, 12n, 13n]) assert.equal((await get(n)).kind, "Decode");
    assert.equal((await get(10n)).kind, "Limit");

    const echo = { big: -9223372036854775808n, bytes: new Uint8Array([0, 1, 254, 255]),
      labels: { ["__proto__"]: "safe", "🌍": "🌍" }, quantity: 100, value: 1.5 };
    const echoes = await client.op_echo({ path: { segment: "a/b ?🌍" }, query: { text: "q + / 🌍" }, body: echo });
    assert.equal(echoes.status, 200);
    assert.equal(echoes.body.big, echo.big);
    assert.equal(echoes.body.quantity, echo.quantity);
    assert.deepEqual(echoes.body.bytes, echo.bytes);
    assert.equal(echoes.body.labels.__proto__, "safe");
    assert.equal(echoes.body.newField, undefined);
    assert.equal((await client.op_echo({ path: { segment: "rounded" }, body: echo })).kind, "Decode");
    for (const segment of ["bad-base64", "bad-int", "missing-field"]) {
      assert.equal((await client.op_echo({ path: { segment }, body: echo })).kind, "Decode");
    }
    assert.equal(parse_ProjectId(-1n).ok, false);

    const before = requests;
    assert.equal((await get(1n, {})).kind, "Auth");
    assert.equal((await client.op_listProjects({ query: { limti: 1 } }, token)).kind, "Input");
    assert.equal((await client.op_listProjects({ unexpected: true }, token)).kind, "Input");
    assert.equal((await client.op_createProject({ body: { title: "x", description: null, extra: true } }, token)).kind, "Input");
    assert.equal((await client.op_echo({ path: { segment: "." }, body: echo })).kind, "Input");
    assert.equal((await client.op_echo({ path: { segment: "safe" }, body: { ...echo, value: NaN } })).kind, "Input");
    assert.equal((await get(7n, { ...token, signal: AbortSignal.abort() })).kind, "Cancelled");
    assert.equal(requests, before);

    const timeout = createClient({ baseUrl, fetch, timeoutMs: 30 });
    assert.equal((await timeout.op_getProject({ path: { id: id(7n) } }, token)).kind, "Timeout");
    const controller = new AbortController();
    const pending = get(7n, { ...token, signal: controller.signal });
    setTimeout(() => controller.abort(), 20);
    assert.equal((await pending).kind, "Cancelled");
    const limited = createClient({ baseUrl, fetch, maxPayloadBytes: 100 });
    for (const n of [8n, 11n]) assert.equal((await limited.op_getProject({ path: { id: id(n) } }, token)).kind, "Limit");

    const fragmentedTitle = "Scatto 🚀".repeat(1024);
    const bytes = new TextEncoder().encode(JSON.stringify({ ...project, title: fragmentedTitle }));
    let offset = 0;
    const fragmented = createClient({ baseUrl, maxPayloadBytes: bytes.length, fetch: async () => {
      const stream = new ReadableStream({
        pull(controller) {
          if (offset === bytes.length) return controller.close();
          controller.enqueue(new Uint8Array());
          controller.enqueue(bytes.subarray(offset, ++offset));
        },
      });
      return new Response(stream, { headers: { "content-type": "application/json" } });
    } });
    const decoded = await fragmented.op_getProject({ path: { id: id(1n) } }, token);
    assert.equal(decoded.kind, "Http");
    assert.equal(decoded.body.title, fragmentedTitle);
    assert.equal(fixtureError, undefined);
  } finally {
    server.closeAllConnections();
    server.close();
    await once(server, "close");
  }
}

main().catch(error => { console.error(fixtureError ?? error); process.exitCode = 1; });
