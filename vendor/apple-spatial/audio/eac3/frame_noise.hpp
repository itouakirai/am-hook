#pragma once
#include "bit_reader.hpp"
#include <array>

namespace MagicAapSpatial::Eac3 {
struct AuxiliaryData { bool present{};unsigned bits{};std::size_t start{}; };
// axdd_unp 0x383110. The last 16 bits are CRC; the auxiliary flag is
// two bits before them and its 14-bit length precedes the flag.
inline AuxiliaryData UnpackAuxiliaryData(std::span<const std::uint8_t> bytes) {
    if(bytes.size()<4 || bytes.size()%2)throw std::invalid_argument("Invalid auxiliary frame size");
    const auto end=bytes.size()*8;BitReader flag(bytes,end-18);
    if(!flag.Read(1))return {};
    BitReader length(bytes,end-32);const auto count=length.Read(14);
    if(count>end-32)return {};
    return {true,count,end-32-count};
}
inline std::uint16_t NextFrameNoiseSeed(std::uint16_t seed) {
    return std::uint16_t(1u+47989u*seed);
}
struct FrameNoiseSeeds {
    std::array<std::array<std::uint16_t,6>,6> own{},coupling{};
    std::uint16_t synchronizationSeed{};
    // ACDDPAtmosDecoder::Initialize interleaves the initial own/coupling
    // seeds. sync_noise later fills the two grids in separate passes.
    FrameNoiseSeeds() {
        std::uint16_t seed=1;
        for(unsigned b=0;b<6;++b)for(unsigned ch=0;ch<5;++ch) {
            own[b][ch]=seed=NextFrameNoiseSeed(seed);
            coupling[b][ch]=seed=NextFrameNoiseSeed(seed);
        }
    }
};
inline void SynchronizeFrameNoise(std::span<const std::uint8_t> bytes,const AuxiliaryData& auxiliary,FrameNoiseSeeds& s) {
    const auto end=bytes.size()*8;
    if(end<34 || (auxiliary.present && auxiliary.start<16))throw std::invalid_argument("Truncated noise synchronization seed");
    BitReader bits(bytes,auxiliary.present?auxiliary.start-16:end-34);
    auto seed=std::uint16_t(bits.Read(16));s.synchronizationSeed=seed;
    for(auto& block:s.own)for(unsigned ch=0;ch<5;++ch)block[ch]=seed=NextFrameNoiseSeed(seed);
    for(auto& block:s.coupling)for(unsigned ch=0;ch<5;++ch)block[ch]=seed=NextFrameNoiseSeed(seed);
}
}
