#pragma once
#include <span>
#include <cmath>

namespace MagicAapSpatial::Eac3 {
// bed_decfrm's DCT-IV input permutations. Buffers must not overlap.
inline void PrepareDctInput(std::span<const float,256> input,
    std::span<float,256> output,bool shortBlocks) {
    if(shortBlocks)for(unsigned i=0;i<64;++i) {
        output[2*i]=input[254-4*i];output[2*i+1]=-input[252-4*i];
        output[128+2*i]=input[255-4*i];output[129+2*i]=-input[253-4*i];
    } else for(unsigned i=0;i<128;++i) {
        output[2*i]=input[255-2*i];output[2*i+1]=-input[254-2*i];
    }
}
// Clipping is selected by the caller (native clipped branch: W26 < 2).
// it does not compute DCT-IV, infer its normalization, or select frame paths.
inline void RestoreDctOutput(std::span<const float,256> input,
    std::span<float,256> output,bool shortBlocks,bool clipped) {
    auto clip=[clipped](float x){return clipped?std::fmin(x < -1.0f ? -1.0f : x,1.0f):x;};
    if(shortBlocks)for(unsigned i=0;i<64;++i) {
        output[i]=clip(input[2*i]);output[255-i]=clip(input[2*i+1]);
        output[64+i]=clip(input[128+2*i]);output[191-i]=clip(input[129+2*i]);
    } else for(unsigned i=0;i<128;++i) {
        output[i]=clip(input[2*i]);output[255-i]=clip(input[2*i+1]);
    }
}
}
