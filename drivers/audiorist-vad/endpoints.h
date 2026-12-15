#pragma once
// Audiorist virtual endpoints. GUIDs here MUST stay in sync with AudioristVAD.inf
// [AudioristVAD.AddReg] MediaCategories entries. All GUIDs are Audiorist-owned
// and fresh; never reuse identifiers from any other vendor's driver package.
#include <initguid.h>
#include <windows.h>

DEFINE_GUID(GUID_AUDIORIST_SETUP_CLASS,
    0x758B313C, 0x6C02, 0x44F6, 0xB0, 0xE4, 0x5E, 0xEC, 0xEA, 0xB2, 0x12, 0x6E);
DEFINE_GUID(GUID_AUDIORIST_DEVICE_INTERFACE,
    0x1290145C, 0x18B9, 0x42E4, 0xB5, 0x12, 0x55, 0x70, 0xAE, 0x3A, 0x63, 0x39);

enum EndpointId : ULONG {
    EP_SYSTEM = 0, EP_GAME, EP_MUSIC, EP_VOICE_CHAT, EP_BROWSER, EP_SFX,
    EP_MIC_FX, EP_STREAM_MIX, EP_AUX_MIX, EP_COUNT
};

struct VirtualEndpoint {
    EndpointId id;
    const wchar_t* friendlyName;
    bool isCapture;    // true: capture-only (Mic FX, Stream Mix, Aux Mix)
    bool loopback;     // render endpoints expose a loopback capture pin
    GUID mediaCategory;
};

// Fresh MediaCategories GUIDs (one per endpoint role).
static const GUID kMediaCategories[EP_COUNT] = {
    {0xBB60D5C8, 0x7E77, 0x4711, {0xBF, 0x45, 0xB4, 0x81, 0x46, 0x7A, 0x73, 0x8F}}, // System
    {0x19BC3C1A, 0xFE3D, 0x490D, {0xBC, 0x4D, 0xA4, 0x68, 0xFD, 0x88, 0x69, 0x0C}}, // Game
    {0xB936B338, 0x5EFA, 0x402F, {0xA5, 0xE5, 0x21, 0x39, 0xE7, 0xD1, 0x94, 0x1A}}, // Music
    {0x45A96205, 0xFACF, 0x4266, {0x85, 0x52, 0x67, 0xB9, 0x4A, 0x67, 0xB6, 0xE5}}, // Voice Chat
    {0x52699EFD, 0xD517, 0x4DB3, {0x9C, 0xBE, 0x36, 0xFD, 0xC1, 0x53, 0xCA, 0x96}}, // Browser
    {0x469E1F60, 0x5DA0, 0x4787, {0xB5, 0x48, 0x31, 0x56, 0x9F, 0xDE, 0x09, 0xF4}}, // SFX
    {0x60B577DF, 0xF1D6, 0x4606, {0xA0, 0xDA, 0xED, 0x36, 0x07, 0x41, 0x67, 0x2F}}, // Mic FX
    {0x4CBCF2BA, 0xC55C, 0x4B74, {0xB7, 0x72, 0x18, 0x0A, 0x25, 0xC6, 0xFB, 0x42}}, // Stream Mix
    {0xA4B5B128, 0x5601, 0x4E5B, {0x87, 0xCE, 0xA4, 0xE5, 0xE6, 0xCA, 0xD3, 0x68}}, // Aux Mix
};
static const VirtualEndpoint kEndpoints[EP_COUNT] = {
    {EP_SYSTEM,     L"Audiorist System",     false, true,  kMediaCategories[EP_SYSTEM]},
    {EP_GAME,       L"Audiorist Game",       false, true,  kMediaCategories[EP_GAME]},
    {EP_MUSIC,      L"Audiorist Music",      false, true,  kMediaCategories[EP_MUSIC]},
    {EP_VOICE_CHAT, L"Audiorist Voice Chat", false, true,  kMediaCategories[EP_VOICE_CHAT]},
    {EP_BROWSER,    L"Audiorist Browser",    false, true,  kMediaCategories[EP_BROWSER]},
    {EP_SFX,        L"Audiorist SFX",        false, true,  kMediaCategories[EP_SFX]},
    {EP_MIC_FX,     L"Audiorist Mic FX",     true,  false, kMediaCategories[EP_MIC_FX]},
    {EP_STREAM_MIX, L"Audiorist Stream Mix", true,  false, kMediaCategories[EP_STREAM_MIX]},
    {EP_AUX_MIX,    L"Audiorist Aux Mix",    true,  false, kMediaCategories[EP_AUX_MIX]},
};
