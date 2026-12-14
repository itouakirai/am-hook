#pragma once
#include "window_overlap.hpp"
#include <array>
#include <cstdint>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// bed_concealpcm 0x37B518 keeps the last post-transform block, not the last
// output PCM. Its limit counts concealed 256-sample blocks, not syncframes.
struct PcmConcealmentState {
    std::array<std::array<float,256>,6> transformed{};
    std::int16_t repeatedBlocks=0;
    // BED_run resets this for FED status <= 1. Do not reset merely because
    // a partially damaged frame contains one successfully decoded block.
    void ResetRepeatCount() { repeatedBlocks=0; }
    void ConcealBlock(int repeatLimit,unsigned channels,
        std::span<std::array<float,128>* const> overlap,
        std::span<std::array<float,256>,6> output) {
        if(channels>transformed.size() || overlap.size()<channels)throw std::invalid_argument("Concealment channel count");
        if(repeatLimit>=0) {
            if(repeatLimit<=repeatedBlocks)transformed={};
            else repeatedBlocks=std::int16_t(std::uint16_t(repeatedBlocks)+1u);
        }
        for(unsigned ch=0;ch<channels;++ch) {
            if(overlap[ch])WindowOverlap(transformed[ch],*overlap[ch],output[ch]);
            else output[ch].fill(0);
        }
    }
    void ConcealBlock(int repeatLimit,unsigned channels,
        std::span<std::array<float,128>,6> overlap,
        std::span<std::array<float,256>,6> output) {
        std::array<std::array<float,128>*,6> views;
        for(unsigned ch=0;ch<6;++ch)views[ch]=&overlap[ch];
        ConcealBlock(repeatLimit,channels,std::span(views),output);
    }
};
// bed_fadeout 0x37B9C0 applies the reverse synthesis window to the last
// block only. These output operations precede the wrapper's BED_flush.
inline void FadeOutPcm(std::span<float> pcm,unsigned stride=1) {
    if(!stride || pcm.size()<255ull*stride+1)throw std::invalid_argument("Fade output view");
    for(unsigned i=0;i<256;++i)pcm[i*stride]*=SynthesisWindow[255-i];
}
// bed_silence 0x37BAEC writes positive zero to each selected output sample.
inline void SilencePcm(std::span<float> pcm,unsigned blocks,unsigned stride=1) {
    if(!stride || (blocks && pcm.size()<(256ull*blocks-1)*stride+1))
        throw std::invalid_argument("Silence output view");
    for(std::size_t i=0;i<256ull*blocks;++i)pcm[i*stride]=0.0f;
}
}
