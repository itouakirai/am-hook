#pragma once
#include "block_syntax.hpp"

namespace MagicAapSpatial::Eac3 {
// Syntax-owned defaults in abkd_blkinit 0x3A4094. Frame-context first-use
// flags and SPX initialization are supplied separately by frame setup.
inline void InitializeBlockSyntax(unsigned channels,bool lfe,BlockSyntaxState& s) {
    if(!channels || channels>5)throw std::invalid_argument("Invalid initial block channels");
    s.rematrix.any=0;s.rematrix.count=0;s.prefix.dynamicRange.fill(0);
    auto& c=s.coupling.strategy;c.firstChannel=0;c.phaseFlags=false;
    c.ordinary.joined={0,0,0,0,0,0,0,0,1,0,1,1,0,1,1,1,1,1};
    s.delta.coupling.strategy=2;s.delta.coupling.count=0;s.allocation.coupling.fastGain=4;
    c.enhanced=false;c.enhancedJoined={0,0,0,0,0,0,0,0,0,1,0,1,0,1,0,1,1,1,0,1,1,1};
    for(unsigned ch=0;ch<channels+unsigned(lfe);++ch) {
        c.ordinary.channels[ch].participating=false;s.allocation.channels[ch].fastGain=4;
        if(ch<5){s.prefix.shortBlocks[ch]=false;s.prefix.dither[ch]=true;s.delta.channels[ch].strategy=2;s.delta.channels[ch].count=0;}
    }
    if(lfe) {
        auto& e=s.exponents.channels[channels];e.outputEnd=7;e.exponentEnd=7;e.gainRange=0;e.effectiveGainRange=0;
        if(channels<5)s.prefix.dither[channels]=false;
    }
    s.skip.present=false;s.skip.byteCount=0;s.skip.payloadOffset=0;s.skip.frame={};
}
// Syntax-owned fields of abkd_copy 0x3A42C4, chnd_copy 0x39C5D4 and
// exmd_copy. Deliberately preserve the destination's update/dirty flags and
// inactive slots. Decoder scratch/allocation caches are outside this state.
inline void CopyBlockSyntax(unsigned channels,bool lfe,unsigned programs,
    const BlockSyntaxState& source,BlockSyntaxState& destination) {
    if(!channels || channels>5 || !programs || programs>2 || source.rematrix.count<0 || source.rematrix.count>4 ||
        source.prefix.bandCount>15 || source.coupling.strategy.enhancedBandCount>22)
        throw std::invalid_argument("Invalid retained block syntax");
    auto& d=destination;const auto& s=source;
    d.rematrix.any=s.rematrix.any;d.rematrix.count=s.rematrix.count;
    std::copy_n(s.rematrix.bands.begin(),s.rematrix.count,d.rematrix.bands.begin());
    d.allocation.commonFineSnr=s.allocation.commonFineSnr;d.allocation.conversionSnr=s.allocation.conversionSnr;
    d.allocation.floor=s.allocation.floor;d.allocation.coarseSnr=s.allocation.coarseSnr;
    d.allocation.slowDecay=s.allocation.slowDecay;d.allocation.fastDecay=s.allocation.fastDecay;
    d.allocation.slowGain=s.allocation.slowGain;d.allocation.dbPerBit=s.allocation.dbPerBit;
    for(unsigned p=0;p<programs;++p)d.prefix.dynamicRange[p]=s.prefix.dynamicRange[p];
    const auto copyAllocation=[](const ChannelBitAllocationState& a,ChannelBitAllocationState& b){b.fastGain=a.fastGain;b.fineSnr=a.fineSnr;};
    const auto copyDelta=[](const ChannelDeltaAllocation& a,ChannelDeltaAllocation& b) {
        b.strategy=a.strategy;b.count=a.count;if(a.count)b.segments=a.segments;
    };
    for(unsigned ch=0;ch<channels+unsigned(lfe);++ch) {
        auto& out=d.exponents.channels[ch];const auto& in=s.exponents.channels[ch];
        out.outputEnd=in.outputEnd;out.exponentEnd=in.exponentEnd;out.bandwidthCode=in.bandwidthCode;
        out.gainRange=in.gainRange;out.effectiveGainRange=in.effectiveGainRange;out.packed=in.packed;
        d.coupling.strategy.ordinary.channels[ch]=s.coupling.strategy.ordinary.channels[ch];
        copyAllocation(s.allocation.channels[ch],d.allocation.channels[ch]);
        if(ch<channels){d.prefix.shortBlocks[ch]=s.prefix.shortBlocks[ch];d.prefix.dither[ch]=s.prefix.dither[ch];copyDelta(s.delta.channels[ch],d.delta.channels[ch]);}
    }
    auto& dc=d.coupling.strategy;const auto& sc=s.coupling.strategy;
    dc.ordinary.coupling=sc.ordinary.coupling;
    if(sc.ordinary.coupling) {
        dc.startCode=sc.startCode;dc.endCode=sc.endCode;dc.ordinary.startBand=sc.ordinary.startBand;dc.ordinary.endBand=sc.ordinary.endBand;
        dc.startBin=sc.startBin;dc.endBin=sc.endBin;d.allocation.slowLeak=s.allocation.slowLeak;d.allocation.fastLeak=s.allocation.fastLeak;
        dc.phaseFlags=sc.phaseFlags;dc.firstChannel=sc.firstChannel;
    }
    dc.ordinary.joined=sc.ordinary.joined;dc.allocationStartBand=sc.allocationStartBand;
    d.exponents.couplingPacked=s.exponents.couplingPacked;
    copyAllocation(s.allocation.coupling,d.allocation.coupling);copyDelta(s.delta.coupling,d.delta.coupling);
    dc.enhanced=sc.enhanced;
    if(sc.enhanced) {
        d.coupling.enhancedExtension=s.coupling.enhancedExtension;
        dc.enhancedStartCode=sc.enhancedStartCode;dc.enhancedEndCode=sc.enhancedEndCode;
        dc.enhancedStartBand=sc.enhancedStartBand;dc.enhancedEndBand=sc.enhancedEndBand;dc.enhancedBandCount=sc.enhancedBandCount;
        std::copy_n(sc.enhancedBoundaries.begin(),sc.enhancedBandCount+1,dc.enhancedBoundaries.begin());
        for(unsigned ch=0;ch<5;++ch) {
            const auto& in=s.coupling.enhanced[ch];auto& out=d.coupling.enhanced[ch];
            std::copy_n(in.amplitudes.begin(),sc.enhancedBandCount,out.amplitudes.begin());
            std::copy_n(in.angles.begin(),sc.enhancedBandCount,out.angles.begin());
            std::copy_n(in.chaos.begin(),sc.enhancedBandCount,out.chaos.begin());
        }
    }
    dc.enhancedJoined=sc.enhancedJoined;d.prefix.spxEnabled=s.prefix.spxEnabled;
    if(s.prefix.spxEnabled) {
        d.prefix.sourceBand=s.prefix.sourceBand;d.prefix.startCode=s.prefix.startCode;d.prefix.endCode=s.prefix.endCode;
        d.prefix.newSpxBandStructure=s.prefix.newSpxBandStructure;d.prefix.startBand=s.prefix.startBand;
        d.prefix.endBand=s.prefix.endBand;d.prefix.bandCount=s.prefix.bandCount;
        std::copy_n(s.prefix.bandSizes.begin(),s.prefix.bandCount,d.prefix.bandSizes.begin());
        for(unsigned ch=0;ch<channels;++ch) {
            auto& out=d.prefix.spx[ch];const auto& in=s.prefix.spx[ch];
            out.newCoordinates=in.newCoordinates;out.blend=in.blend;d.prefix.coordinateMaster[ch]=s.prefix.coordinateMaster[ch];
            std::copy_n(in.coordinates.begin(),s.prefix.bandCount,out.coordinates.begin());
            out.sourceBand=in.sourceBand;out.startBand=in.startBand;out.endBand=in.endBand;
            out.endCode=in.endCode;out.bandCount=in.bandCount;out.bandSizes=in.bandSizes;
        }
    }
    d.prefix.joined=s.prefix.joined;
    for(unsigned ch=0;ch<channels;++ch)d.prefix.spx[ch].enabled=s.prefix.spx[ch].enabled;
    // These flags live in the native frame context, shared across block slots.
    d.prefix.firstSpxCoordinates=s.prefix.firstSpxCoordinates;dc.firstCoordinates=sc.firstCoordinates;
    dc.firstLeak=sc.firstLeak;d.allocation.firstLeak=sc.firstLeak;
}
}
