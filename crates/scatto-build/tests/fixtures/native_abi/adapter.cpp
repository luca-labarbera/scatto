#include "probe.h"

#include <type_traits>

static_assert(std::is_same_v<decltype(&scatto_probe_exchange), ProbeSignature>,
              "native probe signature mismatch");
static_assert(std::is_standard_layout_v<ProbeRequest> &&
              std::is_trivially_copyable_v<ProbeRequest>);
static_assert(std::is_standard_layout_v<ProbeReply> &&
              std::is_trivially_copyable_v<ProbeReply>);

namespace {
ProbeReply exchange(ProbeRequest request, int16_t bias, uint64_t handle,
                    float delta) {
    int32_t status = request.tag != 3 ? 1 : (request.handle != handle ? 2 : 0);
    return {
        status,
        {request.bytes[2], request.bytes[0], request.bytes[1]},
        request.tag,
        static_cast<int64_t>(request.count) + bias,
        request.handle,
        request.reading + static_cast<double>(delta),
    };
}
}

extern "C" uint64_t scatto_probe_layout(uint32_t index) {
    return probe_layout_value(index);
}

extern "C" ProbeReply scatto_probe_exchange(ProbeRequest request, int16_t bias,
                                            uint64_t handle, float delta) {
    return exchange(request, bias, handle, delta);
}
