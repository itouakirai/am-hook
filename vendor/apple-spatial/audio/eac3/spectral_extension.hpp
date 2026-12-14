#pragma once
#include "coupling_reconstruction.hpp"
#include "spectral_extension_tables.hpp"

namespace MagicAapSpatial::Eac3 {
struct SpectralExtensionConfig {
    bool enabled{},newCoordinates{},notch{};
    unsigned sourceBand{},startBand{},endBand{},endCode{},notchCode{},bandCount{};
    std::int16_t blend{};
    std::array<unsigned,15> bandSizes{};
    std::array<CouplingCoordinate,15> coordinates{};
};
struct SpectralExtensionState {
    std::uint16_t randomState{};
    std::array<CouplingCoordinate,15> noise{},tone{};
};
namespace detail {
inline std::int16_t SpxWrap16(int value) {return std::bit_cast<std::int16_t>(std::uint16_t(value));}
inline CouplingCoordinate SpxNormalize(int exponent,std::int32_t value) {
    if(!value)return {24,0};
    const auto shift=unsigned(std::countl_zero(std::uint32_t(value)^(value<0?0xffffffffu:0u))-2);
    return {SpxWrap16(exponent+int(shift)),SpxWrap16(int((std::uint32_t(value)<<shift)>>15))};
}
inline CouplingCoordinate SpxAdd(CouplingCoordinate a,CouplingCoordinate b) {
    if(a.exponent>b.exponent)std::swap(a,b);
    const int difference=int(b.exponent)-a.exponent;
    const int sum=int(a.mantissa)+(difference>15?0:int(b.mantissa)>>difference);
    if(sum!=int(SpxWrap16(sum)))return {SpxWrap16(a.exponent-1),SpxWrap16(sum>>1)};
    if(!sum)return {24,0};
    const auto folded=(std::uint32_t(sum)^(sum<0?0xffffu:0u))<<16;
    const auto shift=unsigned(std::countl_zero(folded)-1);
    return {SpxWrap16(a.exponent+int(shift)),SpxWrap16(int(std::uint32_t(sum)<<shift))};
}
// Integer search used by chnd_decspx, including its truncation before compare.
inline std::int16_t SpxSquareRoot(int target,int divisor=1) {
    int result=0;
    for(int bit=0x4000;bit;bit>>=1) {
        const int candidate=result+bit;
        const int square=(-candidate*candidate)>>15;
        if(square*divisor>=-target)result=candidate;
    }
    return std::int16_t(result);
}
inline CouplingCoordinate SpxSqrtFraction(unsigned fraction) {
    if(!fraction)return {12,0};
    unsigned exponent=unsigned(std::countl_zero(fraction<<16)-1);
    int mantissa=SpxWrap16(int(fraction<<exponent));
    if(exponent&1){mantissa>>=1;--exponent;}
    return {std::int16_t(exponent/2),SpxSquareRoot(mantissa)};
}
}
// chnd_decspx 0x39CFA4 with decoded syntax supplied by the caller. Updates
// spectral exponents/mantissas and the channel's noise/tone and RNG state.
// The original routine converts the first endBin mantissa slots to Q15 float
// after processing. Keep that output separate from the portable integer slots.
inline void ExtendSpectrum(const SpectralExtensionConfig& config,SpectralExtensionState& state,
    std::span<std::int16_t> exponents,std::span<std::int16_t> mantissas,
    unsigned endBin,std::span<float> output) {
    if(endBin>256 || exponents.size()<endBin || mantissas.size()<endBin || output.size()<endBin)
        throw std::invalid_argument("Invalid spectral extension buffers");
    if(config.enabled) {
        if(config.sourceBand>=config.startBand || config.startBand>=config.endBand || config.endBand>17 ||
            config.startBand-config.sourceBand>11 || config.endCode>=8 || config.notchCode>=32 ||
            !config.bandCount || config.bandCount>15 || 25+12*config.endBand>endBin)
            throw std::invalid_argument("Invalid spectral extension bands");
        unsigned total=0;
        for(unsigned b=0;b<config.bandCount;++b) {
            if(!config.bandSizes[b] || config.bandSizes[b]>config.endBand-config.startBand)
                throw std::invalid_argument("Invalid SPX band size");
            total+=config.bandSizes[b];
        }
        if(total!=config.endBand-config.startBand)throw std::invalid_argument("Inconsistent SPX band sizes");
        const unsigned sourceCount=config.startBand-config.sourceBand;
        const unsigned energyCount=std::min(sourceCount,config.endBand-config.startBand);
        const unsigned sourceStart=25+12*config.sourceBand,start=25+12*config.startBand;
        std::array<CouplingCoordinate,11> energies{};
        for(unsigned b=0;b<energyCount;++b) {
            int minimum=24;
            for(unsigned i=0;i<12;++i)minimum=std::min(minimum,int(exponents[sourceStart+12*b+i]));
            int energy=0;
            for(unsigned i=0;i<12;++i) {
                const auto bin=sourceStart+12*b+i;
                const int shift=int(exponents[bin])-minimum;
                if(shift<=15) {
                    const int value=int(mantissas[bin])>>shift;
                    energy+=value*value;
                    if(energy>=0x40000000){energy=int(unsigned(energy)>>2);--minimum;}
                }
            }
            energies[b]=detail::SpxNormalize(2*minimum,energy);
        }
        if(config.newCoordinates) {
            unsigned bin=start;
            for(unsigned b=0;b<config.bandCount;++b) {
                const auto coordinate=config.coordinates[b];
                const auto center=bin+6*config.bandSizes[b];
                const int fraction=detail::SpxWrap16(int(center)*detail::kSpxInverseEndBin[config.endCode]-config.blend);
                if(fraction<=0) {
                    state.noise[b]={24,0};state.tone[b]={detail::SpxWrap16(coordinate.exponent-5),coordinate.mantissa};
                } else {
                    const auto noise=detail::SpxSqrtFraction(unsigned(fraction));
                    const auto tone=detail::SpxSqrtFraction(unsigned(fraction)^0x7fff);
                    const auto product=detail::MultiplyCoupling(coordinate.exponent,coordinate.mantissa,noise.exponent,noise.mantissa);
                    state.noise[b]=detail::MultiplyCoupling(product.exponent,product.mantissa,-6,28378);
                    state.tone[b]=detail::MultiplyCoupling(coordinate.exponent,coordinate.mantissa,int(tone.exponent)-5,tone.mantissa);
                }
                bin+=12*config.bandSizes[b];
            }
        }
        auto notch=[&](unsigned bin,unsigned tap) {
            const auto v=detail::MultiplyCoupling(exponents[bin],mantissas[bin],
                detail::kSpxNotchExponent[3*config.notchCode+tap],detail::kSpxNotchMantissa[3*config.notchCode+tap]);
            exponents[bin]=v.exponent;mantissas[bin]=v.mantissa;
        };
        auto notchEnd=[&](unsigned bin){notch(bin-2,0);notch(bin-1,1);};
        unsigned source=sourceStart,destination=start,sourceBand=0;
        bool reset=true;
        auto translate=[&] {
            for(unsigned j=0;j<12;++j) {
                exponents[destination]=exponents[source];mantissas[destination]=mantissas[source];
                ++destination;++source;
            }
        };
        for(unsigned b=0;b<config.bandCount;++b) {
            if(reset){source=sourceStart;sourceBand=0;}
            auto energy=energies[sourceBand];
            translate();
            if(config.notch && reset)for(unsigned j=0;j<3;++j)notch(destination-12+j,2-j);
            ++sourceBand;
            for(unsigned j=1;j<config.bandSizes[b];++j) {
                if(sourceBand==sourceCount){sourceBand=0;source=sourceStart;}
                energy=detail::SpxAdd(energy,energies[sourceBand]);translate();++sourceBand;
            }
            const unsigned count=12*config.bandSizes[b];
            const auto root=detail::SpxSquareRoot(int(energy.mantissa)>>(energy.exponent&1),int(count));
            const auto noise=detail::MultiplyCoupling(state.noise[b].exponent,state.noise[b].mantissa,int(energy.exponent)>>1,root);
            if(b+1<config.bandCount) {
                reset=sourceBand+config.bandSizes[b+1]>sourceCount;
                if(reset && config.notch)notchEnd(destination);
            }
            for(unsigned i=destination-count;i<destination;++i) {
                state.randomState=std::uint16_t(3u-17547u*state.randomState);
                const auto random=detail::MultiplyCoupling(noise.exponent,noise.mantissa,0,std::bit_cast<std::int16_t>(state.randomState));
                const auto tone=detail::MultiplyCoupling(exponents[i],mantissas[i],state.tone[b].exponent,state.tone[b].mantissa);
                const auto mixed=detail::SpxAdd(random,tone);exponents[i]=mixed.exponent;mantissas[i]=mixed.mantissa;
            }
        }
        if(config.notch)notchEnd(start);
    }
    for(unsigned i=0;i<endBin;++i)output[i]=float(mantissas[i])*0x1p-15f;
}
}
