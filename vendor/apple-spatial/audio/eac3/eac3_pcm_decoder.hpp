#pragma once
#include "../atmos/apple_atmos_frame.hpp"
#include "../joc/joc_gain_descriptor.hpp"
#include <memory>
#include <optional>

namespace MagicAapSpatial::AppleAtmos {
struct DecodedBaseFrame {
    VerifiedFrame verified;
    unsigned sampleRate=0,samples=0;
    // Planes are in native ID order: L,R,C,LFE,Ls,Rs[,Lrs,Rrs].
    std::vector<unsigned> nativeSpeakerIds;
    std::vector<float> planar;
    // Present only when BED deferred DRC for post-reconstruction application.
    std::optional<std::array<AppleJoc::GainDescriptor,6>> deferredGains;
    std::optional<unsigned> parserClipGain;
    AppleJoc::PacketClassification packet{0,true,true};
    bool hasParameters=true,hasObjects=true,concealed=false;
};
// Requires the patched FFmpeg frame-export decoder; standard FFmpeg is rejected.
// This supplies the JOC downmix, NOT reconstructed Atmos objects.
class Eac3PcmDecoder {
    struct State;
    std::unique_ptr<State> state_;
public:
    Eac3PcmDecoder();
    ~Eac3PcmDecoder();
    Eac3PcmDecoder(const Eac3PcmDecoder&)=delete;
    Eac3PcmDecoder& operator=(const Eac3PcmDecoder&)=delete;
    void Reset();
    DecodedBaseFrame Decode(std::span<const std::uint8_t> syncframe,const AppleEmdf::ProtectionKey& key={});
};
}
