#include <stdint.h>
#include <string.h>

#define SCATTO_TASK_READY 0
#define SCATTO_TASK_YIELD 2
#define SCATTO_RESUME_DONE UINT32_MAX
#define SCATTO_RESUME_REASON_BUDGET 2u

typedef int32_t (*poll_fn)(uint8_t *);

static uint8_t frame[65536];
static uint32_t checkpoint_calls;

static uint32_t read_u32(const uint8_t *bytes) {
    return (uint32_t)bytes[0]
        | ((uint32_t)bytes[1] << 8)
        | ((uint32_t)bytes[2] << 16)
        | ((uint32_t)bytes[3] << 24);
}

void scatto_rt_copy_bytes(uint8_t *destination, const uint8_t *source, uint64_t length) {
    memcpy(destination, source, (size_t)length);
}

int32_t scatto_rt_task_checkpoint(void) {
    checkpoint_calls += 1;
    return checkpoint_calls == 1 ? 1 : 0;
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
    if (read_u32(payload) != 0 || read_u32(payload + 4) != 0) {
        return -4;
    }
    if (read_u32((const uint8_t *)(uintptr_t)root_descriptor + 8) != payload_size
        || read_u32((const uint8_t *)(uintptr_t)root_descriptor + 12) != payload_align) {
        return -5;
    }

    checkpoint_calls = 0;
    memcpy(frame, payload, (size_t)payload_size);
    if (((poll_fn)(uintptr_t)poll)(frame) != SCATTO_TASK_YIELD) {
        return -6;
    }
    if (read_u32(frame) == 0 || read_u32(frame) == SCATTO_RESUME_DONE) {
        return -7;
    }
    if (read_u32(frame + 4) != SCATTO_RESUME_REASON_BUDGET) {
        return -8;
    }
    if (checkpoint_calls != 1) {
        return -9;
    }
    if (((poll_fn)(uintptr_t)poll)(frame) != SCATTO_TASK_READY) {
        return -10;
    }
    if (read_u32(frame) != SCATTO_RESUME_DONE) {
        return -11;
    }
    if (read_u32(frame + 4) != SCATTO_RESUME_REASON_BUDGET) {
        return -12;
    }
    if (checkpoint_calls != 3) {
        return -13;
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
