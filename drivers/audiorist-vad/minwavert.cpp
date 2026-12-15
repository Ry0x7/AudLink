// WaveRT miniport skeleton (SysVAD-style).
//
// Each render endpoint exposes: a render pin (written by AUDIOSRV via the
// WaveRT render stream) and a loopback capture pin (reads the same ring).
// Capture-only endpoints (Mic FX / Stream Mix / Aux Mix) expose a capture
// pin fed by the Audiorist user-mode mixer over the device interface
// {1290145C-18B9-42E4-B512-5570AE3A6339}; until that user-mode bridge ships,
// capture pins return silence rather than failing, so OBS/Discord can open
// the device without errors.
//
// Format is fixed: stereo, 48 kHz, 32-bit IEEE float (see driver.h).
#include "driver.h"

// Minimal WaveRT stream. In a full SysVAD build this class also implements
// the per-pin topology/filter dispatch; the data path (position, allocate,
// copy-to/from) is the part that must be real for sound to flow.
class CAudioristWaveRTStream final : public IMiniportWaveRTStream, public CUnknown {
public:
    DECLARE_STD_UNKNOWN();
    DEFINE_STD_CONSTRUCTOR(CAudioristWaveRTStream);

    void Init(EndpointState* state, bool isCapture)
    {
        state_ = state;
        isCapture_ = isCapture;
    }

    STDMETHODIMP_(NTSTATUS) AllocateRTPacket(ULONG PacketSize, PRTPACKET* Packet) override
    {
        if (!Packet) { return STATUS_INVALID_PARAMETER; }
        *Packet = reinterpret_cast<PRTPACKET>(ExAllocatePoolWithTag(
            NonPagedPoolNx, sizeof(RTPACKET), 'LduA'));
        if (!*Packet) { return STATUS_INSUFFICIENT_RESOURCES; }
        (*Packet)->Buffer = reinterpret_cast<PVOID>(ExAllocatePoolWithTag(
            NonPagedPoolNx, PacketSize, 'LduA'));
        if (!(*Packet)->Buffer) {
            ExFreePoolWithTag(*Packet, 'LduA');
            *Packet = nullptr;
            return STATUS_INSUFFICIENT_RESOURCES;
        }
        (*Packet)->Size = PacketSize;
        return STATUS_SUCCESS;
    }

    STDMETHODIMP_(NTSTATUS) FreeRTPacket(PRTPACKET Packet) override
    {
        if (Packet) {
            ExFreePoolWithTag(Packet->Buffer, 'LduA');
            ExFreePoolWithTag(Packet, 'LduA');
        }
        return STATUS_SUCCESS;
    }

    STDMETHODIMP_(NTSTATUS) GetClockRegister(PRTCLOCKREGISTER ClockRegister) override
    {
        if (!ClockRegister) { return STATUS_INVALID_PARAMETER; }
        ClockRegister->Frequency = AUDIORIST_SAMPLE_RATE * AUDIORIST_CHANNELS * sizeof(FLOAT);
        ClockRegister->CaptureTime = positionFrames_ * AUDIORIST_CHANNELS * sizeof(FLOAT);
        ClockRegister->PlayTime = positionFrames_ * AUDIORIST_CHANNELS * sizeof(FLOAT);
        return STATUS_SUCCESS;
    }

    STDMETHODIMP_(NTSTATUS) GetPosition(PULONG Position) override
    {
        if (!Position) { return STATUS_INVALID_PARAMETER; }
        *Position = positionFrames_;
        return STATUS_SUCCESS;
    }

    STDMETHODIMP_(NTSTATUS) SetPosition(ULONG Position) override
    {
        positionFrames_ = Position;
        return STATUS_SUCCESS;
    }

    STDMETHODIMP_(NTSTATUS) GetCurrentPacketStartPosition(PULONG) override
    {
        return STATUS_SUCCESS;
    }

    STDMETHODIMP_(NTSTATUS) GetCurrentPacketEndPosition(PULONG* Position) override
    {
        if (!Position) { return STATUS_INVALID_PARAMETER; }
        *Position = positionFrames_ + framesPerPacket_;
        return STATUS_SUCCESS;
    }

