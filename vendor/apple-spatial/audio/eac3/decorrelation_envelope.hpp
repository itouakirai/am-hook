#pragma once
#include <bit>
#include <cmath>
#include <cstdint>

namespace MagicAapSpatial::Eac3 {
// Per-channel, per-subband BED histories at +3652/+4204/+4756/+5308.
// bed_decfrm 0x379384..0x3793E8. Input energies come from the selected
// current and delayed all-pass planes; this does not select those planes.
struct DecorrelationEnvelope {
    float average=0,peak=0,difference=0,attenuation=1;
    void Update(float currentEnergy,float delayedEnergy) noexcept {
        constexpr float decay=std::bit_cast<float>(std::uint32_t(0x3f475f70));
        constexpr float ratio=std::bit_cast<float>(std::uint32_t(0x3f2aaaab));
        const float nextAverage=std::fma(currentEnergy,.5f,average*.5f);
        const float threshold=nextAverage*ratio;
        const float decayed=peak*decay;
        const float nextPeak=decayed<delayedEnergy?delayedEnergy:decayed;
        const float nextDifference=std::fma(nextPeak-currentEnergy,.5f,difference*.5f);
        attenuation=threshold<nextDifference?threshold/nextDifference:1.f;
        average=nextAverage;peak=nextPeak;difference=nextDifference;
    }
};
}
