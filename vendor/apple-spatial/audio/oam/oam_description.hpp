#pragma once
#include "oam.hpp"

namespace MagicAapSpatial::AppleOam {
struct ObjectDescription {
    unsigned blocks{};
    // Preserve native indication codes; these are not gain values.
    std::vector<std::vector<unsigned>> dialogue;
};
// deserialize_oa_element_object_description, AudioCodecs 0x5FDC50.
inline ObjectDescription ReadObjectDescription(PayloadBits& bits,unsigned signals,unsigned expectedBlocks=0) {
    ObjectDescription out;out.blocks=bits.Read(3)+1;
    if(expectedBlocks && expectedBlocks!=out.blocks)
        throw std::runtime_error("OAM description/object timing block mismatch");
    out.dialogue.assign(signals,std::vector<unsigned>(out.blocks));
    if(!bits.Read(1))return out;
    const unsigned mode=bits.Read(2);
    if(mode==0) {
        for(auto& object:out.dialogue)for(auto& value:object)value=bits.Read(1)?1:2;
    } else if(mode==1) {
        const bool extended=bits.Read(1)!=0;
        constexpr std::array<unsigned,4> indications{2,1,3,0};
        for(auto& object:out.dialogue)for(auto& value:object) {
            const unsigned code=bits.Read(2);value=indications[code];
            if(code==2 && extended)bits.Read(5);
        }
    } else {
        unsigned bytes=bits.Read(5)+1;
        if(bits.Read(1)) {
            unsigned value=0;bool ended=false;
            for(unsigned group=0;group<3;++group) {
                value+=bits.Read(2);
                if(!bits.Read(1)){ended=true;break;}
                value=(value+1)<<2;
            }
            if(!ended)throw std::runtime_error("OAM description length exceeds three groups");
            bytes+=value+1;
        }
        for(unsigned i=0;i<bytes;++i)bits.Read(8);
    }
    return out;
}
}
