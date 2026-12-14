#pragma once
#include "point_panner.hpp"
#include "../oar/oar_gain.hpp"
#include <algorithm>
#include <cstdint>
#include <map>
namespace MagicAapSpatial::ApplePanner {
inline constexpr std::array<std::array<int,4>,35> NativeSpeakerPositions{{
{0,0,0,35},
{32767,0,0,35},
{16384,0,0,35},
{-1,-1,-1,35},
{0,16384,0,6},
{32767,16384,0,7},
{0,32767,0,35},
{32767,32767,0,35},
{16384,32767,0,35},
{5285,0,0,23},
{27483,0,0,24},
{0,5285,0,35},
{32767,5285,0,35},
{7928,0,32767,35},
{24840,0,32767,35},
{7928,7928,32767,35},
{24840,7928,32767,35},
{7928,16384,32767,35},
{24840,16384,32767,35},
{7928,24840,32767,35},
{24840,24840,32767,35},
{7928,32767,32767,35},
{24840,32767,32767,35},
{11099,0,0,35},
{21669,0,0,35},
{0,11099,0,35},
{32767,11099,0,35},
{0,21669,0,35},
{32767,21669,0,35},
{0,27483,0,27},
{32767,27483,0,28},
{5285,32767,0,35},
{27483,32767,0,35},
{11099,32767,0,31},
{21669,32767,0,32}
}};
using SpeakerMask=std::uint64_t;
inline SpeakerMask SpeakerSet(std::initializer_list<unsigned> ids) {
    SpeakerMask mask=0;for(auto id:ids)mask|=SpeakerMask(1)<<id;return mask;
}
inline SpeakerMask RoomZoneMask(SpeakerMask present,unsigned configuration) {
    const auto front=SpeakerSet({0,1,2,9,10,23,24});
    const auto side=SpeakerSet({25,26,27,28,11,12,4,5});
    const auto back=SpeakerSet({6,7,29,30,31,32,8,33,34});
    const auto surround=SpeakerSet({4,5,25,26,27,28,6,7,29,30,31,32,8,33,34});
    const auto full=SpeakerSet({0,1,2,4,5,6,7,8,9,10,11,12,25,26,27,28,29,30,31,32,23,24,33,34});
    const auto height=SpeakerSet({13,14,15,16,17,18,19,20,21,22});
    const bool hasBack=(present&(back&~SpeakerSet({8})))!=0;
    SpeakerMask mask=height;
    switch(configuration) {
    case 1:mask|=front|side;break;
    case 2:mask|=front|back;if(!hasBack)mask|=SpeakerSet({4,5});break;
    case 3:
        mask|=SpeakerSet({6,7,31,32,8,33,34});
        if(!hasBack)mask|=SpeakerSet({4,5});
        mask|=(present&SpeakerSet({2}))?SpeakerSet({2}):SpeakerSet({0,1});break;
    case 4:mask|=front;break;
    case 5:mask|=(present&surround)?surround:full;break;
    case 6:mask=front|SpeakerSet({13,14,15,16,11,12});break;
    default:mask|=full;break;
    }
    return mask&present;
}
inline Position SpeakerPosition(unsigned id,SpeakerMask present,bool wideHeight=false) {
    if(id>=NativeSpeakerPositions.size())throw std::invalid_argument("Invalid native speaker id");
    const auto& entry=NativeSpeakerPositions[id];
    std::array<int,3> p{entry[0],entry[1],entry[2]};
    if(entry[3]!=35 && !(present&(SpeakerMask(1)<<entry[3]))) {
        switch(id) {
        case 4:p={0,32767,0};break;case 5:p={32767,32767,0};break;
        case 9:p={7928,0,0};break;case 10:p={24840,0,0};break;
        case 29:p={0,24840,0};break;case 30:p={32767,24840,0};break;
        case 33:p={7928,32767,0};break;default:p={24840,32767,0};break;
        }
    }
    if(wideHeight && p[2]>0)p[0]=p[0]<=16384?0:32767;
    return {float(p[0])/32768.f,float(p[1])/32768.f,float(p[2])/32768.f};
}
struct RoomLayout {
    std::vector<Position> positions;
    std::vector<unsigned> outputIndices;
    Layer floor,ceiling;
    unsigned dimensions=0;
    bool warpFloor=false;
    PointPanner Point()const{return PointPanner(positions,floor,ceiling,dimensions);}
};
inline RoomLayout BuildRoom(SpeakerMask present,unsigned zone,bool warp=true,bool wideHeight=false) {
    if(present>>35)throw std::invalid_argument("Invalid native speaker mask");
    const auto selected=RoomZoneMask(present,AppleOar::ZoneConfiguration(zone));
    RoomLayout out;unsigned output=0;
    std::array<std::map<float,Row>,2> layers;
    for(unsigned id=0;id<35;++id)if(present&(SpeakerMask(1)<<id)) {
        if(selected&(SpeakerMask(1)<<id)) {
            const auto p=SpeakerPosition(id,present,wideHeight);
            const auto index=unsigned(out.positions.size());
            out.positions.push_back(p);out.outputIndices.push_back(output);
            layers[p[2]<.5f?0:1][p[1]].push_back(index);
        }
        ++output;
    }
    for(unsigned layer=0;layer<2;++layer)for(auto& [y,row]:layers[layer]) {
        std::stable_sort(row.begin(),row.end(),[&](unsigned a,unsigned b){return out.positions[a][0]<out.positions[b][0];});
        (layer?out.ceiling:out.floor).push_back(std::move(row));
    }
    out.dimensions=!out.ceiling.empty()?3:out.floor.empty()?0:out.floor.size()==1?1:2;
    out.warpFloor=warp && !(present&0x18c0) && (present&0x130);
    return out;
}
inline unsigned OamZoneToRenderer(unsigned zone) {
    constexpr std::array<unsigned,6> conversion{3,2,4,1,5,6};
    return zone>=1 && zone<=6?conversion[zone-1]:0;
}
}

