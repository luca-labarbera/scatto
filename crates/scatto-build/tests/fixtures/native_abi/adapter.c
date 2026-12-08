#include "probe.h"

_Static_assert(_Generic(&scatto_probe_exchange, ProbeSignature: 1, default: 0),
               "native probe signature mismatch");

uint64_t scatto_probe_layout(uint32_t index) {
    return probe_layout_value(index);
}

ProbeReply scatto_probe_exchange(ProbeRequest request, int16_t bias,
                                uint64_t handle, float delta) {
    ProbeReply result = {
        .status = request.tag != 3 ? 1 : (request.handle != handle ? 2 : 0),
        .bytes = {request.bytes[2], request.bytes[0], request.bytes[1]},
        .tag = request.tag,
        .total = (int64_t)request.count + bias,
        .handle = request.handle,
        .reading = request.reading + (double)delta,
    };
    return result;
}
