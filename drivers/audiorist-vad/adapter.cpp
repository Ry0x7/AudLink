// PortCls adapter: exposes the WaveRT miniport over the Audiorist
// root-enumerated device (ROOT\AUDIORIST_VAD). The adapter owns one
// EndpointState per virtual endpoint; render pins push into the ring and
// loopback/capture pins pop from the same ring (see driver.h FloatRing).
#include "driver.h"

class CAdapter final : public IAdapterCommon, public CUnknown {
public:
    DECLARE_STD_UNKNOWN();
    DEFINE_STD_CONSTRUCTOR(CAdapter);

    STDMETHODIMP_(NTSTATUS) Init(PUNKNOWN) override { return STATUS_SUCCESS; }
    STDMETHODIMP_(void) CalcWorkingResourceList(PRESOURCELIST* Out) override
    {
        if (Out) { *Out = nullptr; }
    }

    EndpointState& State(EndpointId id) { return states_[id]; }

private:
    EndpointState states_[EP_COUNT];
};
STD_CREATEOBJEXT(CAdapter);

NTSTATUS CreateAudioristAdapter(PCONTEXT Context, REFGUID Interface,
                                PUNKNOWN OuterUnknown, PUNKNOWN* Object)
{
    // PortCls calls this with the port driver's context; keep it simple:
    // the adapter is a stateless factory holder for the endpoint rings.
    return StdCreateCommonObject<CAdapter>(Context, Interface, OuterUnknown, Object);
}
