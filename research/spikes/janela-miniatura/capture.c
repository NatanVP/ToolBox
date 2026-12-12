// SPDX-License-Identifier: MIT OR Apache-2.0
// Cliente descartável de screencast para as janelas sintéticas do spike.
#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <gst/app/gstappsink.h>
#include <gst/video/video.h>
#include <inttypes.h>
#include <poll.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <time.h>
#include <wayland-client.h>

#include "screencast-client.h"

enum { MAX_WINDOWS = 8, THUMB_W = 400, THUMB_H = 225 };
static struct zkde_screencast_unstable_v1 *screencast;

struct capture {
    struct zkde_screencast_stream_unstable_v1 *stream;
    struct timespec start;
    uint64_t serial;
    uint32_t node;
    bool ready;
    bool failed;
    unsigned index;
    unsigned duration_ms;
    unsigned frames;
    unsigned valid;
    unsigned changes;
    unsigned last_pixel;
    int width;
    int height;
    size_t frame_bytes;
    double first_ms;
    unsigned char *thumbnail;
};

static double elapsed(struct timespec start)
{
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (now.tv_sec - start.tv_sec) * 1000.0 + (now.tv_nsec - start.tv_nsec) / 1e6;
}

static void registry_global(void *data, struct wl_registry *registry, uint32_t name,
                            const char *interface, uint32_t version)
{
    (void)data;
    if (!strcmp(interface, zkde_screencast_unstable_v1_interface.name)) {
        screencast = wl_registry_bind(registry, name, &zkde_screencast_unstable_v1_interface,
                                     version < 6 ? version : 6);
    }
}

static void registry_removed(void *data, struct wl_registry *registry, uint32_t name)
{
    (void)data;
    (void)registry;
    (void)name;
}

static void closed(void *data, struct zkde_screencast_stream_unstable_v1 *stream)
{
    (void)stream;
    struct capture *capture = data;
    capture->failed = true;
    capture->ready = true;
}

static void created(void *data, struct zkde_screencast_stream_unstable_v1 *stream, uint32_t node)
{
    (void)stream;
    struct capture *capture = data;
    capture->node = node;
    capture->ready = true;
}

static void failed(void *data, struct zkde_screencast_stream_unstable_v1 *stream, const char *error)
{
    fprintf(stderr, "KWin rejeitou a requisição de teste: %s\n", error);
    closed(data, stream);
}

static void serial(void *data, struct zkde_screencast_stream_unstable_v1 *stream,
                   uint32_t hi, uint32_t lo)
{
    (void)stream;
    struct capture *capture = data;
    capture->serial = ((uint64_t)hi << 32) | lo;
}

static const struct wl_registry_listener registry_listener = {registry_global, registry_removed};
static const struct zkde_screencast_stream_unstable_v1_listener stream_listener = {
    .closed = closed, .created = created, .failed = failed, .serial = serial,
};

static const unsigned char *pixel(const GstVideoFrame *frame, int x, int y)
{
    const unsigned char *base = GST_VIDEO_FRAME_PLANE_DATA(frame, 0);
    return base + (ptrdiff_t)y * GST_VIDEO_FRAME_PLANE_STRIDE(frame, 0) + x * 4;
}

