#define _GNU_SOURCE
#include <poll.h>
#include <pthread.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <sys/un.h>
#include <unistd.h>

_Static_assert(SYS_pidfd_open == 434, "fixture requires the Linux x86_64 pidfd ABI");
_Static_assert(_SC_PAGESIZE == 30, "fixture requires the Linux x86_64 page-size query ABI");
_Static_assert(sizeof(struct pollfd) == 8 && offsetof(struct pollfd, events) == 4 &&
               offsetof(struct pollfd, revents) == 6 && POLLIN == 1, "poll ABI differs");

struct settings { char path[108]; int dumpable; char *mutable_argument; };

static void *serve(void *argument) {
    const struct settings *settings = argument;
    if (prctl(PR_SET_DUMPABLE, settings->dumpable) != 0 ||
        prctl(PR_GET_DUMPABLE) != settings->dumpable)
        _exit(2);
    const char *next_name = getenv("LINUX_IDENTITY_NEXT_COMM");
    if (next_name && prctl(PR_SET_NAME, "identity-peer") != 0)
        _exit(2);
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    struct sockaddr_un address = { .sun_family = AF_UNIX };
    size_t length = strlen(settings->path);
    if (fd < 0 || length >= sizeof(address.sun_path))
        _exit(3);
    memcpy(address.sun_path, settings->path, length + 1);
    if (connect(fd, (struct sockaddr *)&address, sizeof(address)) != 0)
        _exit(4);
    char command;
    for (;;) {
        if (read(STDIN_FILENO, &command, 1) != 1)
            _exit(5);
        if (command == 'x')
            break;
        if (command == 'n') {
            if (!next_name || prctl(PR_SET_NAME, next_name) != 0)
                _exit(5);
            if (write(fd, &command, 1) != 1)
                _exit(6);
            continue;
        }
        if (command == 'z') {
            if (!settings->mutable_argument)
                _exit(5);
            memset(settings->mutable_argument, 0, strlen(settings->mutable_argument));
            if (write(fd, &command, 1) != 1)
                _exit(6);
            continue;
        }
        char *mutable = command == 'm' ? settings->mutable_argument : NULL;
        if (!mutable)
            _exit(5);
        unsigned char *argument = (unsigned char *)mutable;
        while (*argument && *argument != 0x80)
            argument++;
        if (*argument != 0x80)
            _exit(5);
        *argument = 0x81;
        if (write(fd, &command, 1) != 1)
            _exit(6);
    }
    if (close(fd) != 0)
        _exit(6);
    _exit(0);
}

int main(int argc, char **argv) {
    const char *path = getenv("LINUX_IDENTITY_ARGV_SOCKET");
    const char *dumpable = getenv("LINUX_IDENTITY_DUMPABLE");
    const char *leader_exit = getenv("LINUX_IDENTITY_LEADER_EXIT");
    if (argc < 1 || !path || !dumpable || !leader_exit ||
        (strcmp(dumpable, "0") && strcmp(dumpable, "1")) ||
        (strcmp(leader_exit, "0") && strcmp(leader_exit, "1")))
        return 7;
    static struct settings settings;
    size_t length = strlen(path);
    if (length >= sizeof(settings.path))
        return 10;
    memcpy(settings.path, path, length + 1);
    settings.dumpable = dumpable[0] - '0';
    settings.mutable_argument = argv[0];
    if (leader_exit[0] == '1') {
        pthread_t worker;
        if (pthread_create(&worker, NULL, serve, &settings) != 0)
            return 8;
        pthread_exit(NULL);
    }
    serve(&settings);
}
