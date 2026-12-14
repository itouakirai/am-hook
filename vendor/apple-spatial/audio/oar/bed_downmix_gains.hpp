#pragma once
#include "bed_downmix_program.hpp"
#include "../panning/room_layout.hpp"
#include <bit>

namespace MagicAapSpatial::AppleOar {
// Bed assignment bits -> get_bed_internal_index -> A_BED_SPEAKER_LOOKUP.
inline constexpr std::array<unsigned,17> kBedSpeaker{0,1,2,3,4,5,6,7,13,14,17,18,21,22,11,12,3};
// bed_mixer_cbi_gains_get and calculate_gain_{s,rs,tf,tm,tr}_cbi.
// Returns unscaled routing weights; object gain and optional bed distribution
// are applied by the caller. Integer products truncate before Q12 conversion.
inline std::vector<float> BedDownmixGains(ApplePanner::SpeakerMask speakers,
        unsigned channel,unsigned assignments,const BedDownmixProgram& program) {
    if(channel>=kBedSpeaker.size())throw std::invalid_argument("Invalid CBI bed channel");
    const auto& g=program.gains;
    std::vector<float> result(std::popcount(speakers));
    const auto present=[&](unsigned id){return (speakers&(ApplePanner::SpeakerMask(1)<<id))!=0;};
    const auto put=[&](unsigned id,float value) {
        if(!present(id))throw std::runtime_error("CBI downmix requires an absent output speaker");
        result[std::popcount(speakers&((ApplePanner::SpeakerMask(1)<<id)-1))]=value;
    };
    const auto q=[](int value){return (float(value)/32768.f)*8.f;};
    const auto product=[](int a,int b){return int(std::int64_t(a)*b/4096);};
    const auto frontRear=[&](unsigned nearest,unsigned middle,unsigned rear,unsigned side,unsigned front,bool back) {
        if(present(nearest)){put(nearest,1);return;}
        if(present(middle)){put(middle,q(g[7]));return;}
        const unsigned first=back?14:8,second=back?16:10,last=back?17:12;
        const unsigned fiveFront=back?13:9,fiveSide=back?15:11;
        if(present(rear)) {
            put(front,q(g[first]));put(side,q(g[second]));put(rear,q(g[last]));
        } else if(present(side)) {
            put(front,q(g[fiveFront]));put(side,q(g[fiveSide]));
        } else put(front,q(g[fiveFront]?g[fiveFront]:product(g[fiveSide],g[1])));
    };
    const auto middle=[&](unsigned frontHeight,unsigned nearHeight,unsigned farHeight,unsigned rearHeight,
                           unsigned rear,unsigned side,unsigned front) {
        const bool a=present(frontHeight),b=present(nearHeight),c=present(farHeight),d=present(rearHeight);
        const float halfPower=std::bit_cast<float>(std::uint32_t(1060453359));
        const float nearPower=std::bit_cast<float>(std::uint32_t(1063104471));
        const float farPower=std::bit_cast<float>(std::uint32_t(1056965187));
        if(b&&c){put(nearHeight,halfPower);put(farHeight,halfPower);}
        else if(b&&d){put(nearHeight,nearPower);put(rearHeight,farPower);}
        else if(a&&c){put(frontHeight,farPower);put(farHeight,nearPower);}
        else if(a&&d){put(frontHeight,halfPower);put(rearHeight,halfPower);}
        else if(a||b||c||d)put(b?nearHeight:c?farHeight:a?frontHeight:rearHeight,1);
        else if(present(rear)){put(side,q(g[3]));put(rear,q(g[4]));put(front,q(g[6]));}
        else if(present(side)){put(front,q(g[5]));put(side,q(g[2]));}
        else put(front,q(g[5]?g[5]:product(g[2],g[1])));
    };
    const unsigned id=channel+1,target=kBedSpeaker[channel];
    if(present(target)) {
        const bool missingRear=(id==5 || id==6) && (assignments&0xc0) && !present(6) && !present(7);
        put(target,missingRear?q(g[0]):1.f);
    } else switch(id) {
    case 3:put(0,q(g[18]));put(1,q(g[18]));break;
    case 4:case 17:put(0,q(g[20]));put(1,q(g[20]));break;
    case 5:case 6: {
        const unsigned side=id-5;
        put(side,q((assignments&0xc0) && !present(6+side)?product(g[0],g[1]):g[1]));break;
    }
    case 7:case 8: {
        const unsigned side=id-7;
        if(present(4+side))put(4+side,q(g[0]));
        else put(side,q(product(g[0],g[1])));
        break;
    }
    case 9:frontRear(15,17,6,4,0,false);break;
    case 10:frontRear(16,18,7,5,1,false);break;
    case 11:middle(13,15,19,21,6,4,0);break;
    case 12:middle(14,16,20,22,7,5,1);break;
    case 13:frontRear(19,17,6,4,0,true);break;
    case 14:frontRear(20,18,7,5,1,true);break;
    case 15:put(0,q(g[19]));break;
    case 16:put(1,q(g[19]));break;
    default:break;
    }
    return result;
}
}
