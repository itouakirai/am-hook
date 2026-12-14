#pragma once
#include "bass_tables.hpp"
#include "object_mix.hpp"
#include <algorithm>

namespace MagicAapSpatial::AppleOar {
// oar_process_safe: one filter and gain ramp per signal, shared LFE bus.
// Configuration supplies Apple's cutoff table INDEX (-1 disables extraction),
// not an arbitrary frequency or a guessed speaker-dependent crossover.
struct BassRoutingPolicy {
    unsigned sampleRate=48000,blockSamples=32;
    int cutoffIndex=-1,lfeOutput=-1;
    void Validate()const {
        if(blockSamples!=32 && blockSamples!=40)throw std::invalid_argument("Invalid OAR block size");
        if(cutoffIndex < -1 || cutoffIndex>=int(BassCutoffs.size()) || lfeOutput < -1)
            throw std::invalid_argument("Invalid OAR bass routing");
        if(cutoffIndex>=0)(void)BassFilter(sampleRate,BassCutoffs[cutoffIndex],false);
    }
    static bool IsLfeBed(unsigned nativeType,unsigned bedId) {
        return nativeType==1 && (bedId==4 || bedId==17);
    }
    bool Extract(unsigned nativeType,unsigned bedId)const {
        return cutoffIndex>=0 && lfeOutput>=0 && !IsLfeBed(nativeType,bedId);
    }
    void PrepareSpeakerGains(std::span<float> gains,unsigned nativeType,unsigned bedId)const {
        // Native gain inversion is gated on the configured filter, separately
        // from whether an LFE destination exists (0x5f1ef4).
        // This is the LFE bed, not the non-LFE signals sent to extraction:
        // the native branch tests (type == 1 && (id == 4 || id == 17)).
        if(cutoffIndex>=0 && IsLfeBed(nativeType,bedId))for(float& gain:gains)gain=-gain;
    }
};
class SignalBassRouter {
    BassExtraction filter_;
    AppleObjectMix::GainState gain_;
public:
    void Reset(){filter_.Reset();gain_={};}
    void Update(float target,unsigned remainingRampSamples,unsigned blockSamples,bool metadataChanged) {
        if(blockSamples!=32 && blockSamples!=40)throw std::invalid_argument("Invalid OAR block size");
        gain_.target=target;
        if(!metadataChanged && gain_.remainingBlocks)return;
        const unsigned blocks=AppleObjectMix::RampBlocks(remainingRampSamples,blockSamples);
        if(metadataChanged)gain_.remainingBlocks=blocks;
        if(!metadataChanged || blocks==0) {
            gain_.current=target;gain_.deltaPerBlock=0;
        } else gain_.deltaPerBlock=(target-gain_.current)*(1.f/float(gain_.remainingBlocks));
    }
    // Input/high may alias. A bypass preserves both the shared bass bus and
    // filter history; it must not run a zero-gain filter on an LFE bed.
    void Process(const BassRoutingPolicy& policy,unsigned nativeType,unsigned bedId,
                 std::span<const float> input,std::span<float> bass,std::span<float> high) {
        policy.Validate();
        if(input.size()!=policy.blockSamples || high.size()!=input.size() || bass.size()!=input.size())
            throw std::invalid_argument("OAR bass block size mismatch");
        if(!policy.Extract(nativeType,bedId)) {
            if(input.data()!=high.data())std::copy(input.begin(),input.end(),high.begin());
            return;
        }
        const unsigned cutoff=BassCutoffs[policy.cutoffIndex];
        const float step=(1.f/float(policy.blockSamples))*gain_.deltaPerBlock;
        filter_.Process(input,bass,high,BassFilter(policy.sampleRate,cutoff,false).Coefficients(),
                        BassFilter(policy.sampleRate,cutoff,true).Coefficients(),gain_.current,step);
        // Match the block accumulator, not the rounded per-sample return value.
        if(gain_.remainingBlocks){gain_.current+=gain_.deltaPerBlock;--gain_.remainingBlocks;}
    }
    const AppleObjectMix::GainState& Gain()const{return gain_;}
};
}
