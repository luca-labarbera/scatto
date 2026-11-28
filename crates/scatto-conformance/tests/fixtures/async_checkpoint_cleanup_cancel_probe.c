#include <stdint.h>
#include <string.h>

#define SCATTO_TASK_READY 0
#define SCATTO_TASK_CANCELLED 5
#define SCATTO_CHECKPOINT_CANCELLED 2
#define SCATTO_RESUME_DONE UINT32_MAX
#define SCATTO_RESUME_REASON_CANCEL 3u
#define SCATTO_FS_RESULT_OK 1u
#define SCATTO_FS_HANDLE 42
#define SCATTO_FRAME_STATE_OFFSET 8
#define MAX_TASKS 4

typedef int32_t (*poll_fn)(uint8_t *);

struct task {
    int64_t handle;
    poll_fn poll;
    uint8_t *frame;
    uint64_t size;
    int used;
};

static struct task tasks[MAX_TASKS];
static int64_t next_handle = 1;
static uint8_t *active_frame;
static uint32_t checkpoint_calls;
static uint32_t open_calls;
static uint32_t close_calls;
static int close_saw_done;
static int close_handle;
static int32_t child_status;

static uint32_t read_u32(const uint8_t *bytes) {
    return (uint32_t)bytes[0]
        | ((uint32_t)bytes[1] << 8)
        | ((uint32_t)bytes[2] << 16)
        | ((uint32_t)bytes[3] << 24);
}

static struct task *find_task(int64_t handle) {
    for (int index = 0; index < MAX_TASKS; index += 1) {
        if (tasks[index].used && tasks[index].handle == handle) {
            return &tasks[index];
        }
    }
    return 0;
}

void scatto_rt_copy_bytes(uint8_t *destination, const uint8_t *source, uint64_t length) {
    memcpy(destination, source, (size_t)length);
}

void scatto_rt_roots_push(const uint8_t *entries, uint64_t count) {
    (void)entries;
    (void)count;
}

void scatto_rt_roots_pop(void) {
}

void scatto_rt_trap(uint32_t code) {
    (void)code;
    __builtin_trap();
}

uint8_t *scatto_rt_string_new(const uint8_t *data, uint64_t length) {
    if (data == 0 || length != 9) {
        return 0;
    }
    return (uint8_t *)(uintptr_t)0x1000;
}

void scatto_rt_fs_open(const uint8_t *path, uint8_t *output) {
    if (path != (const uint8_t *)(uintptr_t)0x1000 || output == 0) {
        checkpoint_calls = 0xffffffffu;
        return;
    }
    memset(output, 0, 16);
    open_calls += 1;
    *(uint32_t *)output = SCATTO_FS_RESULT_OK;
    *(int64_t *)(output + 8) = SCATTO_FS_HANDLE;
}

void scatto_rt_fs_read_chunk(int64_t file, uint64_t max_bytes, uint8_t *output) {
    if (file != SCATTO_FS_HANDLE || max_bytes != 1 || output == 0) {
        checkpoint_calls = 0xffffffffu;
        return;
    }
    memset(output, 0, 16);
    *(uint32_t *)output = SCATTO_FS_RESULT_OK;
}

void scatto_rt_fs_close_read(int64_t file) {
    close_calls += 1;
    close_handle = (int)file;
    close_saw_done = active_frame != 0
        && read_u32(active_frame + SCATTO_FRAME_STATE_OFFSET) == SCATTO_RESUME_DONE;
}

int32_t scatto_rt_task_checkpoint(void) {
    checkpoint_calls += 1;
    return SCATTO_CHECKPOINT_CANCELLED;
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
    if (payload_size < 16 || payload_size > 65536) {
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

    int slot = -1;
    for (int index = 0; index < MAX_TASKS; index += 1) {
        if (!tasks[index].used) {
            slot = index;
            break;
        }
    }
    if (slot < 0) {
        return -6;
    }
    if (next_handle == 1) {
        checkpoint_calls = 0;
        open_calls = 0;
        close_calls = 0;
        close_saw_done = 0;
        close_handle = 0;
        child_status = -1;
    }
    tasks[slot].handle = next_handle;
    tasks[slot].poll = (poll_fn)(uintptr_t)poll;
    tasks[slot].frame = (uint8_t *)(uintptr_t)payload;
    tasks[slot].size = payload_size;
    tasks[slot].used = 1;
    next_handle += 1;
    return tasks[slot].handle;
}

int32_t scatto_rt_task_await(
    int64_t handle,
    uint8_t *output,
    uint64_t result_offset,
    uint64_t result_size
) {
    struct task *task = find_task(handle);
    if (task == 0 || output != 0 || result_offset != 0 || result_size != 0) {
        return -7;
    }
    active_frame = task->frame;
    int32_t status = task->poll(task->frame);
    active_frame = 0;
    task->used = 0;
    return status;
}

int32_t scatto_rt_task_await_into(
    int64_t handle,
    uint64_t result_offset,
    uint64_t result_size
) {
    struct task *task = find_task(handle);
    if (task == 0 || result_offset == 0 || result_size == 0) {
        return -8;
    }
    active_frame = task->frame;
    child_status = task->poll(task->frame);
    active_frame = 0;
    task->used = 0;
    if (child_status != SCATTO_TASK_CANCELLED) {
        return -9;
    }
    if (read_u32(task->frame + SCATTO_FRAME_STATE_OFFSET) != SCATTO_RESUME_DONE) {
        return -10;
    }
    if (read_u32(task->frame + SCATTO_FRAME_STATE_OFFSET + 4) != SCATTO_RESUME_REASON_CANCEL) {
        return -11;
    }
    if (close_calls != 1 || close_handle != SCATTO_FS_HANDLE) {
        return -12;
    }
    if (close_saw_done) {
        return -13;
    }
    if (checkpoint_calls != 1 || open_calls != 1) {
        return -14;
    }
    return SCATTO_TASK_READY;
}
