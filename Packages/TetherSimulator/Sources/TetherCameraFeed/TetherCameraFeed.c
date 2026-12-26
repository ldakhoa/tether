// See TetherCameraFeed.h for what the file holds and how the two sides take turns.

#include "TetherCameraFeed.h"

#include <errno.h>
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

// MARK: Helpers

/// pwrite until everything is written; returns 0 or an errno value.
static int write_all(int fd, const void *bytes, size_t count, off_t offset) {
    const uint8_t *cursor = bytes;
    while (count > 0) {
        ssize_t written = pwrite(fd, cursor, count, offset);
        if (written < 0) {
            if (errno == EINTR) continue;
            return errno;
        }
        cursor += written;
        count -= (size_t)written;
        offset += written;
    }
    return 0;
}

/// pread until `count` bytes arrived; returns false when the file is shorter or unreadable.
static int read_all(int fd, void *bytes, size_t count, off_t offset) {
    uint8_t *cursor = bytes;
    while (count > 0) {
        ssize_t got = pread(fd, cursor, count, offset);
        if (got < 0) {
            if (errno == EINTR) continue;
            return 0;
        }
        if (got == 0) return 0;
        cursor += got;
        count -= (size_t)got;
        offset += got;
    }
    return 1;
}

static uint64_t now_ns(void) {
    struct timespec now;
    clock_gettime(CLOCK_REALTIME, &now);
    return (uint64_t)now.tv_sec * 1000000000ull + (uint64_t)now.tv_nsec;
}

// MARK: Writer

struct tcf_writer {
    int fd;
    tcf_header header;
};

tcf_writer *tcf_writer_open(const char *path, int *error) {
    int fd = open(path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0644);
    if (fd < 0) {
        if (error) *error = errno;
        return NULL;
    }
    tcf_writer *writer = calloc(1, sizeof *writer);
    if (!writer) {
        close(fd);
        if (error) *error = ENOMEM;
        return NULL;
    }
    writer->fd = fd;
    // Continue the sequence of an earlier writer, so a reader that saw its last frame takes the
    // next one as new. An odd number means that writer stopped in the middle of a frame.
    tcf_header existing;
    if (read_all(fd, &existing, sizeof existing, 0) && existing.magic == TCF_MAGIC && existing.version == TCF_VERSION) {
        writer->header = existing;
        if (existing.sequence & 1u) {
            writer->header.sequence++;
            writer->header.state = TCF_STATE_STOPPED;
        }
    } else {
        writer->header.magic = TCF_MAGIC;
        writer->header.version = TCF_VERSION;
        writer->header.state = TCF_STATE_STOPPED;
    }
    return writer;
}

/// Publishes `header` in two steps around writing the pixels: first with an odd sequence, so
/// readers keep away, then with the next even one.
static int publish(tcf_writer *writer, tcf_header header, const void *pixels, size_t pixel_bytes) {
    // If the write fails, a later mode change must not publish a partially written picture.
    writer->header.state = TCF_STATE_STOPPED;
    header.sequence = writer->header.sequence + 1;
    int status = write_all(writer->fd, &header, sizeof header, 0);
    if (status) return status;
    if (pixels) {
        struct stat info;
        if (fstat(writer->fd, &info) != 0) return errno;
        // Grow only: a reader that read the old size never reads past the end of the file.
        off_t needed = (off_t)TCF_HEADER_SIZE + (off_t)pixel_bytes;
        if (info.st_size < needed && ftruncate(writer->fd, needed) != 0) return errno;
        status = write_all(writer->fd, pixels, pixel_bytes, TCF_HEADER_SIZE);
        if (status) return status;
    }
    header.sequence = writer->header.sequence + 2;
    header.timestamp_ns = now_ns();
    status = write_all(writer->fd, &header, sizeof header, 0);
    if (status) return status;
    writer->header = header;
    return 0;
}

int tcf_writer_write(tcf_writer *writer, const void *pixels, uint32_t width, uint32_t height, uint32_t bytes_per_row) {
    if (!writer || !pixels) return EINVAL;
    if (width == 0 || height == 0 || width > TCF_MAX_DIMENSION || height > TCF_MAX_DIMENSION) return EINVAL;
    if (bytes_per_row < width * 4u) return EINVAL;
    tcf_header header = writer->header;
    header.width = width;
    header.height = height;
    header.bytes_per_row = bytes_per_row;
    header.pixel_format = TCF_PIXEL_FORMAT_BGRA;
    header.state = TCF_STATE_LIVE;
    return publish(writer, header, pixels, (size_t)bytes_per_row * height);
}

int tcf_writer_stop(tcf_writer *writer) {
    if (!writer) return EINVAL;
    tcf_header header = writer->header;
    header.state = TCF_STATE_STOPPED;
    return publish(writer, header, NULL, 0);
}

int tcf_writer_set_mirror_mode(tcf_writer *writer, tcf_mirror_mode mode) {
    if (!writer || (mode != TCF_MIRROR_AUTO && mode != TCF_MIRROR_ON && mode != TCF_MIRROR_OFF)) return EINVAL;
    if (writer->header.reserved == (uint32_t)mode) return 0;
    if (writer->header.sequence == 0) {
        writer->header.reserved = mode;
        return 0;
    }
    tcf_header header = writer->header;
    header.reserved = mode;
    return publish(writer, header, NULL, 0);
}

uint64_t tcf_writer_sequence(const tcf_writer *writer) {
    return writer ? writer->header.sequence : 0;
}

void tcf_writer_close(tcf_writer *writer) {
    if (!writer) return;
    close(writer->fd);
    free(writer);
}

// MARK: Reader

