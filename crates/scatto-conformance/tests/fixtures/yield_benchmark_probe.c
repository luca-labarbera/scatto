#define _POSIX_C_SOURCE 200809L

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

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

static uint32_t yields_remaining;
static uint32_t polls;

static int32_t poll(uint8_t *frame) {
    polls += 1;
    if (yields_remaining != 0) {
        yields_remaining -= 1;
        return 2;
    }
    int64_t value = 7;
    memcpy(frame, &value, sizeof(value));
    return 0;
}

static int32_t run_once(uint32_t yields) {
    uint8_t payload[8] = {0};
    int64_t output = 0;
    yields_remaining = yields;
    polls = 0;
    int64_t handle = scatto_rt_task_new(
        (uint64_t)(uintptr_t)poll,
        payload,
        sizeof(payload),
        8,
        0
    );
    if (handle == 0) {
        return 10;
    }
    int32_t status = scatto_rt_task_await(
        handle,
        (uint8_t *)&output,
        0,
        sizeof(output)
    );
    if (status != 0 || output != 7 || polls != yields + 1) {
        return 11;
    }
    return 0;
}

static double now_ns(void) {
    struct timespec timestamp;
    clock_gettime(CLOCK_MONOTONIC, &timestamp);
    return (double)timestamp.tv_sec * 1000000000.0 + (double)timestamp.tv_nsec;
}

static int compare_double(const void *left, const void *right) {
    double a = *(const double *)left;
    double b = *(const double *)right;
    return (a > b) - (a < b);
}

int main(void) {
    static const uint32_t yields[] = {0, 1, 2, 4};
    static const size_t samples = 20;
    static const size_t tasks_per_sample = 10000;

    for (size_t mode = 0; mode < sizeof(yields) / sizeof(yields[0]); mode += 1) {
        for (size_t warmup = 0; warmup < 3; warmup += 1) {
            for (size_t task = 0; task < tasks_per_sample; task += 1) {
                int32_t result = run_once(yields[mode]);
                if (result != 0) {
                    return result;
                }
            }
        }

        double timings[20];
        for (size_t sample = 0; sample < samples; sample += 1) {
            double start = now_ns();
            for (size_t task = 0; task < tasks_per_sample; task += 1) {
                int32_t result = run_once(yields[mode]);
                if (result != 0) {
                    return result;
                }
            }
            timings[sample] = (now_ns() - start) / (double)tasks_per_sample;
        }
        qsort(timings, samples, sizeof(timings[0]), compare_double);
        double median = timings[(samples - 1) / 2];
        size_t p95_index = (size_t)((double)samples * 0.95);
        if (p95_index >= samples) {
            p95_index = samples - 1;
        }
        printf(
            "yields=%u samples=%zu tasks_per_sample=%zu median_ns=%.2f p95_ns=%.2f\n",
            yields[mode],
            samples,
            tasks_per_sample,
            median,
            timings[p95_index]
        );
    }
    return 0;
}
