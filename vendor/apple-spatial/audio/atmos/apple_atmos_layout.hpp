#pragma once
#include "../panning/room_layout.hpp"
#include <bit>

namespace MagicAapSpatial::AppleAtmos {
// speaker_config_init, AudioCodecs 0x5f3f94. Decoder configuration bits
// enable pairs (or single C/LFE/Cs), not individual panner speaker IDs.
constexpr ApplePanner::SpeakerMask ExpandSpeakerConfiguration(std::uint32_t packed) {
    constexpr std::array<ApplePanner::SpeakerMask,18> groups{
        0x3,0x4,0x8,0x30,0xc0,0x100,0x600,0x1800,0x6000,
        0x18000,0x60000,0x180000,0x600000,0x1800000,0x6000000,
        0x18000000,0x60000000,0x80000000};
    ApplePanner::SpeakerMask result=0;
    for(unsigned bit=0;bit<groups.size();++bit)if(packed&(1u<<bit))result|=groups[bit];
    return result;
}
struct DecoderLayout {std::uint32_t tag,configuration;};
// Parallel tables at 0x63bf40 and 0x63bf58, copied by InternalConstructor.
inline constexpr std::array<DecoderLayout,5> DecoderLayouts{{
    {8388616,31},{12713992,1039},{12779530,2575},{12845066,1055},{12582924,2591}}};
inline constexpr DecoderLayout Atmos714=DecoderLayouts[4];
static_assert(std::popcount(ExpandSpeakerConfiguration(Atmos714.configuration))==12);
struct LayoutTrim {unsigned layout;float automaticDb;};
// omg_panner_init 0x5eecb8 counts left-side pairs, including for asymmetric
// masks. Table 0x913868 is indexed by height category then surround category.
inline LayoutTrim TrimForSpeakers(ApplePanner::SpeakerMask speakers) {
    const auto present=[&](unsigned id){return unsigned((speakers>>id)&1);};
    unsigned heights=0,surrounds=0;
    for(unsigned id:{13,15,17,19,21})heights+=2*present(id);
    for(unsigned id:{11,25,4,27,29,6,31,33})surrounds+=2*present(id);
    surrounds+=present(8);
    const unsigned h=heights==0?0:heights==2?1:2;
    const unsigned s=surrounds==0?0:(surrounds&~1u)==2?1:2;
    const float attenuation=4.5f-.375f*float(std::min(heights,4u))-.75f*float(std::min(surrounds,4u));
    return {3*h+s,-std::max(attenuation,0.f)};
}
}
