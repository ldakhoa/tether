// Puts a simulator into a sandbox before its first program runs.
//
// Whoever boots the device gives it DYLD_INSERT_LIBRARIES with the path of this library, so macOS
// loads it into the device's launchd_sim before its main runs. There it applies a profile that was
// compiled on the Mac. launchd_sim starts everything else of the device, and a sandbox is
// inherited.
//
// The device hands the variables on to every program it starts, so the library is loaded into
// those too. In them it checks that they are in a sandbox, and ends them if not.
//
// Limits: a runtime has no compiler for profiles, and sandbox_apply_bytecode, which takes a
// compiled one, is not documented. When this library is missing, macOS says nothing and the
// device boots without a sandbox, so whoever boots it has to check it from outside afterwards
// (SimulatorSandboxCheck).

#include <arpa/inet.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

extern int sandbox_check(pid_t, const char *, int, ...);

static const char profileName[] = "TETHER_SIMULATOR_SANDBOX_COMPILED";
// "<IPv4 port> <IPv6 port> <path of a file>": try what the sandbox has to refuse and exit.
static const char testName[] = "TETHER_SIMULATOR_SANDBOX_TEST";

static void applyProfile(void) {
    const char *path = getenv(profileName);
    int (*apply)(const void *, size_t, const char *) = dlsym(RTLD_DEFAULT, "sandbox_apply_bytecode");
    int file = path ? open(path, O_RDONLY | O_NOFOLLOW) : -1;
    struct stat facts;
    if (!apply || file < 0 || fstat(file, &facts) != 0) _exit(79);
    if (!S_ISREG(facts.st_mode) || facts.st_uid != getuid() || (facts.st_mode & 077) != 0) _exit(80);
    if (facts.st_size <= 0 || facts.st_size > 1 << 22) _exit(80);
    char *bytes = malloc((size_t)facts.st_size);
    if (!bytes || read(file, bytes, (size_t)facts.st_size) != facts.st_size) _exit(81);
    close(file);
    if (apply(bytes, (size_t)facts.st_size, NULL) != 0) _exit(82);
    free(bytes);
}

// "refused" only for the answer a sandbox gives; any other failure says nothing about it.
static void say(const char *what, int code) {
    printf("%s=%s\n", what, code == EPERM ? "refused" : code == 0 ? "reached" : strerror(code));
}

static int readFile(const char *path) {
    int file = open(path, O_RDONLY);
    if (file < 0) return errno;
    char byte;
    int code = read(file, &byte, 1) == 1 ? 0 : errno;
    close(file);
    return code;
}

static int connectTo(const struct sockaddr *address) {
    int one = socket(address->sa_family, SOCK_STREAM, 0);
    if (one < 0) return errno == EPERM ? EIO : errno;
    int code = connect(one, address, address->sa_len) == 0 ? 0 : errno;
    close(one);
    return code;
}

static int startProgram(char *path) {
    char *arguments[] = {path, NULL}, *none[] = {NULL};
    pid_t child;
    int code = posix_spawn(&child, path, NULL, NULL, arguments, none);
    if (code == 0) waitpid(child, NULL, 0);
    return code;
}

// Writes, reads and removes a file of the device's own.
static const char *useOwnFile(void) {
    const char *home = getenv("HOME");
    char path[1024];
    if (!home || snprintf(path, sizeof path, "%s/tmp/tether-sandbox.XXXXXX", home) >= (int)sizeof path) return "no home folder";
    int file = mkstemp(path);
    if (file < 0) return strerror(errno);
    char byte = 0;
    int fine = write(file, "x", 1) == 1 && pread(file, &byte, 1, 0) == 1 && byte == 'x';
    close(file);
    return unlink(path) == 0 && fine ? "works" : "failed";
}

static void test(const char *words) {
    char *next = NULL, *path = NULL;
    long port = strtol(words, &next, 10);
    if (port <= 0 || port > 65535 || *next != ' ') _exit(83);
    long port6 = strtol(next + 1, &path, 10);
    if (port6 <= 0 || port6 > 65535 || *path != ' ') _exit(83);
    struct sockaddr_in ipv4 = {.sin_len = sizeof ipv4, .sin_family = AF_INET, .sin_port = htons((in_port_t)port)};
    ipv4.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    struct sockaddr_in6 ipv6 = {.sin6_len = sizeof ipv6, .sin6_family = AF_INET6, .sin6_port = htons((in_port_t)port6),
                                .sin6_addr = IN6ADDR_LOOPBACK_INIT};
    // Another way to write 127.0.0.1, which a rule about "localhost" alone lets through.
    struct sockaddr_in6 mapped = {.sin6_len = sizeof mapped, .sin6_family = AF_INET6, .sin6_port = htons((in_port_t)port)};
    mapped.sin6_addr.s6_addr[10] = mapped.sin6_addr.s6_addr[11] = 0xff;
    say("file", readFile(path + 1));
    say("port", connectTo((const struct sockaddr *)&ipv4));
    say("port6", connectTo((const struct sockaddr *)&ipv6));
    say("mapped", connectTo((const struct sockaddr *)&mapped));
    say("program", startProgram("/usr/bin/true"));
    printf("own=%s\n", useOwnFile());
    fflush(stdout);
    _exit(0);
}

__attribute__((constructor)) static void enter(void) {
    if (strcmp(getprogname(), "launchd_sim") == 0) return applyProfile();
    if (sandbox_check(getpid(), NULL, 0) != 1) _exit(78);
    const char *words = getenv(testName);
    if (words) test(words);
}
