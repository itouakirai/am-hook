#pragma once
#include "oam.hpp"

namespace MagicAapSpatial::AppleOam {
struct HeadphoneBlock {
    unsigned renderMode=0;
    bool headTrackingDisabled=true;
};
struct HeadphoneElement {
    unsigned mode=0,blocks=0;
    std::vector<std::vector<HeadphoneBlock>> objects;
};
// AudioCodecs 0x5fd780. Field-group members consume their own bits but
// inherit the first member's values. Keep these controls per metadata block.
template<class Signals>
inline HeadphoneElement ReadHeadphoneElement(PayloadBits& bits,const Signals& signals) {
    HeadphoneElement out;out.mode=bits.Read(3);out.blocks=bits.Read(3)+1;
    if(out.mode>3)throw std::runtime_error("Unsupported OAM headphone metadata mode");
    HeadphoneBlock common;
    if(out.mode==1 || out.mode==2) {
        common.renderMode=out.mode;common.headTrackingDisabled=bits.Read(1)!=0;
    }
    unsigned fieldStart=0;
    for(unsigned object=0;object<signals.size();++object) {
        if(signals[object].type==1 && (object==0 || signals[object-1].type!=1))fieldStart=object;
        std::vector<HeadphoneBlock> blocks;
        for(unsigned block=0;block<out.blocks;++block) {
            auto value=common;
            if(out.mode==3) {
                value.renderMode=bits.Read(2);value.headTrackingDisabled=bits.Read(1)!=0;
                if(signals[object].type==1 && fieldStart<object)value=out.objects[fieldStart][block];
            }
            blocks.push_back(value);
        }
        out.objects.push_back(std::move(blocks));
    }
    return out;
}
}
