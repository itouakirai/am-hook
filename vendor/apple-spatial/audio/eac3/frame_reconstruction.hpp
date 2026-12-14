#pragma once
#include "frame_unpack.hpp"

namespace MagicAapSpatial::Eac3 {
struct ReconstructedSpectrum {
    std::array<std::array<std::int16_t,SpectralBins*BlocksPerAhtFrame>,6> exponents{};
    std::array<std::array<float,SpectralBins*BlocksPerAhtFrame>,6> mantissas{};
};
struct FrameReconstructionState {
    // Initialize stores scratch+4708 in every block's SPX cache pointer.
    // The cache is shared across channels and blocks, not one cache per channel.
    SpectralExtensionState extension;
};
// FED_run's post-unpack spectral stages. Enhanced coupling phase processing,
// gain, transient processing and synthesis belong to the downstream BED path.
inline void ReconstructFrameSpectrum(const UnpackedFrame& frame,FrameDitherState& dither,
    FrameReconstructionState& state,ReconstructedSpectrum& output) {
    const auto& h=frame.header;
    output={};
    std::array<std::array<std::int16_t,SpectralBins*BlocksPerAhtFrame>,6> mantissas{};
    for(unsigned ch=0;ch<h.channels+unsigned(h.lfe);++ch)
        for(unsigned i=0;i<h.blocks*SpectralBins;++i) {
            const auto& source=frame.channels[ch];
            output.exponents[ch][i]=frame.syntax.channelAht[ch]?source.decoded.coefficients[i].exponent:source.exponents[i];
            mantissas[ch][i]=frame.syntax.channelAht[ch]?source.decoded.coefficients[i].mantissa:source.mantissas[i];
        }
    const auto block=[](auto& values,unsigned b){return std::span(values).subspan(b*SpectralBins,SpectralBins);};
    if(h.audioCodingMode==2)for(unsigned b=0;b<h.blocks;++b) {
        const auto& s=frame.blocks[b];
        const auto end=std::min(s.exponents.channels[0].exponentEnd,s.exponents.channels[1].exponentEnd);
        RematrixStereo(s.rematrix,int(end),block(output.exponents[0],b),block(mantissas[0],b),
            block(output.exponents[1],b),block(mantissas[1],b));
    }
    // Apple walks all blocks of one channel before advancing to the next.
    for(unsigned ch=0;ch<h.channels+unsigned(h.lfe);++ch)for(unsigned b=0;b<h.blocks;++b) {
        const auto& s=frame.blocks[b];const auto& c=s.coupling.strategy;
        auto exponents=block(output.exponents[ch],b),mantissa=block(mantissas[ch],b);
        if(ch<h.channels && c.ordinary.channels[ch].participating) {
            std::array<std::int16_t,SpectralBins> couplingExponents{},couplingMantissas{};
            const auto& source=frame.couplingByChannel[ch];
            for(unsigned i=0;i<SpectralBins;++i) {
                const auto at=b*SpectralBins+i;
                couplingExponents[i]=frame.syntax.couplingAht?source.decoded.coefficients[at].exponent:source.exponents[at];
                couplingMantissas[i]=frame.syntax.couplingAht?source.decoded.coefficients[at].mantissa:source.mantissas[at];
            }
            if(c.enhanced)ReconstructEnhancedCoupling(std::span(c.enhancedBoundaries).first(c.enhancedBandCount+1),
                std::span(s.coupling.enhanced[ch].amplitudes).first(c.enhancedBandCount),
                couplingExponents,couplingMantissas,exponents,mantissa);
            else ReconstructCoupling(c.startBin,c.endBin,c.ordinary.startBand,c.ordinary.channels[ch].coordinates,
                couplingExponents,couplingMantissas,exponents,mantissa);
        }
        SpectralExtensionConfig extension;
        if(ch<h.channels) {
            extension=s.prefix.spx[ch];extension.notch=frame.syntax.notch[ch];extension.notchCode=frame.syntax.notchCode[ch];
        }
        state.extension.randomState=dither.noise.own[b][ch];
        ExtendSpectrum(extension,state.extension,exponents,mantissa,s.exponents.channels[ch].outputEnd,
            block(output.mantissas[ch],b));
        dither.noise.own[b][ch]=state.extension.randomState;
    }
}
}