static void read_frame(struct capture *capture, GstSample *sample)
{
    GstVideoInfo info;
    GstVideoFrame frame;
    GstBuffer *buffer = gst_sample_get_buffer(sample);
    if (!buffer || !gst_video_info_from_caps(&info, gst_sample_get_caps(sample)) ||
        !gst_video_frame_map(&frame, &info, buffer, GST_MAP_READ)) {
        return;
    }
    capture->frames++;
    int width = GST_VIDEO_FRAME_WIDTH(&frame);
    int height = GST_VIDEO_FRAME_HEIGHT(&frame);
    const unsigned char *marker = pixel(&frame, width / 4, height / 2);
    // A faixa estática identifica a janela. A outra faixa muda a cada pintura.
    if (abs((int)marker[2] - (32 + 20 * (int)capture->index)) <= 3 &&
        abs((int)marker[1] - 95) <= 3 && abs((int)marker[0] - 155) <= 3) {
        const unsigned char *changing = pixel(&frame, width * 3 / 4, height / 2);
        if (capture->valid == 0 || capture->last_pixel != changing[2]) {
            capture->changes++;
        }
        capture->last_pixel = changing[2];

        // Preserva a proporção dentro da caixa da miniatura, inclusive com decoração.
        int thumb_width = THUMB_W;
        int thumb_height = height * THUMB_W / width;
        if (thumb_height > THUMB_H) {
            thumb_width = width * THUMB_H / height;
            thumb_height = THUMB_H;
        }
        for (int y = 0; y < thumb_height; ++y) {
            for (int x = 0; x < thumb_width; ++x) {
                size_t offset = ((size_t)y * THUMB_W + x) * 4;
                memcpy(capture->thumbnail + offset, pixel(&frame, x * width / thumb_width,
                                                           y * height / thumb_height), 4);
            }
        }
        capture->width = width;
        capture->height = height;
        capture->frame_bytes = gst_buffer_get_size(buffer);
        if (capture->valid++ == 0) {
            capture->first_ms = elapsed(capture->start);
        }
    }
    gst_video_frame_unmap(&frame);
}

static void *consume(void *data)
{
    struct capture *capture = data;
    char pipeline[320];
    char target[64];
    if (capture->serial) {
        snprintf(target, sizeof(target), "target-object=%" PRIu64, capture->serial);
    } else {
        snprintf(target, sizeof(target), "path=%u", capture->node);
    }
    snprintf(pipeline, sizeof(pipeline),
             "pipewiresrc %s ! video/x-raw ! videoconvert ! video/x-raw,format=BGRA "
             "! appsink name=sink sync=false max-buffers=1 leaky-type=downstream", target);
    GError *error = NULL;
    GstElement *graph = gst_parse_launch(pipeline, &error);
    if (error) {
        fprintf(stderr, "GStreamer: %s\n", error->message);
        g_error_free(error);
        if (graph) {
            gst_object_unref(graph);
        }
        return NULL;
    }
    GstAppSink *sink = GST_APP_SINK(gst_bin_get_by_name(GST_BIN(graph), "sink"));
    capture->thumbnail = calloc(THUMB_W * THUMB_H, 4);
    if (capture->thumbnail && gst_element_set_state(graph, GST_STATE_PLAYING) != GST_STATE_CHANGE_FAILURE) {
        double deadline = capture->duration_ms ? capture->duration_ms : 2500;
        double remaining = deadline - elapsed(capture->start);
        while (remaining > 0) {
            GstSample *sample = gst_app_sink_try_pull_sample(sink, (GstClockTime)(remaining * GST_MSECOND));
            if (!sample) {
                break;
            }
            read_frame(capture, sample);
            gst_sample_unref(sample);
            if (capture->valid && !capture->duration_ms) {
                break;
            }
            remaining = deadline - elapsed(capture->start);
        }
    }
    GstBus *bus = gst_element_get_bus(graph);
    GstMessage *message = gst_bus_pop_filtered(bus, GST_MESSAGE_ERROR);
    if (message) {
        gst_message_parse_error(message, &error, NULL);
        fprintf(stderr, "GStreamer: %s\n", error->message);
        g_error_free(error);
        gst_message_unref(message);
    }
    gst_object_unref(bus);
    gst_element_set_state(graph, GST_STATE_NULL);
    gst_object_unref(sink);
    gst_object_unref(graph);
    return NULL;
}

static int wait_for_streams(struct wl_display *display, struct capture *captures, int count)
{
    struct pollfd fd = {.fd = wl_display_get_fd(display), .events = POLLIN};
    struct timespec start;
    clock_gettime(CLOCK_MONOTONIC, &start);
    for (;;) {
        int ready = 0;
        for (int i = 0; i < count; ++i) {
            ready += captures[i].ready;
        }
        if (ready == count) {
            return 0;
        }
        int timeout = 2000 - (int)elapsed(start);
        if (timeout <= 0 || wl_display_flush(display) < 0 ||
            poll(&fd, 1, timeout) <= 0 || wl_display_dispatch(display) < 0) {
            return -1;
        }
    }
}

