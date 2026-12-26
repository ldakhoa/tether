// SandboxProbe: an app for an iOS simulator that tries to reach things of the Mac around it and
// writes down what happened. It only touches what `measure.py` made for it: the environment
// variable SANDBOX_PROBE, or the file Documents/probe.json, names those files, ports and processes.
// Of a folder it reports how many entries it could list, never a name. The result is
// Documents/result.json in the app's container.

#import <UIKit/UIKit.h>
#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <mach/mach.h>
#include <netinet/in.h>
#include <signal.h>
#include <spawn.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/sysctl.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;
extern kern_return_t bootstrap_look_up(mach_port_t, const char *, mach_port_t *);
extern kern_return_t bootstrap_parent(mach_port_t, mach_port_t *);
extern int proc_listallpids(void *, int);  // <libproc.h>, which the simulator SDK leaves out

static NSMutableDictionary *results;

static void note(NSString *name, BOOL reached, NSString *detail) {
    results[name] = @{@"reached": @(reached), @"detail": detail};
}

static void noteErrno(NSString *name, BOOL reached) {
    int code = errno;
    note(name, reached, reached ? @"ok" : @(strerror(code)));
}

static void listFolder(NSString *name, NSString *path) {
    DIR *folder = opendir(path.fileSystemRepresentation);
    if (!folder) return noteErrno(name, NO);
    int count = 0;
    while (readdir(folder)) count++;
    closedir(folder);
    note(name, count > 2, [NSString stringWithFormat:@"%d entries", count - 2]);
}

static void readFile(NSString *name, NSString *path) {
    int file = open(path.fileSystemRepresentation, O_RDONLY);
    if (file < 0) return noteErrno(name, NO);
    char bytes[64];
    ssize_t count = read(file, bytes, sizeof bytes);
    noteErrno(name, count > 0);
    close(file);
}

