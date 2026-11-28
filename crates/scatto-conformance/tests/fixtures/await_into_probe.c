#include <stdint.h>
#include <stddef.h>

#define SCATTO_ROOT_MAGIC 0x53435452u
#define SCATTO_ROOT_VERSION 1u
#define SCATTO_ROOT_STRUCT 2u
#define SCATTO_ROOT_SCALAR 4u

#define SCATTO_TASK_READY 0
#define SCATTO_TASK_PENDING 1
#define SCATTO_TASK_FAILURE 3

struct root_descriptor {
    uint32_t magic;
    uint16_t version;
    uint16_t kind;
    uint32_t size;
    uint32_t align;
    uint32_t tag_offset;
    uint32_t field_count;
    uint32_t fields_offset;
    uint32_t variant_count;
    uint32_t variants_offset;
    uint32_t blob_size;
    uint8_t reserved[8];
};

struct field_record {
    uint32_t offset;
    uint32_t reserved;
    uint32_t nested_offset;
    uint32_t reserved_tail;
};

struct parent_root_blob {
    struct root_descriptor root;
    struct field_record fields[2];
    struct root_descriptor scalar;
};

static const struct parent_root_blob parent_root = {
    .root = {
        .magic = SCATTO_ROOT_MAGIC,
        .version = SCATTO_ROOT_VERSION,
        .kind = SCATTO_ROOT_STRUCT,
        .size = 16,
        .align = 8,
        .field_count = 2,
        .fields_offset = 48,
        .blob_size = 128,
    },
    .fields = {
        { .offset = 0, .nested_offset = 80 },
        { .offset = 8, .nested_offset = 80 },
    },
    .scalar = {
        .magic = SCATTO_ROOT_MAGIC,
        .version = SCATTO_ROOT_VERSION,
        .kind = SCATTO_ROOT_SCALAR,
        .size = 8,
        .align = 8,
        .blob_size = 128,
    },
};

struct parent_frame {
    int64_t child;
    int64_t result;
};

extern int64_t scatto_rt_task_new(
    size_t poll,
    const uint8_t *payload,
    size_t payload_size,
    size_t payload_align,
    size_t root_descriptor);
extern int32_t scatto_rt_task_await(
    int64_t handle,
    uint8_t *output,
    size_t result_offset,
    size_t result_size);
extern int32_t scatto_rt_task_await_into(
    int64_t child,
    size_t parent_result_offset,
    size_t result_size);

static int32_t child_poll(uint8_t *frame) {
    *(int64_t *)frame = 42;
    return SCATTO_TASK_READY;
}

static int32_t parent_poll(uint8_t *frame) {
    struct parent_frame *parent = (struct parent_frame *)frame;
    int32_t status = scatto_rt_task_await_into(
        parent->child,
        offsetof(struct parent_frame, result),
        sizeof(parent->result));
    if (status == SCATTO_TASK_PENDING) {
        return SCATTO_TASK_PENDING;
    }
    if (status != SCATTO_TASK_READY) {
        return SCATTO_TASK_FAILURE;
    }
    *(int64_t *)frame = parent->result;
    return SCATTO_TASK_READY;
}

int main(void) {
    uint8_t child_payload[8] = {0};
    int64_t child = scatto_rt_task_new(
        (size_t)(uintptr_t)child_poll,
        child_payload,
        sizeof(child_payload),
        8,
        0);
    if (child == 0) {
        return 2;
    }

    struct parent_frame parent_frame = {.child = child, .result = 0};
    int64_t parent = scatto_rt_task_new(
        (size_t)(uintptr_t)parent_poll,
        (const uint8_t *)&parent_frame,
        sizeof(parent_frame),
        8,
        (size_t)(uintptr_t)&parent_root);
    if (parent == 0) {
        return 3;
    }

    int64_t output = 0;
    int32_t status = scatto_rt_task_await(
        parent,
        (uint8_t *)&output,
        offsetof(struct parent_frame, child),
        sizeof(output));
    if (status != 0 || output != 42) {
        return 4;
    }
    if (scatto_rt_task_await(
            parent,
            (uint8_t *)&output,
            offsetof(struct parent_frame, child),
            sizeof(output)) != 1) {
        return 5;
    }
    return 0;
}
