# Machine schemas

Draft JSON Schema 2020-12, schema version 1. Both files validated as schemas during packaging, not validated against a working compiler. Runtime constraints beyond JSON Schema: span start <= end; path must stay in workspace; success false if any error; revisions bind edits; verified migration evidence must be real and current. Versioned CLI and MCP outputs use these contracts after M0/M5. Any schema change needs fixtures and compatibility policy.
