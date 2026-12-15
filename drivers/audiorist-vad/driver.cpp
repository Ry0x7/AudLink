// DriverEntry for AudioristVAD. Registers the PortCls adapter + WaveRT
// miniport factories. Topology (pins/nodes per endpoint in endpoints.h) is
// declared by the miniport; see minwavert.cpp.
#include "driver.h"

NTSTATUS CreateAudioristMiniportWaveRT(PCONTEXT Context, REFGUID Interface,
                                       PUNKNOWN OuterUnknown,
                                       PUNKNOWN* Miniport);

// Audiorist-owned COM identities for the adapter/miniport objects.
DEFINE_GUID(CLSID_AudioristAdapter,
    0xA35BB5AB, 0x49BA, 0x4108, {0xBC, 0x23, 0x7E, 0xA0, 0x10, 0x1C, 0xCF, 0x60});
DEFINE_GUID(CLSID_AudioristMiniportWaveRT,
    0x48899412, 0x828E, 0x48D8, {0x96, 0x09, 0x38, 0x55, 0x43, 0xA9, 0x80, 0xD1});

extern "C" NTSTATUS DriverEntry(PDRIVER_OBJECT DriverObject, PUNICODE_STRING RegistryPath)
{
    NTSTATUS status = PcInitialize(DriverObject, RegistryPath);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    status = PcRegisterAdapterWithPnp(DriverObject, CLSID_AudioristAdapter,
                                      nullptr, nullptr, 0);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    status = PcRegisterMiniportWithPnp(DriverObject, CLSID_AudioristMiniportWaveRT,
                                       nullptr, IID_IMiniportWaveRT,
                                       reinterpret_cast<PFNCREATEI>(CreateAudioristMiniportWaveRT),
                                       nullptr);
    return status;
}
