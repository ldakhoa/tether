#include "FleetFileOperations.h"

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <string.h>
#include <unistd.h>
#include <stdint.h>
#include <removefile.h>

// Some SDKs ship removefile.h without exposing it through Swift's Darwin module.
// Keep traversal anchored to the verified directory descriptor on every SDK.
int FleetRemoveContents(int directory) {
    return removefileat(directory, ".", (removefile_state_t)0, REMOVEFILE_RECURSIVE | REMOVEFILE_KEEP_PARENT);
}

// Use a separate directory cursor. A dup would share the original offset
// with concurrent admission checks and could hide unexpected files.
int FleetHasOnlyConfig(int directory) {
    int fd = openat(directory, ".", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (fd == -1) return 0;
    DIR *dir = fdopendir(fd);
    if (!dir) {
        close(fd);
        return 0;
    }
    int found = 0;
    for (;;) {
        errno = 0;
        struct dirent *entry = readdir(dir);
        if (!entry) {
            if (errno) found = 0;
            break;
        }
        const char *name = entry->d_name;
        if (!strcmp(name, ".") || !strcmp(name, "..")) continue;
        if (found || strcmp(name, "config.ini")) {
            found = 0;
            break;
        }
        found = 1;
    }
    closedir(dir);
    return found;
}
