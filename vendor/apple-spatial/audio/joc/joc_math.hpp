#pragma once
#include <bit>
#include <array>
#include <optional>
#include <cstdint>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::AppleJoc {
inline constexpr std::size_t QmfBlockSamples=64, ClipGainRampSamples=256;
// jocd_process_one_frame converter gain from the eight-bit payload field
// (state word 56). Native SCVTF #15 followed by an exponent-bit construction.
inline float DecodeClipGain(unsigned code) {
    if(code>255)throw std::invalid_argument("Invalid JOC clip gain code");
    const float mantissa=float(((code&31)<<6)|0x800)*(1.f/32768.f);
    return mantissa*std::bit_cast<float>(std::uint32_t((code>>5)<<23)+1031798784u);
}
// apply_clipgain 0x3b51a4: first four 64-sample blocks linearly traverse
// previous -> current gain. Keep iterative single-precision accumulation.
inline void ApplyClipGain(std::span<float,QmfBlockSamples> samples,unsigned block,
                          float previous,float current) {
    const float delta=current-previous;
    if(block>3 || delta==0.f) {for(float& x:samples)x=current*x;return;}
    const float step=delta*(1.f/float(ClipGainRampSamples));
    float gain=previous+step*float(block*QmfBlockSamples);
    for(float& x:samples){x=gain*x;gain=step+gain;}
}
// ddp_udc_int_huff_read 0x383080. Positive entries are child indexes;
// nonpositive leaves decode as bitwise complement, including leaf 0 -> -1.
// Bounds checks are an explicit portable safety boundary.
template<class ReadBit>
std::optional<std::int32_t> ReadHuffman(std::span<const std::array<std::int32_t,2>> tree,ReadBit&& readBit) {
    std::size_t node=0;
    for(std::size_t depth=0;depth<=tree.size();++depth) {
        if(node>=tree.size())throw std::invalid_argument("Invalid JOC Huffman tree");
        const std::optional<bool> bit=readBit();
        if(!bit)return std::nullopt;
        const auto next=tree[node][*bit?1:0];
        if(next<=0)return ~next;
        node=std::size_t(next);
    }
    throw std::invalid_argument("Cyclic JOC Huffman tree");
}
// AudioCodecs ARM64 __jocdec_dequantize, 0x3a9bdc. Confirmed LDRH/MADD/STRH:
// preserve low-16-bit wrapping, rather than saturating or converting to float.
inline void Dequantize(std::span<const std::uint16_t> input,
                       std::span<std::int16_t> output,unsigned mode) {
    constexpr std::uint32_t CoarseStep=410, FineStep=205, Offset=19680;
    if(input.size()!=output.size())throw std::invalid_argument("JOC coefficient size mismatch");
    if(mode>1)return; // Native leaves destination unchanged for other modes.
    const auto step=mode?FineStep:CoarseStep;
    for(std::size_t i=0;i<input.size();++i)
        output[i]=std::bit_cast<std::int16_t>(std::uint16_t(std::uint32_t(input[i])*step-Offset));
}

// reorder_joc_pcm_output, 0x3b1de0: move the first plane to index, shifting
// intervening planes left. -1 zeros that plane, moves it last and drops it.
// Contiguous planar storage adapter; native also supports interleaved stride.
inline unsigned ReorderPlanar(std::span<float> samples,unsigned channels,
                              std::size_t frames,int index) {
    if(!channels || samples.size()/channels!=frames || samples.size()%channels)
        throw std::invalid_argument("JOC PCM dimensions mismatch");
    const bool drop=index==-1;
    if(index< -1 || (!drop && unsigned(index)>=channels))
        throw std::invalid_argument("Invalid JOC PCM reorder index");
    const unsigned target=drop?channels-1:unsigned(index);
    for(std::size_t i=0;i<frames;++i) {
        const float first=drop?0.f:samples[i];
        for(unsigned c=0;c<target;++c)samples[c*frames+i]=samples[(c+1)*frames+i];
        samples[target*frames+i]=first;
    }
    return channels-unsigned(drop);
}
}
