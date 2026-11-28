#include <stdint.h>
#include <string.h>

typedef int32_t (*poll_fn)(uint8_t *);

static uint8_t frame[65536];

static uint32_t read_u32(const uint8_t *bytes) {
    return (uint32_t)bytes[0]
        | ((uint32_t)bytes[1] << 8)
        | ((uint32_t)bytes[2] << 16)
        | ((uint32_t)bytes[3] << 24);
}

void scatto_rt_copy_bytes(uint8_t *destination, const uint8_t *source, uint64_t length) {
    memcpy(destination, source, (size_t)length);
}

int64_t scatto_rt_task_new(
    uint64_t poll,
    const uint8_t *payload,
    uint64_t payload_size,
    uint64_t payload_align,
    uint64_t root_descriptor
) {
    if (poll == 0 || payload == 0 || root_descriptor == 0) {
        return -1;
    }
    if (payload_size < 16 || payload_size > sizeof(frame)) {
        return -2;
    }
    if (payload_align < 8 || (payload_align & (payload_align - 1)) != 0) {
        return -3;
    }
    for (uint64_t index = 0; index < 16; index += 1) {
        if (payload[index] != 0) {
            return -4;
        }
    }

    const uint8_t *descriptor = (const uint8_t *)(uintptr_t)root_descriptor;
    if (read_u32(descriptor) != 0x53435452u
        || read_u32(descriptor + 8) != payload_size
        || read_u32(descriptor + 12) != payload_align
        || (uint16_t)(descriptor[6] | (descriptor[7] << 8)) != 2) {
        return -5;
    }

    memcpy(frame, payload, (size_t)payload_size);
    if (((poll_fn)(uintptr_t)poll)(frame) != 0) {
        return -6;
    }
    if (((poll_fn)(uintptr_t)poll)(frame) != 3) {
        return -7;
    }
    return 7;
}

int32_t scatto_rt_task_await(
    int64_t handle,
    uint8_t *output,
    uint64_t result_offset,
    uint64_t result_size
) {
    if (handle != 7 || output != 0 || result_offset != 0 || result_size != 0) {
        return -7;
    }
    return 0;
}
