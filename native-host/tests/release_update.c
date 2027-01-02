// Stop at the write itself. A reader of a pipe can be too late even for the first start.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

ssize_t write(int fd, const void *bytes, size_t size) {
    ssize_t (*original)(int, const void *, size_t) = dlsym(RTLD_NEXT, "write");
    ssize_t written = original(fd, bytes, size);
    if (fd == STDOUT_FILENO && written > 0) {
        const char *step = getenv("KILL_UPDATE_AFTER");
        if (step && memmem(bytes, written, step, strlen(step)) && getpgrp() == getsid(0))
            kill(0, SIGKILL);
    }
    return written;
}
