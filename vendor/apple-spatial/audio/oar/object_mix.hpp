#pragma once
#include <cmath>
#include <cstdint>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::AppleObjectMix {
// AudioCodecs oar_process_safe (0x5f1ef4). This is the final object-to-speaker
// accumulator, not the OAM parser or the point/size panner that supplies gains.
inline constexpr unsigned kBlock32 = 32;
inline constexpr unsigned kBlock40 = 40;
struct GainState {
    float current = 0;
    float deltaPerBlock = 0;
    float target = 0;
    std::uint32_t remainingBlocks = 0;
};
inline unsigned RampBlocks(unsigned renderRateSamples,unsigned blockSamples) {
    if(blockSamples!=kBlock32 && blockSamples!=kBlock40)
        throw std::invalid_argument("Invalid OAR ramp block size");
    // oar_process_safe rounds to nearest block, with exact half rounding down.
    return unsigned((std::uint64_t(renderRateSamples)+blockSamples/2-1)/blockSamples);
}
inline bool PrepareGain(GainState& gain,float target,unsigned rampBlocks,bool metadataChanged) {
    constexpr float SilenceThreshold=1e-6f,SnapThreshold=1e-4f;
    gain.target=target;
    if(std::abs(target)<SilenceThreshold && std::abs(gain.current)<SilenceThreshold)return false;
    if(std::abs(target-gain.current)<SnapThreshold) {
        gain.current=target;gain.remainingBlocks=0;
    } else if(metadataChanged) {
        gain.remainingBlocks=rampBlocks;
        if(rampBlocks)gain.deltaPerBlock=(target-gain.current)*(1.f/float(rampBlocks));
    }
    return true;
}
inline void Accumulate(std::span<const float> object, std::span<float> speaker,
                       GainState& gain) {
    const auto size = object.size();
    if ((size != kBlock32 && size != kBlock40) || speaker.size() != size)
        throw std::invalid_argument("Apple object mixer requires a 32 or 40 sample block");
    if (gain.remainingBlocks) {
        for (unsigned i = 0; i < size; ++i) {
            // Tables 0x913cc0/0x913d40 contain round-to-float(i / blockSize).
            // Native VMUL+VADD are separate; only the accumulation is fused.
            volatile float step = (float(i) / float(size)) * gain.deltaPerBlock;
            const float value = gain.current + step;
            speaker[i] = std::fma(object[i], value, speaker[i]);
        }
        gain.current += gain.deltaPerBlock;
        --gain.remainingBlocks;
    } else {
        for (unsigned i = 0; i < size; ++i)
            speaker[i] = std::fma(object[i], gain.target, speaker[i]);
        gain.current = gain.target;
    }
}
}
