#include <stdint.h>
#include <string.h>

int64_t scatto_rt_task_new(
    uint64_t poll,
    const uint8_t *payload,
    uint64_t payload_size,
    uint64_t payload_align,
    uint64_t root_descriptor
);
int32_t scatto_rt_task_await(
    int64_t handle,
    uint8_t *output,
    uint64_t result_offset,
    uint64_t result_size
);

static int32_t polls;

static int32_t yield_twice_then_ready(uint8_t *frame) {
    if (polls < 2) {
        polls += 1;
        return 2;
    }
    int64_t value = 77;
    memcpy(frame, &value, sizeof(value));
    return 0;
}

int main(void) {
    uint8_t payload[8] = {0};
    int64_t handle = scatto_rt_task_new(
        (uint64_t)(uintptr_t)yield_twice_then_ready,
        payload,
        sizeof(payload),
        8,
        0
    );
    if (handle == 0) {
        return 10;
    }

    int64_t output = 0;
    int32_t status = scatto_rt_task_await(
        handle,
        (uint8_t *)&output,
        0,
        sizeof(output)
    );
    if (status != 0 || output != 77 || polls != 2) {
        return 11;
    }
    return 0;
}
