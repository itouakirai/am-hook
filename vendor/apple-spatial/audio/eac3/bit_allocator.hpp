#pragma once
#include "bit_allocation_tables.hpp"
#include <algorithm>
#include <cstdlib>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
struct BitAllocationParameters {
    int slowDecay{}, fastDecay{}, slowGain{}, dbPerBit{}, floor{}, coarseSnr{};
    int slowLeak{}, fastLeak{}, fastGain{}, fineSnr{}, sampleRate{}, startBand{};
    bool forceZero{};
};
struct BitAllocationDelta { int16_t offset{}, length{}, code{}; };
// Native ddp_udc_int_btad_process (0x384B14). Buffers use absolute bin/band
// indices. Allocation includes the native end-bin sentinel. No heap storage.
inline int AllocateBits(const BitAllocationParameters& p, int start, int end,
    std::span<const int16_t> exponents, std::span<const int16_t> quantizers,
    std::span<const BitAllocationDelta> deltas, std::span<int16_t> psd,
    std::span<int16_t> masks, std::span<int16_t> allocation, int& endBand,
    std::span<int16_t> histogram = {}) {
    using namespace BitAllocationTables;
    if(start<0 || end<start || end>253 || exponents.size()<size_t(end) ||
       psd.size()<size_t(end) || masks.size()<50 || allocation.size()<=size_t(end) ||
       quantizers.size()!=64 || p.startBand<0 || p.startBand>=50 ||
       p.sampleRate<0 || p.sampleRate>=3 || p.slowDecay<0 || p.slowDecay>=4 ||
       p.fastDecay<0 || p.fastDecay>=4 || p.slowGain<0 || p.slowGain>=4 ||
       p.fastGain<0 || p.fastGain>=8 || p.dbPerBit<0 || p.dbPerBit>=4 ||
       p.floor<0 || p.floor>=8 || (start<end && BandEnds[p.startBand]<=start))
        throw std::invalid_argument("Invalid bit allocation buffers or parameters");
    for(auto d:deltas)if(d.offset<0 || d.length<0 || d.code<0 || d.code>=8)
        throw std::invalid_argument("Invalid bit allocation delta");
    if(!histogram.empty())for(auto q:quantizers)if(q<0 || size_t(q)>=histogram.size())
        throw std::invalid_argument("Invalid bit allocation histogram");
    for(int bin=start;bin<end;++bin)psd[bin]=int16_t(3072-int(exponents[bin])*128);
    int16_t fast=int16_t(p.fastLeak),slow=int16_t(p.slowLeak);
    int lowComp=0,previous=0,band=p.startBand;bool initialized=false;
    for(int bin=start;bin<end;++band) {
        const int stop=std::min(int(BandEnds[band]),end);
        int level=psd[bin],next=bin+1==end?level:psd[bin+1];
        for(++bin;bin<stop;++bin) {
            const int difference=std::min(std::abs(level-int(psd[bin])),510);
            level=std::max(level,int(psd[bin]))+LogAdd[difference/2];
        }
        bool update=initialized;
        if(band<=6) {
            int candidate=level>next?std::max(lowComp,64)-64:lowComp;
            if(level<=next-256)candidate=384;
            if(band!=6 || end!=7)lowComp=candidate;
            if(band>=3 && previous<=level)update=true;
            if(band!=6)previous=level;
        } else {
            int candidate=level>next?std::max(lowComp,64)-64:lowComp;
            if(level<=next-256)candidate=320;
            lowComp=band<=19?candidate:band<=22?std::max(lowComp,128)-128:lowComp;
            update=true;
        }
        int excitation;
        if(update) {
            fast=int16_t(std::max(int(int16_t(level))-FastGain[p.fastGain],int(fast)-FastDecay[p.fastDecay]));
            slow=int16_t(std::max(int(int16_t(level))-SlowGain[p.slowGain],int(slow)-SlowDecay[p.slowDecay]));
            excitation=std::max(int(fast)-lowComp,int(slow));initialized=true;
        } else {
            fast=int16_t(level-FastGain[p.fastGain]);slow=int16_t(level-SlowGain[p.slowGain]);
            excitation=int16_t(level-FastGain[p.fastGain]-lowComp);
        }
        const int knee=level<DbPerBit[p.dbPerBit]?(DbPerBit[p.dbPerBit]-level)/4:0;
        masks[band]=int16_t(std::max(int(HearingThreshold[p.sampleRate*50+band]),excitation+knee));
    }
    endBand=band;
    int deltaBand=p.startBand;
    for(auto d:deltas) {
        deltaBand+=d.offset;
        for(int i=0;i<d.length;++i,++deltaBand) {
            if(deltaBand>=50)return 2050;
            masks[deltaBand]=int16_t(masks[deltaBand]+Delta[d.code]);
        }
    }
    if(p.forceZero)std::fill(allocation.begin()+start,allocation.begin()+end,0);
    else {
        const int floor=Floor[p.floor];
        const int offset=p.coarseSnr*64+p.fineSnr*4-960+floor;
        int bin=start;
        for(band=p.startBand;band<endBand;++band) {
            const int mask=int16_t(masks[band]-offset);
            if(mask>8160)return 2049;
            const int threshold=int16_t((std::max(mask,0)&0x1fe0)+floor);
            const int stop=std::min(int(BandEnds[band]),end);
            for(;bin<stop;++bin) {
                const int index=std::clamp((int(psd[bin])-threshold)>>5,0,63);
                allocation[bin]=quantizers[index];
                if(!histogram.empty())++histogram[allocation[bin]];
            }
        }
    }
    allocation[end]=0x7fff;
    return 0;
}
}