int main(int argc, char **argv)
{
    const char *socket = getenv("WAYLAND_DISPLAY");
    if (!socket || strcmp(socket, "spike-wl") || !getenv("SPIKE_RUNTIME") ||
        !getenv("XDG_RUNTIME_DIR") || strcmp(getenv("SPIKE_RUNTIME"), getenv("XDG_RUNTIME_DIR")) ||
        getenv("WAYLAND_SOCKET") || argc < 4 || argc > 3 + MAX_WINDOWS) {
        fprintf(stderr, "Execute pelo run.py no compositor isolado.\n");
        return 1;
    }

    gst_init(NULL, NULL);
    struct wl_display *display = wl_display_connect(socket);
    if (!display) {
        perror("wl_display_connect");
        return 1;
    }
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &registry_listener, NULL);
    if (wl_display_roundtrip(display) < 0 || !screencast) {
        fprintf(stderr, "Global zkde_screencast_unstable_v1 indisponível.\n");
        wl_registry_destroy(registry);
        wl_display_disconnect(display);
        return 1;
    }

    struct timespec start;
    clock_gettime(CLOCK_MONOTONIC, &start);
    struct capture captures[MAX_WINDOWS] = {0};
    pthread_t threads[MAX_WINDOWS];
    bool started[MAX_WINDOWS] = {0};
    int count = argc - 3;
    for (int i = 0; i < count; ++i) {
        struct capture *capture = &captures[i];
        capture->start = start;
        capture->duration_ms = atoi(argv[2]);
        capture->index = atoi(argv[i + 3]);
        const char *uuid = strchr(argv[i + 3], ':');
        if (!uuid || capture->index >= MAX_WINDOWS || capture->duration_ms > 15000) {
            fprintf(stderr, "Parâmetros inválidos.\n");
            return 1;
        }
        capture->stream = zkde_screencast_unstable_v1_stream_window(
            screencast, uuid + 1, ZKDE_SCREENCAST_UNSTABLE_V1_POINTER_HIDDEN);
        zkde_screencast_stream_unstable_v1_add_listener(capture->stream, &stream_listener, capture);
    }
    if (wait_for_streams(display, captures, count) < 0) {
        fprintf(stderr, "Tempo esgotado esperando o nó PipeWire.\n");
        return 1;
    }

    for (int i = 0; i < count; ++i) {
        if (!captures[i].failed) {
            started[i] = pthread_create(&threads[i], NULL, consume, &captures[i]) == 0;
        }
    }
    for (int i = 0; i < count; ++i) {
        if (started[i]) {
            pthread_join(threads[i], NULL);
        }
        zkde_screencast_stream_unstable_v1_close(captures[i].stream);
    }
    zkde_screencast_unstable_v1_destroy(screencast);
    int synced = wl_display_roundtrip(display);
    wl_registry_destroy(registry);
    wl_display_disconnect(display);

    bool valid = synced >= 0;
    for (int i = 0; i < count; ++i) {
        struct capture *capture = &captures[i];
        printf("sample case=%s index=%u first_ms=%.2f frames=%u valid=%u changes=%u "
               "source=%dx%d source_bytes=%zu thumb_bytes=%d serial=%" PRIu64 "\n",
               argv[1], capture->index, capture->first_ms, capture->frames, capture->valid,
               capture->changes, capture->width, capture->height, capture->frame_bytes,
               THUMB_W * THUMB_H * 4, capture->serial);
        valid &= capture->valid > 0;
        free(capture->thumbnail);
    }
    struct rusage usage;
    getrusage(RUSAGE_SELF, &usage);
    double cpu_ms = (usage.ru_utime.tv_sec + usage.ru_stime.tv_sec) * 1000.0 +
                    (usage.ru_utime.tv_usec + usage.ru_stime.tv_usec) / 1000.0;
    printf("client case=%s cpu_ms=%.2f rss_peak_kib=%ld capture_ms=%.2f\n", argv[1], cpu_ms,
           usage.ru_maxrss, elapsed(start));
    return valid ? 0 : 2;
}
