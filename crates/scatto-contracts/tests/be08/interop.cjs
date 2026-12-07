"use strict";

const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const { resolve } = require("node:path");

const I64_MIN = -(1n << 63n);
const I64_MAX = (1n << 63n) - 1n;
const I64_UNSAFE = 9007199254740993n;
const REFERENCE_MAX = I64_MAX - 1n;
const baseUrl = "http://127.0.0.1/api/v1";

function fail(message) {
  throw new Error("BE-08 interop: " + message);
}

function invokeScatto(executable, mode, argument) {
  const args = argument === undefined ? [mode] : [mode, argument];
  const result = spawnSync(executable, args, {
    encoding: "utf8",
    maxBuffer: 1024 * 1024,
    timeout: 10000,
    env: process.env,
  });
  if (result.error) fail(`${mode}: could not start Scatto: ${result.error.message}`);
  if (result.status !== 0) {
    fail(`${mode}: Scatto exited ${result.status}; stderr=${result.stderr.trim()}`);
  }
  assert.equal(result.stderr, "", `${mode}: unexpected Scatto stderr`);
  return result.stdout.trim();
}

function parseJson(text, label) {
  try {
    return JSON.parse(text);
  } catch (error) {
    fail(`${label} was not JSON: ${String(error)}; output=${text}`);
  }
}

function response(body) {
  return new Response(body, {
    status: 200,
    headers: { "content-type": "application/json" },
  });
}

function checkEnvelope(actual, expected, label) {
  assert.equal(actual.id, expected.id, `${label}: id`);
  assert.equal(actual.payload.tag, expected.payload.tag, `${label}: payload tag`);
  if (Object.hasOwn(expected.payload, "value")) {
    assert.equal(actual.payload.value, expected.payload.value, `${label}: payload value`);
  } else {
    assert.equal(Object.hasOwn(actual.payload, "value"), false, `${label}: empty payload shape`);
  }
  assert.equal(actual.count, expected.count, `${label}: count`);
  if (Object.is(expected.ratio, -0)) assert.ok(Object.is(actual.ratio, -0), `${label}: ratio`);
  else assert.equal(actual.ratio, expected.ratio, `${label}: ratio`);
  assert.deepEqual(Array.from(actual.bytes), Array.from(expected.bytes), `${label}: bytes`);
  assert.equal(actual.note, expected.note, `${label}: note`);
  assert.deepEqual(Object.keys(actual.labels).sort(), Object.keys(expected.labels).sort(), `${label}: label keys`);
  for (const key of Object.keys(expected.labels)) {
    assert.deepEqual(actual.labels[key], expected.labels[key], `${label}: labels.${key}`);
  }
}

