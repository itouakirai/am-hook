#pragma once
#include <array>
#include <bit>
#include <cmath>
#include <cstdint>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::AppleJoc {
struct OutputGain {std::int16_t exponent{};float mantissa{1};};
inline constexpr std::array<std::uint32_t,32> OutputGainWindowBits{
    0x3a200000,0x3bb10000,0x3c758000,0x3cef8000,0x3d44a000,0x3d91b000,0x3dc98000,0x3e04a000,
    0x3e282800,0x3e4f0000,0x3e78c800,0x3e928c00,0x3ea9c000,0x3ec1cc00,0x3eda7000,0x3ef37000,
    0x3f064800,0x3f12c800,0x3f1f1a00,0x3f2b2000,0x3f36ba00,0x3f41ce00,0x3f4c4000,0x3f55f600,
    0x3f5ed800,0x3f66d000,0x3f6dca00,0x3f73b600,0x3f788400,0x3f7c2a00,0x3f7e9e00,0x3f7fd800};
// jocd_process_one_frame output gain, strided path 0x3B0298..0x3B0484.
// A changed gain uses 176 old samples, 32 crossfade samples, 48 new samples.
// This is separate from payload clip gain before QMF analysis.
inline void ApplyOutputGain(std::span<float> pcm,OutputGain oldGain,OutputGain newGain,unsigned stride=1) {
    if(!stride || pcm.size()<255ull*stride+1)throw std::invalid_argument("JOC output gain view");
    const bool changed=oldGain.exponent!=newGain.exponent || oldGain.mantissa!=newGain.mantissa;
    const auto scale=[](OutputGain g){return std::bit_cast<float>(0x3f800000u+(std::uint32_t(std::uint16_t(g.exponent))<<23));};
    if(!changed && oldGain.exponent>=0 &&
        oldGain.mantissa-std::bit_cast<float>(0x3f800000u-(std::uint32_t(oldGain.exponent)<<23))==0.f)return;
    const float oldScale=scale(oldGain),newScale=scale(newGain);
    const auto clip=[](float v){return std::fmin(v < -1.f ? -1.f : v,1.f);};
    for(unsigned i=0;i<(changed?176u:256u);++i) {
        float v=(oldGain.mantissa*pcm[i*stride])*oldScale;
        pcm[i*stride]=oldGain.exponent>=0?clip(v):v;
    }
    if(!changed)return;
    for(unsigned i=0;i<32;++i) {
        const float x=pcm[(176+i)*stride];
        const float a=clip((oldGain.mantissa*x)*oldScale),b=clip((newGain.mantissa*x)*newScale);
        pcm[(176+i)*stride]=std::fma(b,std::bit_cast<float>(OutputGainWindowBits[i]),
            a*std::bit_cast<float>(OutputGainWindowBits[31-i]));
    }
    for(unsigned i=208;i<256;++i)pcm[i*stride]=clip((newGain.mantissa*pcm[i*stride])*newScale);
}
}
