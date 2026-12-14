#pragma once
#include "../oam/oam_object.hpp"
#include "../pcm_presentation.hpp"
namespace MagicAapSpatial::AppleAtmos {
// Portable producer/consumer contract, not an Apple class identity.
struct TimedMetadataPacket {AppleOam::InspectedObjects objects;std::uint32_t offset=0;};
struct SignalPcmBlock {
    unsigned signals=0;
    std::vector<float> planar;
    std::vector<TimedMetadataPacket> metadata;
    std::vector<PresentationDiscard> discards;
    // Explicit portable recovery policy, not an Apple OAR metadata packet.
    bool silence=false,resetRenderer=false;
};
// A source must verify protection before returning metadata and return PCM
// in OAM assignment order, including aligned LFE. False means drained EOF.
// This contract is not implemented by ordinary FFmpeg E-AC-3 bed decoding.
class SignalPcmSource {
public:
    virtual ~SignalPcmSource()=default;
    virtual bool Next(SignalPcmBlock& block)=0;
};
}
