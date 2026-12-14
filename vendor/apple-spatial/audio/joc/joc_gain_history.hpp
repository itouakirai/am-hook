#pragma once
#include "joc_output_gain.hpp"
#include "joc_gain_descriptor.hpp"
#include <algorithm>

namespace MagicAapSpatial::AppleJoc {
struct GainHistory {
    // mainprogram_process's first 288 bytes: 12 primary descriptors,
    // 11 mirrored descriptors, then the most recent nonzero descriptor.
    std::array<GainDescriptor,24> descriptors{};
    GainHistory(){InitializeGains();}
    // jocd_open 0x3AA8F4..0x3AA96C initializes only these fields.
    // Preserve opaque descriptor words when explicitly reinitializing.
    void InitializeGains() noexcept {
        for(auto& d:descriptors){d.exponent=1;d.mantissa=0.5f;}
    }
    void Prepare(std::span<const GainDescriptor> incoming) {
        if(incoming.size()>6)throw std::invalid_argument("JOC gain block count");
        for(unsigned i=0;i<incoming.size();++i) {
            const auto& d=incoming[i];
            if(d.mantissa!=0.f)descriptors[23]=d;
            descriptors[6+i]=descriptors[23];
        }
        std::copy_n(descriptors.begin()+6,incoming.size(),descriptors.begin()+17);
        const auto level=[](const GainDescriptor& d) {
            const float v=d.mantissa*std::bit_cast<float>(0x3f800000u+(std::uint32_t(std::uint16_t(d.exponent))<<23));
            return std::fmin(v < -1.f ? -1.f : v,1.f);
        };
        if(level(descriptors[5])>level(descriptors[6])) {
            descriptors[5]=descriptors[6];descriptors[16]=descriptors[5];
        }
    }
    // mainprogram_process 0x38C8F0..0x38C984. Shift fixed-size histories
    // after rendering; retain the last nonzero descriptor at slot 23.
    void Advance(unsigned blocks) {
        if(blocks>6)throw std::invalid_argument("JOC gain advancement count");
        // Native loads the complete source before writing overlapping data.
        std::array<GainDescriptor,6> primary;
        std::array<GainDescriptor,5> mirrored;
        std::copy_n(descriptors.begin()+blocks,6,primary.begin());
        std::copy_n(descriptors.begin()+12+blocks,5,mirrored.begin());
        std::copy(primary.begin(),primary.end(),descriptors.begin());
        std::copy(mirrored.begin(),mirrored.end(),descriptors.begin()+12);
    }
    // Apply the primary descriptor sequence to explicitly supplied output
    // planes. The caller owns which planes/mode require this stage.
    void ApplyPlanar(std::span<float> pcm,unsigned channels,unsigned blocks) const {
        if(blocks>6 || channels==0 || pcm.size()!=std::size_t(channels)*blocks*256)
            throw std::invalid_argument("JOC gain planar shape");
        for(unsigned channel=0;channel<channels;++channel)for(unsigned b=0;b<blocks;++b) {
            const auto& oldGain=descriptors[b];const auto& newGain=descriptors[b+1];
            ApplyOutputGain(pcm.subspan((std::size_t(channel)*blocks+b)*256,256),
                {oldGain.exponent,oldGain.mantissa},{newGain.exponent,newGain.mantissa});
        }
    }
};
}
