#pragma once
#include "oam.hpp"

namespace MagicAapSpatial::AppleOam {
// Native bed-object parameter slots. Preserve encoded gain indices until the
// destination-specific bed mixer translates them; these are not linear gains.
struct BedObjectMetadata {
    std::array<unsigned,25> codes{0,4,4,4,4,32,0,2,4,9,4,9,9,4,9,4,9,9,4,9,4,9,9,4,4};
    bool Enabled()const noexcept{return codes[0]!=0;}
};
// deserialize_oa_element_bed_object 0x5FE618, defaults 0x5FEE94.
inline BedObjectMetadata ReadBedObjectMetadata(PayloadBits& bits,const ProgramAssignment& assignment) {
    BedObjectMetadata out;auto& c=out.codes;
    if(!(c[0]=bits.Read(1)))return out;
    unsigned mask=0;for(auto bed:assignment.beds)mask|=bed;
    constexpr std::array<unsigned,8> nxGain{0,1,2,3,4,5,6,9};
    const bool first=bits.Read(1)!=0;
    if(first) {
        c[1]=nxGain[bits.Read(3)];c[3]=nxGain[bits.Read(3)];
        if(c[3]<2)throw std::runtime_error("Invalid OAM bed downmix gain");
    }
    const bool second=bits.Read(1)!=0;
    if(second) {
        c[2]=nxGain[bits.Read(3)];c[4]=nxGain[bits.Read(3)];
        if(c[4]<2)throw std::runtime_error("Invalid OAM bed downmix gain");
    }
    if(first || second)c[6]=bits.Read(2);
    if((mask&0x10008) && bits.Read(1))c[5]=bits.Read(5);
    if(!bits.Read(1))return out;
    if((mask&0xc000) && bits.Read(1))c[7]=bits.Read(3)+2;
    if((mask&0xc0) && bits.Read(1))c[8]=bits.Read(3)+2;
    const auto seven=[&](unsigned at) {
        c[at]=c[at+1]=c[at+2]=9;
        if(bits.Read(1))c[at]=bits.Read(3)+2;
        else {const bool first=bits.Read(1)!=0;c[at+(first?1:2)]=bits.Read(3)+2;}
    };
    const auto five=[&](unsigned at) {
        c[at]=c[at+1]=9;const bool first=bits.Read(1)!=0;
        c[at+(first?0:1)]=bits.Read(3)+2;
    };
    for(const auto pair:std::array<std::array<unsigned,2>,3>{{{0xc00,9},{0x3000,14},{0x300,19}}}) {
        if(!(mask&pair[0]))continue;
        if(bits.Read(1))seven(pair[1]);
        if(bits.Read(1))five(pair[1]+3);
    }
    if((mask&0x3300) && bits.Read(1))c[24]=bits.Read(3)+2;
    return out;
}
}
