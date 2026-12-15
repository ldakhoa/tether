// The file that carries camera frames from Tether to an app in a simulator.
//
// A simulator's apps are processes on this Mac and see its file system. For each camera stream,
// Tether writes the newest frame into a file, and the camera library injected into the
// app (SimCamera/TetherSimCamera.m) reads it about thirty times a second. Both sides compile
// this code, so they always agree on the layout.
//
// The file starts with a 4096-byte header; the frame's pixels follow it. The header's sequence
// number works as a sequence lock: the writer makes it odd before it touches the pixels and even
// (and larger) once the frame is complete. A reader copies the pixels and accepts them only when
// the sequence was even and did not change while it read. Reads and writes go through pread and
// pwrite rather than a shared mapping, so a reader never faults when the writer grows the file
// or when the file disappears.
//
// Either side may start first, quit or restart: a reader with no file reports `TCF_READ_NONE`
// and tries again on its next read; a writer continues the sequence it finds in the file.

#ifndef TETHER_CAMERA_FEED_H
#define TETHER_CAMERA_FEED_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/// Files next to the shared feed named by TETHER_CAMERA_FEED.
#define TCF_BACK_FILE "back.tcf"
#define TCF_FRONT_FILE "front.tcf"
#define TCF_MICROPHONE_FILE "microphone.pcm"

/// "TCF1" read as a little-endian number.
#define TCF_MAGIC 0x31464354u
#define TCF_VERSION 1u
/// Bytes before the first pixel.
#define TCF_HEADER_SIZE 4096u
/// 'BGRA': four bytes per pixel, blue first, alpha last (always opaque).
#define TCF_PIXEL_FORMAT_BGRA 0x42475241u
/// The largest frame either side accepts, so a damaged header cannot ask for gigabytes.
#define TCF_MAX_DIMENSION 8192u

/// What the writer is doing.
typedef enum {
    /// No source: the camera shows black, as a covered lens would.
    TCF_STATE_STOPPED = 0,
    /// The pixels are the current picture.
    TCF_STATE_LIVE = 1,
} tcf_state;

/// Horizontal mirroring for the injected preview layer.
typedef enum {
    TCF_MIRROR_AUTO = 0,
    TCF_MIRROR_ON = 1,
    TCF_MIRROR_OFF = 2,
} tcf_mirror_mode;

/// The header as it lies in the file. Every field is in this Mac's byte order.
typedef struct {
    uint32_t magic;
    uint32_t version;
    /// Odd while a frame is being written; zero before the first one.
    uint64_t sequence;
    uint32_t width;
    uint32_t height;
    uint32_t bytes_per_row;
    uint32_t pixel_format;
    uint32_t state;
    /// A tcf_mirror_mode. Older writers leave this zero (auto).
    uint32_t reserved;
    /// The writer's clock when the frame was finished, in nanoseconds since 1970.
    uint64_t timestamp_ns;
} tcf_header;

/// One frame as a reader sees it.
typedef struct {
    uint32_t width;
    uint32_t height;
    uint32_t bytes_per_row;
    uint32_t pixel_format;
    uint64_t sequence;
    uint64_t timestamp_ns;
    tcf_mirror_mode mirror_mode;
    /// The pixels, owned by the reader and valid until its next read or until it is freed.
    const uint8_t *pixels;
} tcf_frame;

// MARK: Writing

typedef struct tcf_writer tcf_writer;

/// Opens (creating when needed) the feed file at `path`; the folder must exist. Returns NULL and
/// sets `*error` to an errno value when the file cannot be opened.
tcf_writer *tcf_writer_open(const char *path, int *error);

/// Writes one frame of BGRA pixels and marks the feed live. Returns 0, or an errno value.
int tcf_writer_write(tcf_writer *writer, const void *pixels, uint32_t width, uint32_t height, uint32_t bytes_per_row);

/// Changes the preview mode immediately, preserving the last complete frame if there is one.
/// Before the first frame or stop, saves the mode for that first write. Returns 0 or an errno.
int tcf_writer_set_mirror_mode(tcf_writer *writer, tcf_mirror_mode mode);

/// Marks the feed stopped, so readers show black. Returns 0, or an errno value.
int tcf_writer_stop(tcf_writer *writer);

/// The sequence number of the last complete frame.
uint64_t tcf_writer_sequence(const tcf_writer *writer);

void tcf_writer_close(tcf_writer *writer);

// MARK: Reading

typedef struct tcf_reader tcf_reader;

typedef enum {
    /// A frame newer than `*last_sequence`; `frame` describes it and `*last_sequence` is updated.
    TCF_READ_NEW = 1,
    /// Nothing changed since `*last_sequence`.
    TCF_READ_UNCHANGED = 0,
    /// There is no file yet, or it holds no frame.
    TCF_READ_NONE = -1,
    /// The writer stopped the feed. Only `frame->mirror_mode` is set.
    TCF_READ_STOPPED = -2,
    /// The writer was in the middle of a frame every time the reader looked; try again later.
    TCF_READ_BUSY = -3,
    /// The file is not a feed, or not one this version understands.
    TCF_READ_INVALID = -4,
} tcf_read_result;

/// A reader for the feed at `path`. The file need not exist yet.
tcf_reader *tcf_reader_create(const char *path);

/// Reads the newest frame when it is newer than `*last_sequence` (pass a pointer to 0 at first).
/// A file that was replaced, for example after the simulator was erased, is opened again.
tcf_read_result tcf_reader_read(tcf_reader *reader, uint64_t *last_sequence, tcf_frame *frame);

/// The microphone file is raw signed 16-bit mono PCM, replaced atomically on a source change.
#define TCF_AUDIO_SAMPLE_RATE 48000

/// Use a separate reader for audio. Fills the block, looping at EOF, restarting on replacement
/// and returning silence while the file is absent or unreadable.
void tcf_reader_read_audio(tcf_reader *reader, int16_t *samples, size_t count);

void tcf_reader_free(tcf_reader *reader);

#ifdef __cplusplus
}
#endif

#endif
