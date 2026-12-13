#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

int main(int argc, char **argv) {
    if (argc != 3 || strlen(argv[1]) != 64 || getchar() != EOF ||
        getenv("PROCESS_BRIDGE_FIXTURE_SECRET") != NULL ||
        getenv("SCATTO_FS_WRITE_ROOT_COUNT") != NULL) {
        return 2;
    }
    FILE *request = fopen("request.json", "r");
    char input[256];
    if (request == NULL || fgets(input, sizeof(input), request) == NULL) {
        return 3;
    }
    fclose(request);
    if (strcmp(argv[2], "inspect") == 0) {
        if (strstr(input, "missing")) {
            puts("{\"tag\":\"Ok\",\"value\":{\"decision\":null,\"sequence\":null}}");
        } else if (strstr(input, "unknown")) {
            puts("{\"tag\":\"Ok\",\"value\":{\"decision\":{\"tag\":\"Detailed\",\"value\":{\"tag\":\"Other\"}},\"note\":null,\"sequence\":null}}");
        } else {
            puts("{\"tag\":\"Ok\",\"value\":{\"decision\":{\"tag\":\"Skipped\",\"value\":null},\"note\":null,\"sequence\":null}}");
        }
        return 0;
    }
    if (strstr(input, "hang")) {
        struct timespec delay = {10, 0};
        while (nanosleep(&delay, &delay) == -1 && errno == EINTR) {}
    } else if (strstr(input, "stderr")) {
        for (size_t byte = 0; byte <= (64u << 10); ++byte) {
            fputc('e', stderr);
        }
    } else if (strstr(input, "stdout")) {
        for (size_t byte = 0; byte <= (1u << 20) + 1; ++byte) {
            fputc('o', stdout);
        }
    } else if (strstr(input, "crash")) {
        abort();
    } else if (strstr(input, "i32-fraction")) {
        puts("{\"tag\":\"Ok\",\"value\":{\"value\":\"1\",\"label\":\"a\",\"offset\":1.00000000001}}");
    } else if (strstr(input, "leading-zero")) {
        puts("{\"tag\":\"Ok\",\"value\":{\"value\":\"01\",\"label\":\"valid\",\"offset\":0}}");
    } else if (strstr(input, "duplicate")) {
        puts("{\"tag\":\"Ok\",\"value\":{\"value\":\"1\",\"label\":\"a\",\"label\":\"b\",\"offset\":0}}");
    } else if (strstr(input, "surrogate")) {
        puts("{\"tag\":\"Ok\",\"value\":{\"value\":\"1\",\"label\":\"\\uD800\",\"offset\":0}}");
    } else if (strstr(input, "unknown-code")) {
        puts("{\"tag\":\"Err\",\"value\":{\"code\":\"Unknown\",\"message\":\"x\",\"retryable\":true}}");
    } else if (strstr(input, "extra")) {
        puts("{\"tag\":\"Ok\",\"value\":{\"value\":\"1\",\"label\":\"a\",\"offset\":214748364700e-2}}");
        puts("a log written to stdout");
    } else {
        puts("{\"tag\":\"Ok\",\"value\":{\"value\":\"1\",\"label\":\"a\",\"offset\":214748364700e-2}}");
    }
    return 0;
}
