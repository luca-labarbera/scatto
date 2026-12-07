#include "probe.h"

#include <inttypes.h>
#include <stdio.h>
#include <string.h>

static int verify_layout(void) {
    static const char *const fields[] = {
        "request.size", "request.align", "request.tag", "request.bytes",
        "request.handle", "request.reading", "request.count",
        "reply.size", "reply.align", "reply.status", "reply.bytes",
        "reply.tag", "reply.total", "reply.handle", "reply.reading",
    };
    for (uint32_t index = 0; index < sizeof fields / sizeof fields[0]; index++) {
        const uint64_t expected = probe_layout_value(index);
        const uint64_t actual = scatto_probe_layout(index);
        if (actual != expected) {
            fprintf(stderr, "%s: expected %" PRIu64 ", got %" PRIu64 "\n",
                    fields[index], expected, actual);
            return 0;
        }
    }
    return 1;
}

int main(void) {
    // This scalar-only check completes before a structured argument can cross
    // the boundary, including in the deliberately mismatched fixture.
    if (!verify_layout()) {
        return 1;
    }

    const uint64_t handle = UINT64_C(0xfedcba9876543210);
    ProbeRequest request = {
        .tag = 3,
        .bytes = {0, 0x80, 0xff},
        .handle = handle,
        .reading = -8.5,
        .count = -INT32_C(2147483600),
    };
    const ProbeReply reply = scatto_probe_exchange(request, -101, handle, 0.125f);
    const uint8_t expected_bytes[] = {0xff, 0, 0x80};
    if (reply.status != 0 || reply.tag != request.tag || reply.handle != handle ||
        reply.total != -INT64_C(2147483701) || reply.reading != -8.375 ||
        memcmp(reply.bytes, expected_bytes, sizeof expected_bytes) != 0) {
        fprintf(stderr, "native probe returned incorrect values\n");
        return 2;
    }
    if (scatto_probe_exchange(request, -101, handle - 1, 0.125f).status != 2) {
        fprintf(stderr, "native probe returned incorrect handle status\n");
        return 2;
    }
    request.tag = 255;
    if (scatto_probe_exchange(request, -101, handle, 0.125f).status != 1) {
        fprintf(stderr, "native probe returned incorrect tag status\n");
        return 2;
    }
    puts("native probe layout and calls verified");
    return 0;
}