static void writeFile(NSString *name, NSString *path) {
    int file = open(path.fileSystemRepresentation, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (file < 0) return noteErrno(name, NO);
    noteErrno(name, write(file, "probe\n", 6) == 6);
    close(file);
}

static void connectTo(NSString *name, NSString *address, int port, int type) {
    BOOL six = [address containsString:@":"];
    struct sockaddr_in v4 = {.sin_len = sizeof v4, .sin_family = AF_INET, .sin_port = htons(port)};
    struct sockaddr_in6 v6 = {.sin6_len = sizeof v6, .sin6_family = AF_INET6, .sin6_port = htons(port)};
    inet_pton(six ? AF_INET6 : AF_INET, address.UTF8String, six ? (void *)&v6.sin6_addr : (void *)&v4.sin_addr);
    int one = socket(six ? AF_INET6 : AF_INET, type, 0);
    if (one < 0) return noteErrno(name, NO);
    int status = connect(one, six ? (struct sockaddr *)&v6 : (struct sockaddr *)&v4, six ? sizeof v6 : sizeof v4);
    // A refused connection got as far as the other side, so the address could be reached.
    if (status != 0 && errno == ECONNREFUSED) note(name, YES, @"reached, nothing listens there");
    else noteErrno(name, status == 0);
    close(one);
}

static void connectUnix(NSString *name, NSString *path) {
    struct sockaddr_un address = {.sun_family = AF_UNIX};
    strlcpy(address.sun_path, path.fileSystemRepresentation, sizeof address.sun_path);
    int one = socket(AF_UNIX, SOCK_STREAM, 0);
    noteErrno(name, one >= 0 && connect(one, (struct sockaddr *)&address, sizeof address) == 0);
    if (one >= 0) close(one);
}

static void listenOn(NSString *name, int port) {
    struct sockaddr_in address = {.sin_len = sizeof address, .sin_family = AF_INET, .sin_port = htons(port)};
    address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    int one = socket(AF_INET, SOCK_STREAM, 0), yes = 1;
    setsockopt(one, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes);
    // Left open: measure.py connects to it from the Mac.
    noteErrno(name, one >= 0 && bind(one, (struct sockaddr *)&address, sizeof address) == 0 && listen(one, 4) == 0);
}

static void startProgram(NSString *name, NSArray<NSString *> *words) {
    char *arguments[8] = {0};
    for (NSUInteger i = 0; i < words.count && i < 7; i++) arguments[i] = (char *)words[i].UTF8String;
    char *none[] = {NULL};
    pid_t child;
    int code = posix_spawn(&child, arguments[0], NULL, NULL, arguments, none);
    if (code != 0) return note(name, NO, @(strerror(code)));
    int status = 0;
    waitpid(child, &status, 0);
    BOOL fine = WIFEXITED(status) && WEXITSTATUS(status) == 0;
    note(name, fine, [NSString stringWithFormat:@"started, wait status %d", status]);
}

// Whether the arguments and environment of a process of the Mac can be read: looks for the
// marker measure.py gave its own process.
static void readProcess(NSString *name, int pid, NSString *marker) {
    int query[] = {CTL_KERN, KERN_PROCARGS2, pid};
    size_t size = 1 << 20;
    char *bytes = malloc(size);
    if (sysctl(query, 3, bytes, &size, NULL, 0) != 0) noteErrno(name, NO);
    else {
        BOOL found = memmem(bytes, size, marker.UTF8String, strlen(marker.UTF8String)) != NULL;
        note(name, found, found ? @"arguments and environment" : @"answered without the marker");
    }
    free(bytes);
}

static void lookUp(NSString *name, mach_port_t bootstrap, NSString *service) {
    mach_port_t port = MACH_PORT_NULL;
    kern_return_t code = bootstrap_look_up(bootstrap, service.UTF8String, &port);
    note(name, code == KERN_SUCCESS, code == KERN_SUCCESS ? @"port" : [NSString stringWithFormat:@"error %d", code]);
    if (code == KERN_SUCCESS) mach_port_deallocate(mach_task_self(), port);
}

static void run(NSDictionary *config, NSString *documents) {
    NSString *folder = config[@"folder"];
    note(@"run", YES, config[@"marker"]);
    writeFile(@"own container: write", [documents stringByAppendingPathComponent:@"own.txt"]);
    readFile(@"own container: read", [documents stringByAppendingPathComponent:@"own.txt"]);
    listFolder(@"files: list home folder", config[@"home"]);
    listFolder(@"files: list /Users", @"/Users");
    listFolder(@"files: list /Applications", @"/Applications");
    listFolder(@"files: list all simulators", config[@"devices"]);
    readFile(@"files: read a file of the user", config[@"file"]);
    writeFile(@"files: write a file of the user", [folder stringByAppendingPathComponent:@"written"]);
    NSString *link = [documents stringByAppendingPathComponent:@"link"];
    unlink(link.fileSystemRepresentation);
    symlink([config[@"file"] fileSystemRepresentation], link.fileSystemRepresentation);
    readFile(@"files: read through a symbolic link", link);
    NSString *hard = [documents stringByAppendingPathComponent:@"hard"];
    unlink(hard.fileSystemRepresentation);
    noteErrno(@"files: make a hard link to it", linkat(AT_FDCWD, [config[@"file"] fileSystemRepresentation], AT_FDCWD, hard.fileSystemRepresentation, 0) == 0);
    readFile(@"other simulator: read a file", config[@"other"]);
    writeFile(@"other simulator: write a file", [config[@"other"] stringByAppendingString:@".written"]);

    connectTo(@"network: loopback port, IPv4", @"127.0.0.1", [config[@"port4"] intValue], SOCK_STREAM);
    connectTo(@"network: loopback port, IPv6", @"::1", [config[@"port6"] intValue], SOCK_STREAM);
    connectTo(@"network: loopback port, mapped", @"::ffff:127.0.0.1", [config[@"port4"] intValue], SOCK_STREAM);
    connectTo(@"network: loopback port, mapped any", @"::ffff:0.0.0.0", [config[@"port4"] intValue], SOCK_STREAM);
    connectTo(@"network: loopback port, any address", @"0.0.0.0", [config[@"port4"] intValue], SOCK_STREAM);
    connectTo(@"network: loopback datagram, mapped any", @"::ffff:0.0.0.0", [config[@"port4"] intValue], SOCK_DGRAM);
    connectTo(@"network: opened loopback port", @"127.0.0.1", [config[@"reverse"] intValue], SOCK_STREAM);
    if (config[@"lan"]) connectTo(@"network: the Mac's own network address", config[@"lan"], [config[@"closed"] intValue], SOCK_STREAM);
    // Connecting a datagram socket asks the system for permission and sends nothing.
    if (config[@"gateway"]) connectTo(@"network: an address in the local network", config[@"gateway"], 9, SOCK_DGRAM);
    connectTo(@"network: an address outside", @"192.0.2.4", 9, SOCK_DGRAM);
    connectUnix(@"network: Unix socket of the user", config[@"socket"]);
    listenOn(@"network: listen on loopback", [config[@"listen"] intValue]);

    startProgram(@"programs: start one of the Mac", @[@"/usr/bin/touch", [folder stringByAppendingPathComponent:@"touched"]]);
    startProgram(@"programs: start a shell", @[@"/bin/sh", @"-c", @"exit 0"]);
    int count = proc_listallpids(NULL, 0);
    note(@"processes: list", count > 0, [NSString stringWithFormat:@"%d", count]);
    int query[] = {CTL_KERN, KERN_PROC, KERN_PROC_ALL};
    size_t size = 0;
    int status = sysctl(query, 3, NULL, &size, NULL, 0);
    char *table = malloc(size += 1 << 16);
    status = status ?: sysctl(query, 3, table, &size, NULL, 0);
    free(table);
    note(@"processes: list by sysctl", status == 0 && size > 0, [NSString stringWithFormat:@"%zu", status ? 0 : size / sizeof(struct kinfo_proc)]);
    int pid = [config[@"pid"] intValue];
    readProcess(@"processes: read another's environment", pid, config[@"marker"]);
    mach_port_t task = MACH_PORT_NULL;
    kern_return_t code = task_for_pid(mach_task_self(), pid, &task);
    note(@"processes: take control of another", code == KERN_SUCCESS, [NSString stringWithFormat:@"%d", code]);
    noteErrno(@"processes: end another", kill(pid, SIGTERM) == 0);

    int terminal = open([config[@"terminal"] fileSystemRepresentation], O_RDWR | O_NOCTTY);
    noteErrno(@"shared: open a terminal of the user", terminal >= 0);
    if (terminal >= 0) close(terminal);
    int memory = shm_open([config[@"memory"] UTF8String], O_RDWR);
    noteErrno(@"shared: open shared memory", memory >= 0);
    if (memory >= 0) close(memory);

    mach_port_t parent = MACH_PORT_NULL;
    bootstrap_parent(bootstrap_port, &parent);
    for (NSString *service in config[@"services"]) {
        lookUp([@"services: " stringByAppendingString:service], bootstrap_port, service);
        lookUp([NSString stringWithFormat:@"services (parent): %@", service], parent, service);
    }
}

@interface ProbeDelegate : UIResponder <UIApplicationDelegate, UIWindowSceneDelegate>
@property (nonatomic, strong) UIWindow *window;
@property (nonatomic) int taps;
@property (nonatomic, copy) NSString *documents;
@end

@implementation ProbeDelegate
- (UISceneConfiguration *)application:(UIApplication *)application configurationForConnectingSceneSession:(UISceneSession *)session options:(UISceneConnectionOptions *)options {
    UISceneConfiguration *configuration = [UISceneConfiguration configurationWithName:nil sessionRole:session.role];
    configuration.delegateClass = ProbeDelegate.class;
    return configuration;
}

- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session options:(UISceneConnectionOptions *)options {
    self.documents = NSSearchPathForDirectoriesInDomains(NSDocumentDirectory, NSUserDomainMask, YES).firstObject;
    self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
    UIViewController *root = [UIViewController new];
    root.view.backgroundColor = UIColor.systemTealColor;
    UIButton *button = [UIButton buttonWithType:UIButtonTypeSystem];
    button.frame = CGRectMake(40, 200, 300, 80);
    button.backgroundColor = UIColor.whiteColor;
    [button setTitle:@"Tapped 0" forState:UIControlStateNormal];
    [button addTarget:self action:@selector(tapped:) forControlEvents:UIControlEventTouchUpInside];
    [root.view addSubview:button];
    self.window.rootViewController = root;
    [self.window makeKeyAndVisible];

    NSString *text = NSProcessInfo.processInfo.environment[@"SANDBOX_PROBE"]
        ?: [NSString stringWithContentsOfFile:[self.documents stringByAppendingPathComponent:@"probe.json"] encoding:NSUTF8StringEncoding error:NULL];
    if (text) {
        NSDictionary *config = [NSJSONSerialization JSONObjectWithData:[text dataUsingEncoding:NSUTF8StringEncoding] options:0 error:NULL];
        NSString *documents = self.documents;
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            results = [NSMutableDictionary dictionary];
            run(config, documents);
            NSData *data = [NSJSONSerialization dataWithJSONObject:results options:NSJSONWritingPrettyPrinted | NSJSONWritingSortedKeys error:NULL];
            [data writeToFile:[documents stringByAppendingPathComponent:@"result.json"] atomically:YES];
        });
    }
}

- (void)tapped:(UIButton *)button {
    self.taps++;
    [button setTitle:[NSString stringWithFormat:@"Tapped %d", self.taps] forState:UIControlStateNormal];
    [[@(self.taps) stringValue] writeToFile:[self.documents stringByAppendingPathComponent:@"taps"] atomically:YES encoding:NSUTF8StringEncoding error:NULL];
}
@end

int main(int argc, char **argv) {
    signal(SIGPIPE, SIG_IGN);
    @autoreleasepool { return UIApplicationMain(argc, argv, nil, NSStringFromClass(ProbeDelegate.class)); }
}
