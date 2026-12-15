#pragma once
// AudioristVAD -- shared declarations for the Audiorist virtual-audio miniport.
// Format: fixed stereo 48 kHz 32-bit IEEE float. Render pins write into a
// per-endpoint lock-free ring; the matching loopback/capture pin reads the
// same ring, so apps that capture "Audiorist Game (loopback)" hear exactly
// what was rendered to "Audiorist Game".
#include <ntddk.h>
#include <portcls.h>
#include <ks.h>
#include <kcom.h>
#include "endpoints.h"

#define AUDIORIST_CHANNELS        2
#define AUDIORIST_SAMPLE_RATE     48000
#define AUDIORIST_BITS            32
#define AUDIORIST_FRAMES_PER_SEC  AUDIORIST_SAMPLE_RATE
// Ring holds 200 ms of stereo float audio; power of two for mask indexing.
#define AUDIORIST_RING_FRAMES     16384
#define AUDIORIST_RING_MASK       (AUDIORIST_RING_FRAMES - 1)

// Lock-free single-producer/single-consumer float ring (render -> capture).
struct FloatRing {
    volatile LONG writePos = 0; // frames written (monotonic)
    volatile LONG readPos = 0;  // frames read (monotonic)
    FLOAT samples[AUDIORIST_RING_FRAMES * AUDIORIST_CHANNELS] = {};

    // Render side: copy `frames` stereo frames in; drop oldest on overrun.
    void Push(const FLOAT* src, ULONG frames) {
        for (ULONG i = 0; i < frames; ++i) {
            const LONG idx = (writePos + static_cast<LONG>(i)) & AUDIORIST_RING_MASK;
            samples[idx * AUDIORIST_CHANNELS + 0] = src[i * AUDIORIST_CHANNELS + 0];
            samples[idx * AUDIORIST_CHANNELS + 1] = src[i * AUDIORIST_CHANNELS + 1];
        }
        InterlockedExchangeAdd(&writePos, static_cast<LONG>(frames));
        if (writePos - readPos > AUDIORIST_RING_FRAMES / 2) {
            InterlockedExchange(&readPos, writePos - AUDIORIST_RING_FRAMES / 2);
        }
    }
    // Capture side: copy up to `frames` frames out; silence-fill the rest.
    ULONG Pop(FLOAT* dst, ULONG frames) {
        const LONG avail = writePos - readPos;
        const ULONG n = min(frames, static_cast<ULONG>(max(avail, 0L)));
        for (ULONG i = 0; i < n; ++i) {
            const LONG idx = (readPos + static_cast<LONG>(i)) & AUDIORIST_RING_MASK;
            dst[i * AUDIORIST_CHANNELS + 0] = samples[idx * AUDIORIST_CHANNELS + 0];
            dst[i * AUDIORIST_CHANNELS + 1] = samples[idx * AUDIORIST_CHANNELS + 1];
        }
        for (ULONG i = n; i < frames; ++i) {
            dst[i * AUDIORIST_CHANNELS + 0] = 0.0f;
            dst[i * AUDIORIST_CHANNELS + 1] = 0.0f;
        }
        InterlockedExchangeAdd(&readPos, static_cast<LONG>(n));
        return n;
    }
};

struct EndpointState {
    FloatRing ring;          // render writes, loopback/capture reads
    volatile LONG capturedFrames = 0;
};
