#pragma once
#include "../oam/oam_bed.hpp"

namespace MagicAapSpatial::AppleOar {
// oamd_trans_read_oamdi program offsets 240..324. Q12 values are consumed
// by bed_mixer_cbi_gains_get, not by the ordinary bed panner or trim path.
struct BedDownmixProgram {
    bool enabled=false;
    std::array<int,21> gains{};
};
inline void TranslateBedDownmix(const AppleOam::BedObjectMetadata& metadata,
                               unsigned assignments,BedDownmixProgram& program) {
    program.enabled=metadata.Enabled();
    if(!program.enabled)return;
    constexpr std::array<int,9> gain{5786,4868,4096,3446,2900,2440,2053,1453,1029};
    constexpr std::array<int,32> lfe{7715,6876,6129,5462,4868,4339,3867,3446,
        3072,2738,2440,2175,1938,1727,1539,1372,1223,1090,971,866,772,688,
        613,546,487,434,387,345,307,274,244,217};
    const auto& codes=metadata.codes;
    const auto set=[&](unsigned offset,unsigned code) {
        const unsigned index=codes[code];
        program.gains[(offset-244)/4]=index<gain.size()?gain[index]:0;
    };
    set(316,1);set(248,3);
    if(assignments&0x10008)program.gains[20]=codes[5]<lfe.size()?lfe[codes[5]]:0;
    if(assignments&0xc000)set(320,7);
    if(assignments&0xc0)set(244,8);
    if(assignments&0xc00) {
        set(256,10);set(268,9);set(260,11);set(252,13);set(264,12);
    }
    if(assignments&0x3000) {
        set(308,15);set(300,14);set(312,16);set(304,18);set(296,17);
    }
    if(assignments&0x300) {
        set(284,20);set(276,19);set(292,21);set(288,23);set(280,22);
    }
    if(assignments&0x3300)set(272,24);
}
}
