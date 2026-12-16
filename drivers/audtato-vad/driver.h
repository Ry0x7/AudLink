#pragma once
// AudTatoVAD -- shared declarations for the AudTato virtual-audio miniport.
// Format: fixed stereo 48 kHz 32-bit IEEE float. Render pins write into a
// per-endpoint lock-free ring; the matching loopback/capture pin reads the
// same ring, so apps that capture "AudTato Game (loopback)" hear exactly
// what was rendered to "AudTato Game".
#include <ntddk.h>
#include <portcls.h>
#include <ks.h>
#include <kcom.h>
#include "endpoints.h"

#define AUDTATO_CHANNELS        2
#define AUDTATO_SAMPLE_RATE     48000
#define AUDTATO_BITS            32
#define AUDTATO_FRAMES_PER_SEC  AUDTATO_SAMPLE_RATE
// Ring holds 200 ms of stereo float audio; power of two for mask indexing.
#define AUDTATO_RING_FRAMES     16384
#define AUDTATO_RING_MASK       (AUDTATO_RING_FRAMES - 1)

// Lock-free single-producer/single-consumer float ring (render -> capture).
struct FloatRing {
    volatile LONG writePos = 0; // frames written (monotonic)
    volatile LONG readPos = 0;  // frames read (monotonic)
    FLOAT samples[AUDTATO_RING_FRAMES * AUDTATO_CHANNELS] = {};

    // Render side: copy `frames` stereo frames in; drop oldest on overrun.
    void Push(const FLOAT* src, ULONG frames) {
        for (ULONG i = 0; i < frames; ++i) {
            const LONG idx = (writePos + static_cast<LONG>(i)) & AUDTATO_RING_MASK;
            samples[idx * AUDTATO_CHANNELS + 0] = src[i * AUDTATO_CHANNELS + 0];
            samples[idx * AUDTATO_CHANNELS + 1] = src[i * AUDTATO_CHANNELS + 1];
        }
        InterlockedExchangeAdd(&writePos, static_cast<LONG>(frames));
        if (writePos - readPos > AUDTATO_RING_FRAMES / 2) {
            InterlockedExchange(&readPos, writePos - AUDTATO_RING_FRAMES / 2);
        }
    }
    // Capture side: copy up to `frames` frames out; silence-fill the rest.
    ULONG Pop(FLOAT* dst, ULONG frames) {
        const LONG avail = writePos - readPos;
        const ULONG n = min(frames, static_cast<ULONG>(max(avail, 0L)));
        for (ULONG i = 0; i < n; ++i) {
            const LONG idx = (readPos + static_cast<LONG>(i)) & AUDTATO_RING_MASK;
            dst[i * AUDTATO_CHANNELS + 0] = samples[idx * AUDTATO_CHANNELS + 0];
            dst[i * AUDTATO_CHANNELS + 1] = samples[idx * AUDTATO_CHANNELS + 1];
        }
        for (ULONG i = n; i < frames; ++i) {
            dst[i * AUDTATO_CHANNELS + 0] = 0.0f;
            dst[i * AUDTATO_CHANNELS + 1] = 0.0f;
        }
        InterlockedExchangeAdd(&readPos, static_cast<LONG>(n));
        return n;
    }
};

struct EndpointState {
    FloatRing ring;          // render writes, loopback/capture reads
    volatile LONG capturedFrames = 0;
};