async function main() {
  const [, , sdkArgument, scattoArgument] = process.argv;
  if (!sdkArgument || !scattoArgument) {
    fail("usage: node interop.cjs /absolute/path/sdk.js /absolute/path/native-scatto-exe");
  }

  const sdk = require(resolve(sdkArgument));
  const scatto = resolve(scattoArgument);
  const parsedMin = sdk.parse_ReferenceId(I64_MIN);
  const parsedMax = sdk.parse_ReferenceId(REFERENCE_MAX);
  assert.equal(parsedMin.ok, true, "minimum i64 is a valid nominal identifier");
  assert.equal(parsedMax.ok, true, "maximum refined identifier is accepted");
  assert.equal(sdk.parse_ReferenceId(I64_MAX).ok, false, "the nominal refinement rejects a representable i64");
  assert.equal(sdk.parse_ReferenceId(I64_MIN - 1n).ok, false, "i64 underflow is rejected");
  assert.equal(sdk.parse_ReferenceId(I64_MAX + 1n).ok, false, "i64 overflow is rejected");

  const sdkRequest = {
    id: parsedMin.value,
    payload: { tag: "Message", value: 'Hello, "Scatto" ↔ SDK\n🚀' },
    count: -2147483648,
    ratio: 1.5,
    bytes: new Uint8Array([0x00, 0x22, 0xff]),
    note: null,
    labels: {
      alpha: [I64_MIN, I64_MAX],
      omega: [I64_UNSAFE],
    },
  };
  const expectedSdkWire = {
    bytes: "ACL/",
    count: -2147483648,
    id: "-9223372036854775808",
    labels: {
      alpha: ["-9223372036854775808", "9223372036854775807"],
      omega: ["9007199254740993"],
    },
    note: null,
    payload: { tag: "Message", value: 'Hello, "Scatto" ↔ SDK\n🚀' },
    ratio: 1.5,
  };

  const nativeReply = {
    id: REFERENCE_MAX,
    payload: { tag: "Message", value: 'risposta: π 🌍\nlinea "2"' },
    count: 2147483647,
    ratio: -0.125,
    bytes: new Uint8Array([0xde, 0xad, 0xbe, 0xef]),
    note: "opzionale ✔",
    labels: {
      beta: [I64_UNSAFE],
      zeta: [I64_MIN, I64_MAX],
    },
  };
  const expectedNativeReplyWire = {
    bytes: "3q2+7w==",
    count: 2147483647,
    id: "9223372036854775806",
    labels: {
      beta: ["9007199254740993"],
      zeta: ["-9223372036854775808", "9223372036854775807"],
    },
    note: "opzionale ✔",
    payload: { tag: "Message", value: 'risposta: π 🌍\nlinea "2"' },
    ratio: -0.125,
  };

  const scattoRequest = {
    id: REFERENCE_MAX,
    payload: { tag: "Empty" },
    count: 2147483647,
    ratio: 2.25,
    bytes: new Uint8Array([0x00, 0x01, 0x02]),
    note: "from Scatto",
    labels: { single: [I64_UNSAFE] },
  };
  const expectedScattoRequestWire = {
    bytes: "AAEC",
    count: 2147483647,
    id: "9223372036854775806",
    labels: { single: ["9007199254740993"] },
    note: "from Scatto",
    payload: { tag: "Empty" },
    ratio: 2.25,
  };

  const sdkResponseModel = {
    ...nativeReply,
    id: parsedMax.value,
  };
  let fetchCalls = 0;
  let sdkResponseRequestJson;
  const client = sdk.createClient({
    baseUrl,
    fetch: async (url, init) => {
      fetchCalls++;
      assert.equal(String(url), "http://127.0.0.1/api/v1/exchange");
      assert.equal(init.method, "POST");
      assert.equal(new Headers(init.headers).get("content-type"), "application/json");
      assert.equal(init.redirect, "manual");
      assert.equal(init.credentials, "omit");
      assert.equal(typeof init.body, "string");
      const requestJson = parseJson(init.body, "SDK request");

      if (fetchCalls === 1) {
        assert.deepEqual(requestJson, expectedSdkWire, "actual SDK POST wire request");
        assert.equal(init.body, JSON.stringify(expectedSdkWire), "SDK uses canonical compact JSON");
        const replyText = invokeScatto(scatto, "reply", init.body);
        const replyJson = parseJson(replyText, "Scatto reply");
        checkEnvelope(replyJson, expectedNativeReplyWire, "native reply wire value");
        // BE-08 responses may add fields unknown to an older generated client.
        replyJson.futureRecordField = { revision: 2 };
        replyJson.payload.futurePayloadField = true;
        return response(JSON.stringify(replyJson));
      }

      if (fetchCalls === 2) {
        assert.deepEqual(requestJson, expectedNativeReplyWire, "SDK-serialized response-shaped value");
        assert.equal(init.body, JSON.stringify(expectedNativeReplyWire), "SDK response-shaped JSON is canonical");
        sdkResponseRequestJson = init.body;
        return response(invokeScatto(scatto, "request"));
      }
      fail(`unexpected SDK transport call ${fetchCalls}`);
    },
  });

  const sdkToScatto = await client.op_exchange({ body: sdkRequest });
  assert.equal(sdkToScatto.kind, "Http", "SDK request is accepted by Scatto");
  assert.equal(sdkToScatto.status, 200);
  checkEnvelope(sdkToScatto.body, nativeReply, "SDK decoded Scatto reply");
  assert.equal(Object.hasOwn(sdkToScatto.body, "futureRecordField"), false,
    "unknown response record member is ignored");
  assert.equal(Object.hasOwn(sdkToScatto.body.payload, "futurePayloadField"), false,
    "unknown enum payload member is ignored");

  const scattoWireText = invokeScatto(scatto, "request");
  const scattoWire = parseJson(scattoWireText, "Scatto-produced request");
  assert.deepEqual(scattoWire, expectedScattoRequestWire, "native Scatto encoder wire request");
  const sdkToClient = await client.op_exchange({ body: sdkResponseModel });
  assert.equal(sdkToClient.kind, "Http", "generated SDK decodes Scatto-produced JSON");
  assert.equal(sdkToClient.status, 200);
  checkEnvelope(sdkToClient.body, {
    ...scattoRequest,
    bytes: new Uint8Array([0x00, 0x01, 0x02]),
  }, "Scatto encoded response decoded by SDK");

  // The actual SDK encoder serializes a typed value to JSON; add future fields exactly
  // as an additive service response would and ask Scatto's typed service decoder to
  // consume the same UTF-8 bytes.
  assert.ok(sdkResponseRequestJson, "SDK response-shaped JSON was captured");
  const extendedResponse = parseJson(sdkResponseRequestJson, "SDK-serialized response model");
  extendedResponse.futureRecordField = { revision: 2 };
  extendedResponse.payload.futurePayloadField = true;
  const decodedMarker = invokeScatto(scatto, "decode-response", JSON.stringify(extendedResponse));
  assert.equal(decodedMarker, "scatto-response-ok", "Scatto accepts additive response fields");

  const nativeError = (kind, path) => `scatto-json-error\n${kind}\n${path}`;
  assert.equal(
    invokeScatto(scatto, "decode-request", JSON.stringify({
      ...expectedNativeReplyWire,
      payload: extendedResponse.payload,
    })),
    nativeError(3, "/payload/futurePayloadField"),
    "Scatto rejects unknown request enum members",
  );
  assert.equal(
    invokeScatto(scatto, "decode-request", JSON.stringify({ ...expectedNativeReplyWire, futureRecordField: true })),
    nativeError(3, "/futureRecordField"),
    "Scatto rejects unknown request record members",
  );
  assert.equal(
    invokeScatto(scatto, "decode-response", JSON.stringify({ ...extendedResponse, payload: { tag: "New" } })),
    nativeError(3, "/payload/tag"),
    "Scatto still rejects an unknown response enum tag",
  );
  assert.equal(
    invokeScatto(scatto, "decode-response", JSON.stringify({ ...extendedResponse, payload: { tag: "Empty", value: null } })),
    nativeError(3, "/payload/value"),
    "Scatto still rejects value on a nullary response variant",
  );
  assert.equal(
    invokeScatto(scatto, "decode-response", JSON.stringify({ ...extendedResponse, note: undefined })),
    nativeError(2, "/note"),
    "Scatto requires a nullable response field to be present",
  );
  for (const [id, errorKind] of [[42, 3], ["-0", 4], ["01", 4], ["9223372036854775807", 4], ["9223372036854775808", 4]]) {
    assert.equal(
      invokeScatto(scatto, "decode-response", JSON.stringify({ ...extendedResponse, id })),
      nativeError(errorKind, "/id"),
      `Scatto rejects malformed i64 ${id}`,
    );
  }
  assert.equal(
    invokeScatto(scatto, "decode-response", JSON.stringify(extendedResponse).replace('"futureRecordField":{"revision":2}', '"futureRecordField":{"x":0,"\\u0078":1}')),
    nativeError(6, "/futureRecordField/x"),
    "Scatto rejects duplicate members even inside an ignored subtree",
  );

  // Unknown fields remain forbidden when constructing a typed request in the SDK.
  const beforeInvalid = fetchCalls;
  const invalidRequest = await client.op_exchange({ body: { ...sdkRequest, unexpected: true } });
  assert.equal(invalidRequest.kind, "Input", "SDK request encoder rejects undeclared members");
  assert.equal(fetchCalls, beforeInvalid, "invalid SDK request never reaches transport");

  // Preserve exact integer validation despite JavaScript's Number rounding.
  const lexicalReply = (countToken) => {
    return JSON.stringify(expectedNativeReplyWire).replace('"count":2147483647', `"count":${countToken}`);
  };
  const lexical = async (countToken) => {
    const special = sdk.createClient({
      baseUrl,
      fetch: async () => response(lexicalReply(countToken)),
    });
    return special.op_exchange({ body: sdkRequest });
  };
  for (const [token, expected] of [["1.0", 1], ["1e3", 1000], ["0", 0], ["-0", -0]]) {
    const result = await lexical(token);
    assert.equal(result.kind, "Http", `exact i32 token ${token} is accepted`);
    if (Object.is(expected, -0)) assert.ok(Object.is(result.body.count, -0));
    else assert.equal(result.body.count, expected);
    assert.equal(invokeScatto(scatto, "decode-request", lexicalReply(token)), String(expected),
      `Scatto decodes the same mathematical i32 for ${token}`);
  }
  for (const token of ["1.00000000000000001", "1e-400", "2147483648"]) {
    assert.equal((await lexical(token)).kind, "Decode", `inexact i32 token ${token} is rejected`);
    assert.equal(invokeScatto(scatto, "decode-request", lexicalReply(token)), nativeError(4, "/count"),
      `Scatto rejects the same inexact i32 token ${token}`);
  }
  if (fetchCalls !== 2) fail(`expected two SDK transport calls, received ${fetchCalls}`);
  process.stdout.write("be08-interop-ok\n");
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
