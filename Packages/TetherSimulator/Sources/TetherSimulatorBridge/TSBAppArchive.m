#import "TSBPrivate.h"

#import <fcntl.h>
#import <sys/stat.h>
#import <unistd.h>

// The macOS SDK ships libarchive without the headers. Use only its ZIP reader. Nothing from the
// archive gets to choose a file type, a link target or any permissions except executability.
struct archive;
struct archive_entry;
extern struct archive *archive_read_new(void);
extern int archive_read_support_format_zip_seekable(struct archive *);
extern int archive_read_open_filename(struct archive *, const char *, size_t);
extern int archive_read_next_header(struct archive *, struct archive_entry **);
extern ssize_t archive_read_data(struct archive *, void *, size_t);
extern int archive_read_free(struct archive *);
extern const char *archive_entry_pathname_utf8(struct archive_entry *);
extern mode_t archive_entry_mode(struct archive_entry *);
extern const char *archive_entry_hardlink(struct archive_entry *);
extern const char *archive_entry_symlink(struct archive_entry *);
extern int archive_entry_is_encrypted(struct archive_entry *);
extern int64_t archive_entry_size(struct archive_entry *);

// Match the hub's upper limits. Count the actual bytes too, even for an archive with bad sizes.
static const int64_t maxUnpacked = 20LL << 30;
static const int64_t maxPlist = 4 << 20;
static const size_t maxEntries = 100000;

static BOOL writeFile(struct archive *reader, NSURL *file, mode_t mode, int64_t size) {
    int fd = open(file.fileSystemRepresentation, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, mode & 0111 ? 0700 : 0600);
    if (fd == -1) return NO;
    char buffer[65536];
    ssize_t count;
    while ((count = archive_read_data(reader, buffer, sizeof buffer)) > 0) {
        if (count > size || write(fd, buffer, (size_t)count) != count) break;
        size -= count;
    }
    return close(fd) == 0 && count == 0 && size == 0;
}

// The destination starts empty, is private to this installation and is read-only to the device.
// Only create ordinary files and folders beneath it. Never extract a link or replace an entry.
static NSURL *unpack(struct archive *reader, NSURL *directory) {
    NSFileManager *files = NSFileManager.defaultManager;
    NSString *bundle = nil;
    BOOL hasInfo = NO;
    int64_t left = maxUnpacked;
    struct archive_entry *entry;
    int status;
    size_t entries = 0;
    while ((status = archive_read_next_header(reader, &entry)) == 0) {
        @autoreleasepool {
            if (++entries > maxEntries) return nil;
            const char *name = archive_entry_pathname_utf8(entry);
            if (!name || strlen(name) >= PATH_MAX) return nil;
            NSString *path = [NSString stringWithUTF8String:name];
            if (!path) return nil;
            if (![path hasPrefix:@"Payload/"] || [path isEqualToString:@"Payload/"]) continue;
            mode_t mode = archive_entry_mode(entry);
            if ((!S_ISDIR(mode) && !S_ISREG(mode)) || archive_entry_hardlink(entry) || archive_entry_symlink(entry)
                || archive_entry_is_encrypted(entry)) return nil;
            if (S_ISDIR(mode) && [path hasSuffix:@"/"]) path = [path substringToIndex:path.length - 1];
            path = [path substringFromIndex:@"Payload/".length];
            NSArray<NSString *> *parts = [path componentsSeparatedByString:@"/"];
            if ([parts containsObject:@""] || [parts containsObject:@"."] || [parts containsObject:@".."]
                || [path containsString:@"\\"]) return nil;
            if (!bundle) bundle = parts.firstObject;
            if (![bundle hasSuffix:@".app"] || ![bundle isEqualToString:parts.firstObject]) return nil;
            NSURL *file = [directory URLByAppendingPathComponent:path isDirectory:S_ISDIR(mode)];
            NSURL *parent = S_ISDIR(mode) ? file : file.URLByDeletingLastPathComponent;
            if (![files createDirectoryAtURL:parent withIntermediateDirectories:YES attributes:nil error:nil]) return nil;
            if (S_ISDIR(mode)) continue;
            int64_t size = archive_entry_size(entry);
            if (size < 0 || size > left || parts.count < 2) return nil;
            if (parts.count == 2 && [parts.lastObject isEqualToString:@"Info.plist"]) {
                if (size > maxPlist) return nil;
                hasInfo = YES;
            }
            if (!writeFile(reader, file, mode, size)) return nil;
            left -= size;
        }
    }
    // ARCHIVE_EOF. A damaged archive can fail after an otherwise complete app.
    if (status != 1 || !hasInfo) return nil;
    return [directory URLByAppendingPathComponent:bundle isDirectory:YES];
}

NSURL *TSBStageSimulatorApp(NSURL *archive, NSURL *directory, NSError **error) {
    struct archive *reader = archive_read_new();
    NSURL *app = nil;
    if (reader) {
        if (archive_read_support_format_zip_seekable(reader) == 0 &&
            archive_read_open_filename(reader, archive.fileSystemRepresentation, 65536) == 0) {
            app = unpack(reader, directory);
        }
        archive_read_free(reader);
    }
    if (!app && error) {
        *error = TSBMakeError(TSBErrorOperationFailed, @"Could not unpack the simulator app. Check the IPA and available disk space.", nil);
    }
    return app;
}
