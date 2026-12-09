#define _POSIX_C_SOURCE 200809L
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#ifdef PROCESS_BRIDGE_TEST_DIR
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <time.h>
#include <unistd.h>
#endif

#define IDL_SHA256 "a0d23fb56ff078f8b5bef9bf52963e979660056e1e39160a0223526ffe853b05"
#define MAX_FRAME 1048576u

static char frame[MAX_FRAME + 1];
extern char **environ;

static int read_frame(void) {
    unsigned char header[4];
    if (fread(header, 1, sizeof(header), stdin) != sizeof(header)) {
        return 0;
    }
    uint32_t length = ((uint32_t)header[0] << 24) | ((uint32_t)header[1] << 16)
                      | ((uint32_t)header[2] << 8) | header[3];
    if (length == 0 || length > MAX_FRAME || fread(frame, 1, length, stdin) != length) {
        return 0;
    }
    frame[length] = '\0';
    return 1;
}

static int write_length(uint32_t length) {
    unsigned char header[] = {length >> 24, length >> 16, length >> 8, length};
    return fwrite(header, 1, sizeof(header), stdout) == sizeof(header);
}

static int write_frame(const char *json) {
    size_t length = strlen(json);
    return write_length((uint32_t)length)
           && fwrite(json, 1, length, stdout) == length
           && fflush(stdout) == 0;
}

/* Fixture only. The client writes compact JSON. Check the known envelope and
 * the exact typed request without a build-time JSON dependency. */
static const char *selected_method(void) {
    const char *methods[] = {
        "transform",
#ifdef PROCESS_BRIDGE_TEST_DIR
        "malformed", "oversized", "polluted", "wrong_hash", "stderr_limit",
        "remote", "exit", "timeout", "cancel", "reap_timeout", "reap_cancel",
#endif
    };
    for (size_t i = 0; i < sizeof(methods) / sizeof(methods[0]); ++i) {
        char field[64];
        snprintf(field, sizeof(field), "\"methods\":[\"%s\"]", methods[i]);
        if (strstr(frame, field)) {
            return methods[i];
        }
    }
    return NULL;
}

#ifdef PROCESS_BRIDGE_TEST_DIR
static void sleep_for(struct timespec delay) {
    while (nanosleep(&delay, &delay) == -1 && errno == EINTR) {
    }
}

/* The direct worker writes its PID. Its own child holds a kernel lock until
 * exit so a later call can distinguish process-group cleanup from killing
 * only the direct worker, even on systems that briefly keep orphan zombies. */
static int wait_for_termination(const char *pid_path, const char *lock_path) {
    int lock_fd = open(lock_path, O_WRONLY | O_CREAT | O_EXCL, 0600);
    int readiness[2];
    if (lock_fd == -1 || pipe(readiness) == -1) {
        return 31;
    }
    pid_t child = fork();
    if (child == -1) {
        return 32;
    }
    if (child == 0) {
        close(readiness[0]);
        struct flock lock = {.l_type = F_WRLCK, .l_whence = SEEK_SET};
        if (fcntl(lock_fd, F_SETLK, &lock) == -1 || write(readiness[1], "x", 1) != 1) {
            _exit(33);
        }
        close(readiness[1]);
        sleep_for((struct timespec){12, 0});
        _exit(34);
    }
    close(lock_fd);
    close(readiness[1]);
    char ready;
    if (read(readiness[0], &ready, 1) != 1) {
        return 35;
    }
    close(readiness[0]);
    FILE *marker = fopen(pid_path, "w");
    if (marker == NULL) {
        return 36;
    }
    fprintf(marker, "%ld\n", (long)getpid());
    if (fclose(marker) != 0) {
        return 37;
    }
    sleep_for((struct timespec){12, 0});
    return 38;
}

static int check_reaped(const char *pid_path, const char *lock_path) {
    FILE *marker = fopen(pid_path, "r");
    if (marker == NULL) {
        return 41;
    }
    long pid;
    int parsed = fscanf(marker, "%ld", &pid);
    fclose(marker);
    if (parsed != 1 || pid <= 1 || kill((pid_t)pid, 0) == 0 || errno != ESRCH) {
        return 42;
    }
    int lock_fd = open(lock_path, O_WRONLY);
    if (lock_fd == -1) {
        return 43;
    }
    for (int attempt = 0; attempt < 20; ++attempt) {
        struct flock lock = {.l_type = F_WRLCK, .l_whence = SEEK_SET};
        if (fcntl(lock_fd, F_GETLK, &lock) == -1) {
            break;
        }
        if (lock.l_type == F_UNLCK) {
            close(lock_fd);
            return write_frame("{\"kind\":\"result\",\"id\":\"1\",\"ok\":true,\"value\":null}") ? 0 : 44;
        }
        sleep_for((struct timespec){0, 10000000});
    }
    close(lock_fd);
    return 45;
}
#endif