struct tcf_reader {
    char *path;
    int fd;
    dev_t device;
    ino_t inode;
    uint8_t *buffer;
    size_t capacity;
    off_t audio_offset;
    off_t file_size;
};

tcf_reader *tcf_reader_create(const char *path) {
    tcf_reader *reader = calloc(1, sizeof *reader);
    if (!reader) return NULL;
    reader->path = strdup(path);
    reader->fd = -1;
    if (!reader->path) {
        free(reader);
        return NULL;
    }
    return reader;
}

/// Makes `fd` the file now at the path: opens it the first time, and again when it was deleted
/// or replaced. Returns 0 when there is no file, 1 for the file already open and 2 for one just
/// opened.
static int reader_open(tcf_reader *reader) {
    struct stat info;
    if (stat(reader->path, &info) != 0) {
        if (reader->fd >= 0) {
            close(reader->fd);
            reader->fd = -1;
        }
        return 0;
    }
    if (reader->fd >= 0 && info.st_dev == reader->device && info.st_ino == reader->inode) return 1;
    if (reader->fd >= 0) close(reader->fd);
    reader->fd = open(reader->path, O_RDONLY | O_CLOEXEC);
    if (reader->fd < 0) return 0;
    struct stat opened;
    if (fstat(reader->fd, &opened) != 0) {
        close(reader->fd);
        reader->fd = -1;
        return 0;
    }
    reader->device = opened.st_dev;
    reader->inode = opened.st_ino;
    reader->file_size = opened.st_size;
    reader->audio_offset = 0;
    return 2;
}

static tcf_mirror_mode mirror_mode(uint32_t reserved) {
    if (reserved == TCF_MIRROR_ON || reserved == TCF_MIRROR_OFF) return (tcf_mirror_mode)reserved;
    return TCF_MIRROR_AUTO;
}

tcf_read_result tcf_reader_read(tcf_reader *reader, uint64_t *last_sequence, tcf_frame *frame) {
    if (!reader || !last_sequence || !frame) return TCF_READ_INVALID;
    int opened = reader_open(reader);
    if (!opened) return TCF_READ_NONE;
    // A new file has its own count, which may restart below the last one seen.
    if (opened == 2) *last_sequence = 0;
    for (int attempt = 0; attempt < 8; attempt++) {
        tcf_header before;
        if (!read_all(reader->fd, &before, sizeof before, 0)) return TCF_READ_NONE;
        if (before.magic == 0) return TCF_READ_NONE;  // created, header not written yet
        if (before.magic != TCF_MAGIC || before.version != TCF_VERSION) return TCF_READ_INVALID;
        if (before.sequence & 1u) {
            usleep(500);
            continue;
        }
        if (before.state == TCF_STATE_STOPPED) {
            frame->mirror_mode = mirror_mode(before.reserved);
            return TCF_READ_STOPPED;
        }
        if (before.sequence == 0) return TCF_READ_NONE;
        if (before.sequence == *last_sequence) return TCF_READ_UNCHANGED;
        if (before.pixel_format != TCF_PIXEL_FORMAT_BGRA || before.width == 0 || before.height == 0
            || before.width > TCF_MAX_DIMENSION || before.height > TCF_MAX_DIMENSION
            || before.bytes_per_row < before.width * 4u || before.bytes_per_row > before.width * 4u + 4096u) {
            return TCF_READ_INVALID;
        }
        size_t size = (size_t)before.bytes_per_row * before.height;
        if (reader->capacity < size) {
            uint8_t *grown = realloc(reader->buffer, size);
            if (!grown) return TCF_READ_INVALID;
            reader->buffer = grown;
            reader->capacity = size;
        }
        if (!read_all(reader->fd, reader->buffer, size, TCF_HEADER_SIZE)) {
            usleep(500);
            continue;
        }
        tcf_header after;
        if (!read_all(reader->fd, &after, sizeof after, 0) || after.sequence != before.sequence) {
            continue;
        }
        frame->width = before.width;
        frame->height = before.height;
        frame->bytes_per_row = before.bytes_per_row;
        frame->pixel_format = before.pixel_format;
        frame->sequence = before.sequence;
        frame->timestamp_ns = before.timestamp_ns;
        frame->mirror_mode = mirror_mode(before.reserved);
        frame->pixels = reader->buffer;
        *last_sequence = before.sequence;
        return TCF_READ_NEW;
    }
    return TCF_READ_BUSY;
}

void tcf_reader_read_audio(tcf_reader *reader, int16_t *samples, size_t count) {
    if (!samples || count > SIZE_MAX / sizeof *samples) return;
    size_t bytes = count * sizeof *samples;
    size_t written = 0;
    if (reader && reader_open(reader) && reader->file_size > 0 && reader->file_size % 2 == 0) {
        size_t length = (size_t)reader->file_size;
        uint8_t *out = (uint8_t *)samples;
        while (written < bytes && written < length) {
            size_t available = length - (size_t)reader->audio_offset;
            size_t n = bytes - written < available ? bytes - written : available;
            if (!read_all(reader->fd, out + written, n, reader->audio_offset)) break;
            written += n;
            reader->audio_offset = (reader->audio_offset + (off_t)n) % reader->file_size;
        }
        // A very short sound can repeat many times within a single callback.
        while (written >= length && written < bytes) {
            size_t n = bytes - written < length ? bytes - written : length;
            memcpy(out + written, out + written - length, n);
            written += n;
            reader->audio_offset = (reader->audio_offset + (off_t)n) % reader->file_size;
        }
    }
    if (written != bytes) memset(samples, 0, bytes);
}

void tcf_reader_free(tcf_reader *reader) {
    if (!reader) return;
    if (reader->fd >= 0) close(reader->fd);
    free(reader->buffer);
    free(reader->path);
    free(reader);
}
