#pragma once
#include "bitstream_header.hpp"
#include "block_state_copy.hpp"
#include "channel_unpack.hpp"
#include "frame_noise.hpp"

namespace MagicAapSpatial::Eac3 {
// Frame-local unpacking state. Compressed views remain tied to the caller's
// input span. Reconstruction, BED gain/synthesis and recovery are downstream.
struct UnpackedFrame {
    BitstreamHeader header;
    FrameSyntaxState syntax;
    AuxiliaryData auxiliary;
    std::array<BlockSyntaxState,6> blocks;
    std::array<std::size_t,6> blockStart{},mantissaStart{},blockEnd{};
    std::array<SpectralChannelState,6> channels,couplingByChannel;
    std::size_t finalBit{};
    int warning{};
};
struct FrameDitherState {
    FrameNoiseSeeds noise;
    AhtExponentAnalysis analysis{};
};
inline BitAllocationParameters FrameAllocationParameters(const BitstreamHeader& h,
    const BlockSyntaxState& s,const ChannelBitAllocationState& channel,bool coupling) {
    const auto& a=s.allocation;
    return {int(a.slowDecay),int(a.fastDecay),int(a.slowGain),int(a.dbPerBit),int(a.floor),int(a.coarseSnr),
        coupling?int(a.slowLeak):0,coupling?int(a.fastLeak):0,int(channel.fastGain),int(channel.fineSnr),
        int(h.sampleRateCode),coupling?int(s.coupling.strategy.allocationStartBand):0,s.minimumSnr};
}
inline int UnpackFrameChannels(std::span<const std::uint8_t> bytes,FrameDitherState& dither,UnpackedFrame& out) {
    // Value initialization also clears frame-local update flags. RNG and
    // exponent-contour analysis are explicit caller-owned persistent state.
    out.header={};out.syntax={};out.blocks={};out.blockStart={};out.mantissaStart={};out.blockEnd={};
    out.channels={};out.couplingByChannel={};out.finalBit=0;out.warning=0;
    BitReader bits(bytes);auto status=int(UnpackBitstreamHeader(bits,out.header));
    if(status)return status;
    const auto& h=out.header;
    if(bytes.size()!=2*h.frameWords)throw std::invalid_argument("Expected one complete E-AC-3 frame");
    const auto config=MakeFrameSyntaxConfig(h);UnpackFrameSyntax(bits,config,out.syntax);
    out.auxiliary=UnpackAuxiliaryData(bytes);
    if(h.converterSync && !h.streamType)SynchronizeFrameNoise(bytes,out.auxiliary,dither.noise);
    auto& initial=out.blocks[0];InitializeBlockSyntax(h.channels,h.lfe,initial);
    initial.prefix.firstSpxCoordinates.fill(true);initial.coupling.strategy.firstCoordinates.fill(true);
    initial.coupling.strategy.firstLeak=true;initial.allocation.firstLeak=true;
    initial.prefix.joined={0,0,0,0,0,0,0,0,1,0,1,0,1,0,1,0,1};
    SpectralChannelState couplingOutput;
    for(unsigned b=0;b<h.blocks;++b) {
        auto& s=out.blocks[b];const auto& previous=b?out.blocks[b-1]:initial;
        if(b)CopyBlockSyntax(h.channels,h.lfe,h.programs,previous,s);
        auto blockConfig=MakeBlockSyntaxConfig(config,out.syntax,b);blockConfig.bitstreamId=h.bitstreamId;
        out.blockStart[b]=bits.Position();status=UnpackBlockSyntax(bits,blockConfig,s,previous);
        if(status>0){out.finalBit=bits.Position();return status;}
        if(status)out.warning=status;
        out.mantissaStart[b]=bits.Position();OrdinaryMantissaGroups groups;OrdinaryCouplingReplay replay;
        const auto& c=s.coupling.strategy;
        SpectralChannelSyntax coupling{c.startBin,c.endBin,s.exponents.couplingPacked,
            FrameAllocationParameters(h,s,s.allocation.coupling,true),
            std::span(s.delta.coupling.segments).first(s.delta.coupling.count),
            s.allocation.coupling.dirty || s.exponents.couplingStrategy!=0,out.syntax.couplingAht,int(s.exponents.couplingStrategy)};
        for(unsigned ch=0;ch<h.channels+unsigned(h.lfe);++ch) {
            const auto& e=s.exponents.channels[ch];
            const auto deltas=ch<h.channels?std::span<const BitAllocationDelta>(s.delta.channels[ch].segments).first(s.delta.channels[ch].count):std::span<const BitAllocationDelta>{};
            SpectralChannelSyntax own{0,e.exponentEnd,e.packed,FrameAllocationParameters(h,s,s.allocation.channels[ch],false),
                deltas,s.allocation.channels[ch].dirty || e.strategy!=0,out.syntax.channelAht[ch],int(e.strategy)};
            const bool coupled=ch<h.channels && c.ordinary.channels[ch].participating;
            out.channels[ch].decoded.analysis=dither.analysis;
            status=int(UnpackChannelBlock(bits,b,ch,h.channels,coupled,unsigned(c.firstChannel),own,coupling,
                groups,ch<h.channels?std::int16_t(s.prefix.dither[ch]):0,dither.noise.own[b][ch],dither.noise.coupling[b][ch],
                out.channels[ch],couplingOutput,replay));
            if(status){out.finalBit=bits.Position();return status;}
            dither.analysis=out.channels[ch].decoded.analysis;
            if(coupled) {
                // Preserve channel-specific coupling dither before replaying
                // for the next participant. Other blocks stay in shared AHT state.
                auto& dst=out.couplingByChannel[ch];const auto offset=b*SpectralBins;
                std::copy_n(couplingOutput.exponents.begin()+offset,SpectralBins,dst.exponents.begin()+offset);
                std::copy_n(couplingOutput.mantissas.begin()+offset,SpectralBins,dst.mantissas.begin()+offset);
                std::copy_n(couplingOutput.decoded.coefficients.begin()+offset,SpectralBins,dst.decoded.coefficients.begin()+offset);
            }
        }
        out.blockEnd[b]=bits.Position();
    }
    out.finalBit=bits.Position();return out.warning;
}
}
