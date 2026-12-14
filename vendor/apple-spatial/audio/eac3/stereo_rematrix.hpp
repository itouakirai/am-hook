#pragma once
#include "bit_reader.hpp"
#include <algorithm>
#include <array>
#include <bit>

namespace MagicAapSpatial::Eac3 {
inline constexpr std::array<int,5> RematrixBoundaries{13,25,37,61,253};
inline constexpr std::array<int,18> SpectralExtensionBoundaries{
    25,37,49,61,73,85,97,109,121,133,145,157,169,181,193,205,217,229};
struct RematrixState {
    std::int16_t newStrategy{};
    std::array<std::int16_t,4> bands{};
    std::int16_t any{},count{};
};
// unprematstr 0x37D630. Preserve previous flags on strategy reuse; inactive
// flags beyond count also survive, matching the native frame structure.
inline int UnpackRematrixStrategy(BitReader& bits,int block,int bitstreamId,
    int channelMode,bool coupling,int couplingStart,bool spectralExtension,
    int spectralExtensionBand,int previousBandCount,RematrixState& state) {
    if(channelMode!=2)return 0;
    state.count=0;
    if(coupling || spectralExtension) {
        if(!coupling && (spectralExtensionBand<0 || spectralExtensionBand>=18))
            throw std::invalid_argument("Invalid spectral extension band");
        const int stop=coupling?couplingStart:SpectralExtensionBoundaries[spectralExtensionBand];
        while(state.count<4 && RematrixBoundaries[state.count]<stop)++state.count;
    } else state.count=4;
    state.newStrategy=std::int16_t(block==0 && bitstreamId>=11 && bitstreamId<=16?1:bits.Read(1));
    if(state.newStrategy) {
        state.any=0;
        for(int i=0;i<state.count;++i) {state.bands[i]=std::int16_t(bits.Read(1));state.any|=state.bands[i];}
        return 0;
    }
    if(block==0)return 4099;
    return state.count==previousBandCount?0:-4097;
}
// mtxd_decexm 0x374F60. Operates on exponent/mantissa pairs before synthesis.
inline void RematrixStereo(const RematrixState& state,int end,
    std::span<std::int16_t> leftExponents,std::span<std::int16_t> leftMantissas,
    std::span<std::int16_t> rightExponents,std::span<std::int16_t> rightMantissas) {
    if(end<0 || end>253 || state.count<0 || state.count>4 ||
       leftExponents.size()<std::size_t(end) || leftMantissas.size()<std::size_t(end) ||
       rightExponents.size()<std::size_t(end) || rightMantissas.size()<std::size_t(end))
        throw std::invalid_argument("Invalid stereo rematrix buffers");
    auto normalize=[](int value,int exponent,std::int16_t& outExponent,std::int16_t& outMantissa) {
        if(value!=std::int16_t(value)) {
            outExponent=std::int16_t(exponent-1);outMantissa=std::int16_t(std::uint32_t(value)>>1);
        } else if(!value) {outExponent=24;outMantissa=0;}
        else {
            const unsigned shift=std::countl_zero((std::uint32_t(value)^(std::uint32_t(std::int16_t(value))>>15))<<16)-1u;
            outMantissa=std::int16_t(std::uint32_t(value)<<shift);
            outExponent=std::int16_t(exponent+shift);
        }
    };
    for(int band=0;band<state.count;++band)if(state.bands[band])
        for(int bin=RematrixBoundaries[band];bin<std::min(end,RematrixBoundaries[band+1]);++bin) {
            const int le=leftExponents[bin],re=rightExponents[bin];
            const int lm=leftMantissas[bin],rm=rightMantissas[bin];
            const int exponent=std::min(le,re);
            const int left=le-exponent>=16?0:lm>>(le-exponent);
            const int right=re-exponent>=16?0:rm>>(re-exponent);
            normalize(left+right,exponent,leftExponents[bin],leftMantissas[bin]);
            normalize(left-right,exponent,rightExponents[bin],rightMantissas[bin]);
        }
}
}