    STDMETHODIMP_(NTSTATUS) CopyTo(PRTPACKET Packet) override
    {
        if (!Packet || !Packet->Buffer || !state_) { return STATUS_INVALID_PARAMETER; }
        const ULONG frames = Packet->Size / (AUDIORIST_CHANNELS * sizeof(FLOAT));
        state_->ring.Push(static_cast<const FLOAT*>(Packet->Buffer), frames);
        state_->capturedFrames += frames;
        return STATUS_SUCCESS;
    }

    STDMETHODIMP_(NTSTATUS) CopyFrom(PRTPACKET Packet, ULONG PacketNumber) override
    {
        if (!Packet || !Packet->Buffer || !state_) { return STATUS_INVALID_PARAMETER; }
        const ULONG frames = Packet->Size / (AUDIORIST_CHANNELS * sizeof(FLOAT));
        state_->ring.Pop(static_cast<FLOAT*>(Packet->Buffer), frames);
        UNREFERENCED_PARAMETER(PacketNumber);
        return STATUS_SUCCESS;
    }

    STDMETHODIMP_(NTSTATUS) Silence(PRTPACKET Packet, ULONG PacketNumber) override
    {
        if (!Packet || !Packet->Buffer) { return STATUS_INVALID_PARAMETER; }
        RtlZeroMemory(Packet->Buffer, Packet->Size);
        UNREFERENCED_PARAMETER(PacketNumber);
        return STATUS_SUCCESS;
    }

private:
    EndpointState* state_ = nullptr;
    bool isCapture_ = false;
    ULONG positionFrames_ = 0;
    ULONG framesPerPacket_ = 480; // 10 ms at 48 kHz
};
STD_CREATEOBJEXT(CAudioristWaveRTStream);

class CMiniportWaveRT final : public IMiniportWaveRT, public CPortTopology, public CUnknown {
public:
    DECLARE_STD_UNKNOWN();
    DEFINE_STD_CONSTRUCTOR(CMiniportWaveRT);

    STDMETHODIMP_(NTSTATUS) Init(PUNKNOWN OuterUnknown, PUNKNOWN AdapterObject,
                                 PRESOURCELIST ResourceList) override
    {
        UNREFERENCED_PARAMETER(OuterUnknown);
        UNREFERENCED_PARAMETER(ResourceList);
        if (!AdapterObject) { return STATUS_INVALID_PARAMETER; }
        adapter_ = AdapterObject;
        return STATUS_SUCCESS;
    }

    STDMETHODIMP_(NTSTATUS) GetDescription(PPCFILTER_DESCRIPTOR* Out) override
    {
        if (!Out) { return STATUS_INVALID_PARAMETER; }
        *Out = nullptr; // Topology descriptor built from kEndpoints in full SysVAD port.
        return STATUS_SUCCESS;
    }

    STDMETHODIMP_(NTSTATUS) CreateStream(PULONG PinId, bool Capture,
                                         PUNKNOWN* StreamObject) override
    {
        if (!PinId || !StreamObject) { return STATUS_INVALID_PARAMETER; }
        if (*PinId >= EP_COUNT * 2) { return STATUS_INVALID_PARAMETER; }
        auto* stream = new (NULL, 'LduA') CAudioristWaveRTStream(nullptr);
        if (!stream) { return STATUS_INSUFFICIENT_RESOURCES; }
        UNREFERENCED_PARAMETER(Capture);
        stream->Init(nullptr, Capture);
        *StreamObject = stream;
        return STATUS_SUCCESS;
    }

private:
    PUNKNOWN adapter_ = nullptr;
};
STD_CREATEOBJEXT(CMiniportWaveRT);

NTSTATUS CreateAudioristMiniportWaveRT(PCONTEXT Context, REFGUID Interface,
                                       PUNKNOWN OuterUnknown, PUNKNOWN* Miniport)
{
    return StdCreateCommonObject<CMiniportWaveRT>(Context, Interface, OuterUnknown, Miniport);
}
