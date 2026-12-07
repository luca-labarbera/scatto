#ifndef SCATTO_NATIVE_ABI_PROBE_H
#define SCATTO_NATIVE_ABI_PROBE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    uint8_t tag;
    uint8_t bytes[3];
    uint64_t handle;
    double reading;
    int32_t count;
} ProbeRequest;

typedef struct {
    int32_t status;
    uint8_t bytes[3];
    uint8_t tag;
    int64_t total;
    uint64_t handle;
    double reading;
} ProbeReply;

uint64_t scatto_probe_layout(uint32_t index);
ProbeReply scatto_probe_exchange(ProbeRequest request, int16_t bias,
                                uint64_t handle, float delta);

#ifdef SCATTO_PROBE_WRONG_SIGNATURE
typedef ProbeReply (*ProbeSignature)(ProbeRequest, int64_t, uint64_t, float);
#else
typedef ProbeReply (*ProbeSignature)(ProbeRequest, int16_t, uint64_t, float);
#endif

#ifdef __cplusplus
}
#define PROBE_ALIGNOF alignof
#else
#define PROBE_ALIGNOF _Alignof
#endif

static inline uint64_t probe_layout_value(uint32_t index) {
    static const uint64_t values[] = {
        sizeof(ProbeRequest), PROBE_ALIGNOF(ProbeRequest),
        offsetof(ProbeRequest, tag), offsetof(ProbeRequest, bytes),
        offsetof(ProbeRequest, handle), offsetof(ProbeRequest, reading),
        offsetof(ProbeRequest, count),
        sizeof(ProbeReply), PROBE_ALIGNOF(ProbeReply),
        offsetof(ProbeReply, status), offsetof(ProbeReply, bytes),
        offsetof(ProbeReply, tag), offsetof(ProbeReply, total),
        offsetof(ProbeReply, handle), offsetof(ProbeReply, reading),
    };
    return index < sizeof values / sizeof values[0] ? values[index] : UINT64_MAX;
}

#endif
