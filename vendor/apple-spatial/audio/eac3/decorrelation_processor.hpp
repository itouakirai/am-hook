#pragma once
#include "decorrelation_channel.hpp"
#include "decorrelation_filters.hpp"
#include "decorrelation_capture_policy.hpp"
#include "decorrelation_schedule.hpp"

namespace MagicAapSpatial::Eac3 {
// BED channel-loop state. Frame analysis supplies the current targets;
// denormalization/phase reconstruction supplies the spectrum to process.
class DecorrelationProcessor {
    std::array<DecorrelationChannel,6> channels_{};
    DecorrelationFilters filters_{};
    DecorrelationInterval active_{};
    unsigned cursor_=3;
public:
    // decorr_init 0x392B4C resets delayed PCM, envelopes and the shared cursor.
    // Filter directions are configured separately and retain their old values
    // for channels whose current layout does not assign a direction.
    void Reinitialize()noexcept {
        for(auto& channel:channels_)channel.Reset();
        active_={};cursor_=3;
    }
    void Configure(unsigned codingMode,unsigned outputMode,unsigned streamType) {
        filters_.Update(codingMode,outputMode,streamType);
    }
    void BeginBlock()noexcept{cursor_=(cursor_+1)&3;}
    void Process(unsigned channel,unsigned channelId,unsigned codingMode,
        std::span<float,256> spectrum,DecorrelationInterval bands,unsigned firstBin,
        bool coupling,bool participating,bool shortBlock,std::span<const float,23> targets) {
        if(channel>=channels_.size())throw std::invalid_argument("Invalid decorrelation channel");
        auto& state=channels_[channel];
        state.Measure(cursor_,spectrum,bands.first,bands.end,firstBin,coupling && participating && !shortBlock);
        UpdateDecorrelationInterval(active_,bands,coupling);
        const auto bins=DecorrelationBins(active_);
        state.Allpass(cursor_,DecorrelationCoefficients(filters_.family[channel]),bins.first,bins.end);
        state.UpdateEnvelopes(cursor_,bands.first,bands.end,targets);
        const auto policy=SelectDecorrelationCapture(codingMode,channelId,coupling,participating,shortBlock,state.Level(cursor_));
        if(policy.capture) {
            unsigned count=0;
            for(unsigned band=bands.first;band<bands.end;++band)count+=DecorrelationBandSizes[band];
            state.Capture(cursor_,spectrum,firstBin,firstBin+count);
        }
        if(policy.mix)state.Mix(cursor_,spectrum,bands.first,bands.end,firstBin,targets,filters_.direction[channel]);
    }
};
}
