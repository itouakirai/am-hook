#pragma once
#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cstdint>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// Wire-order inputs to AudioCodecs ddp_udc_int_drcd_setup (0x39ef4c).
// Keep the native control words until their upstream construction is ported.
struct DecoderGainControl {
    std::uint16_t mode{}, suppress{};
    std::int16_t scalePercent{100}, cutPercent{}, boostPercent{};
};
struct DecoderGainMetadata {
    std::int16_t dialogue{}, compressionPresent{}, compression{};
};
struct DecoderGain {
    float mantissa{};
    std::int16_t exponent{};
};
namespace GainDetail {
inline constexpr std::array<std::int16_t,32> DialogueExponent{
    0,-5,-4,-4,-4,-4,-4,-4,-3,-3,-3,-3,-3,-3,-2,-2,
    -2,-2,-2,-2,-1,-1,-1,-1,-1,-1,0,0,0,0,0,0};
inline constexpr std::array<std::uint32_t,32> DialogueMantissa{
    0x3f800000,0x3f800000,0x3f0facd6,0x3f214518,0x3f3504f3,0x3f4b2ff5,0x3f6411f0,0x3f800000,
    0x3f0facd6,0x3f214518,0x3f3504f3,0x3f4b2ff5,0x3f6411f0,0x3f800000,0x3f0facd6,0x3f214518,
    0x3f3504f3,0x3f4b2ff5,0x3f6411f0,0x3f800000,0x3f0facd6,0x3f214518,0x3f3504f3,0x3f4b2ff5,
    0x3f6411f0,0x3f800000,0x3f0facd6,0x3f214518,0x3f3504f3,0x3f4b2ff5,0x3f6411f0,0x3f800000};
inline float Percent(std::int16_t value) {
    // MADD then signed bitfield extraction, not a division by 100.
    const auto word=std::int16_t((41943*std::int32_t(value)+128)>>8);
    return float(word)*0x1p-15f;
}
}
// dynamicRange is the decoder's signed control word, not a raw eight-bit
// bitstream code. The output remains mantissa/exponent as in the native BED.
// Requires the standard round-to-nearest floating-point environment.
inline DecoderGain SetupDecoderGain(bool adjustment,const DecoderGainControl& control,
    const DecoderGainMetadata& metadata,std::int16_t dynamicRange) {
    if(control.mode && (metadata.dialogue<0 || metadata.dialogue>=32))
        throw std::invalid_argument("E-AC-3 dialogue index out of range");
    float value=0;
    constexpr float Offset=std::bit_cast<float>(0x3deaa800u);
    if(!control.suppress) {
        const float half=float(dynamicRange)*0x1p-15f*.5f;
        if(control.mode>=3 && control.mode<=7) {
            if(metadata.compressionPresent)
                value=float(metadata.compression?metadata.compression:dynamicRange)*0x1p-15f*.5f+Offset;
            else value=half-(adjustment?Offset:0.f);
        } else if(control.mode<=2) {
            value=half;
            if(!(control.mode==2 && dynamicRange<=0 && adjustment)) {
                const float product=value*GainDetail::Percent(dynamicRange>0?control.boostPercent:control.cutPercent);
                value=product+product;
            }
            if(control.mode<2 && adjustment)value-=Offset;
        }
    }
    const std::int32_t fixed=value>=1.f?INT32_MAX:
        std::int32_t(std::nearbyint(std::max(value*0x1p31f,-0x1p31f)));
    const auto fraction=((std::uint32_t(fixed)>>7)&0xfffffu)<<10;
    float mantissa=float(fraction|0x40000000u)*0x1p-31f;
    int exponent=(fixed>>27)+1;
    if(control.mode) {
        exponent+=GainDetail::DialogueExponent[metadata.dialogue];
        mantissa*=std::bit_cast<float>(GainDetail::DialogueMantissa[metadata.dialogue]);
    }
    const float product=mantissa*GainDetail::Percent(control.scalePercent);
    mantissa=product+product;
    const auto bits=std::bit_cast<std::uint32_t>(mantissa);
    const int magnitude=(bits<<1)==0?-127:int((bits>>23)&255)-126;
    const int shift=magnitude>0?0:std::min(-magnitude,60);
    return {mantissa*std::bit_cast<float>(0x3f800000u+(std::uint32_t(shift)<<23)),
        std::int16_t(exponent-shift)};
}
}
