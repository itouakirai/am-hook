#pragma once
#include "../panning/room_layout.hpp"

namespace MagicAapSpatial::AppleOar {
// AudioCodecs get_taper (0x5f0a20). IDs are one-based OAM bed IDs;
// speaker identities are the native, zero-based room identities.
inline float BedTaper(unsigned bed,std::uint16_t assignments,unsigned speaker) {
    constexpr float nearGain=.70794576f, farGain=.5011872f;
    constexpr std::array<unsigned,17> direct{0,1,2,3,4,5,6,7,13,14,17,18,21,22,11,12,3};
    if(bed<1 || bed>17)throw std::invalid_argument("Invalid bed ID");
    if(bed>=9 && bed<=14) {
        const unsigned first=(bed&1)?13:14;
        if(speaker<first || speaker>first+8 || (speaker-first)%2)return 0;
        const unsigned index=(speaker-first)/2;
        constexpr std::array<float,5> front{1,nearGain,farGain,0,0},middle{farGain,nearGain,1,nearGain,farGain},rear{0,0,farGain,nearGain,1};
        return (bed<=10?front:bed<=12?middle:rear)[index];
    }
    const float canonical=speaker==direct[bed-1]?1.f:0.f;
    const bool rears=(assignments&0xc0)!=0,surrounds=(assignments&0x30)!=0;
    if(!rears && !surrounds)return canonical;
    if(bed==5 || bed==6) {
        const bool right=bed==6;
        const unsigned side=right?1:0;
        if(speaker==4+side)return 1;
        if(speaker==11+side && !(assignments&(right?0x8000:0x4000)))return farGain;
        if(rears)return speaker==25+side || speaker==27+side?nearGain:canonical;
        if(speaker==6+side)return .53703177f;
        if(speaker==8)return .28840315f;
        constexpr std::array<float,5> taper{nearGain,.8128305f,.66069347f,.43651584f,.3548134f};
        if(speaker>=25+side && speaker<=33+side && (speaker-25-side)%2==0)return taper[(speaker-25-side)/2];
    } else if(rears && (bed==7 || bed==8)) {
        const unsigned side=bed-7;
        if(speaker==8)return .3548134f;
        if(speaker==29+side || speaker==31+side)return nearGain;
        if(speaker==33+side)return farGain;
    }
    return canonical;
}
// 0x5f54cc: the native room's left-height availability determines the five
// distribution slots for either side; bed presence uses the selected side.
inline std::array<bool,5> HeightBedSlots(ApplePanner::SpeakerMask speakers,
                                        std::uint16_t assignments,unsigned bed) {
    std::array<bool,5> p{};
    for(unsigned i=0;i<5;++i)p[i]=(speakers&(ApplePanner::SpeakerMask(1)<<(13+2*i)))!=0;
    const unsigned side=(bed&1)?0:1;
    const bool front=(assignments&(1u<<(8+side)))!=0;
    const bool middle=(assignments&(1u<<(10+side)))!=0;
    const bool rear=(assignments&(1u<<(12+side)))!=0;
    const bool availableMiddle=!middle && p[2];
    std::array<bool,5> result{};
    if(bed<=10) {
        if(p[0] || p[1] || availableMiddle)result={p[0],p[1],availableMiddle,false,false};
    } else if(bed>=13) {
        if(p[4] || p[3] || availableMiddle)result={false,false,availableMiddle,p[3],p[4]};
    } else {
        const unsigned count=unsigned(p[0])+p[1]+p[2]+p[3]+p[4];
        const bool splitPair=!p[2] && count==2 && !front && !rear && middle &&
                             (p[0] || p[1]) && (p[3] || p[4]);
        if(!splitPair)result={!front&&p[0],(!front||p[0])&&p[1],p[2],(!rear||p[4])&&p[3],!rear&&p[4]};
    }
    return result;
}
}