int main(int argc, char **argv) {
    (void)argv;
    if (argc != 1 || environ[0] != NULL || !read_frame()
        || !strstr(frame, "\"kind\":\"hello\"") || !strstr(frame, "\"version\":1")
        || !strstr(frame, "\"idl_sha256\":\"" IDL_SHA256 "\"")
        || !strstr(frame, "\"max_frame\":1048576")) {
        return 10;
    }
    const char *method = selected_method();
    if (method == NULL) {
        return 11;
    }
    const char *digest = IDL_SHA256;
#ifdef PROCESS_BRIDGE_TEST_DIR
    if (strcmp(method, "wrong_hash") == 0) {
        digest = "0000000000000000000000000000000000000000000000000000000000000000";
    }
#endif
    char acknowledgement[256];
    snprintf(acknowledgement, sizeof(acknowledgement),
             "{\"kind\":\"hello_ack\",\"version\":1,\"idl_sha256\":\"%s\","
             "\"methods\":[\"%s\"],\"max_frame\":512}", digest, method);
    if (!write_frame(acknowledgement)) {
        return 12;
    }
#ifdef PROCESS_BRIDGE_TEST_DIR
    if (strcmp(method, "wrong_hash") == 0) {
        return 0;
    }
#endif
    char method_field[64];
    snprintf(method_field, sizeof(method_field), "\"method\":\"%s\"", method);
    if (!read_frame() || !strstr(frame, "\"kind\":\"call\"") || !strstr(frame, "\"id\":\"1\"")
        || !strstr(frame, method_field) || !strstr(frame, "\"timeout_ms\":")) {
        return 13;
    }

    if (strcmp(method, "transform") == 0) {
        if (!strstr(frame, "\"params\":{\"value\":\"9007199254740993\"}")) {
            return 14;
        }
        return write_frame("{\"kind\":\"result\",\"id\":\"1\",\"ok\":true,"
                           "\"value\":{\"value\":\"9007199254740994\"}}") ? 0 : 15;
    }
#ifdef PROCESS_BRIDGE_TEST_DIR
    if (strcmp(method, "malformed") == 0) {
        return write_frame("{") ? 0 : 21;
    }
    if (strcmp(method, "oversized") == 0) {
        return write_length(513) && fflush(stdout) == 0 ? 0 : 22;
    }
    if (strcmp(method, "polluted") == 0) {
        return write_frame("{\"kind\":\"result\",\"id\":\"1\",\"ok\":true,\"value\":null}")
               && fputs("extra stdout\n", stdout) >= 0 && fflush(stdout) == 0 ? 0 : 23;
    }
    if (strcmp(method, "stderr_limit") == 0) {
        char diagnostics[65537];
        memset(diagnostics, 'x', sizeof(diagnostics));
        if (fwrite(diagnostics, 1, sizeof(diagnostics), stderr) != sizeof(diagnostics)
            || fflush(stderr) != 0) {
            return 24;
        }
        return write_frame("{\"kind\":\"result\",\"id\":\"1\",\"ok\":true,\"value\":null}") ? 0 : 25;
    }
    if (strcmp(method, "remote") == 0) {
        return write_frame("{\"kind\":\"result\",\"id\":\"1\",\"ok\":false,"
                           "\"error\":{\"code\":\"bad-input\",\"message\":\"request rejected\","
                           "\"retryable\":false}}") ? 0 : 26;
    }
    if (strcmp(method, "exit") == 0) {
        return 17;
    }
    if (strcmp(method, "timeout") == 0) {
        return wait_for_termination(PROCESS_BRIDGE_TEST_DIR "/timeout.pid",
                                    PROCESS_BRIDGE_TEST_DIR "/timeout.lock");
    }
    if (strcmp(method, "cancel") == 0) {
        return wait_for_termination(PROCESS_BRIDGE_TEST_DIR "/cancel.pid",
                                    PROCESS_BRIDGE_TEST_DIR "/cancel.lock");
    }
    if (strcmp(method, "reap_timeout") == 0) {
        return check_reaped(PROCESS_BRIDGE_TEST_DIR "/timeout.pid",
                            PROCESS_BRIDGE_TEST_DIR "/timeout.lock");
    }
    if (strcmp(method, "reap_cancel") == 0) {
        return check_reaped(PROCESS_BRIDGE_TEST_DIR "/cancel.pid",
                            PROCESS_BRIDGE_TEST_DIR "/cancel.lock");
    }
#endif
    return 16;
}
