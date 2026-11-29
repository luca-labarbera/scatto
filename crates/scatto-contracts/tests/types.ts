import { createClient, parse_ProjectId, type Result_getProject } from "./sdk";

const client = createClient({ baseUrl: "http://127.0.0.1", fetch });
const id = parse_ProjectId(1n);

if (id.ok) {
  void client.op_getProject({ path: { id: id.value } }, { bearerToken: "test" });
  // @ts-expect-error Protected operations require an explicit bearer token.
  void client.op_getProject({ path: { id: id.value } });
}
// @ts-expect-error Nominal scalars require validation.
void client.op_getProject({ path: { id: 1n } }, { bearerToken: "test" });
// @ts-expect-error Nullable record fields must still be present.
void client.op_createProject({ body: { title: "New" } }, { bearerToken: "test" });

export function title(result: Result_getProject): string | undefined {
  if (result.kind === "Http" && result.status === 200) return result.body.title;
  return undefined;
}
