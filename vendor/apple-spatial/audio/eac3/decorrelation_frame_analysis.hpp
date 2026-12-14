#pragma once
#include "decorrelation_analysis.hpp"
#include "decorrelation_correlation.hpp"
#include "decorrelation_energy.hpp"
#include "decorrelation_statistics.hpp"
#include "decorrelation_target.hpp"
#include "decorrelation_capture_policy.hpp"

namespace MagicAapSpatial::Eac3 {
using DecorrelationBands=std::array<float,23>;
using DecorrelationChannelBands=std::array<DecorrelationBands,6>;
struct DecorrelationAnalysisBlock {
    bool newStrategy=false;
    DecorrelationInterval bands{};
    std::array<bool,6> participating{};
    // Logical channel order, already mapped through gbl_chantab by caller.
    std::array<std::array<float,256>,6> spectrum{};
};
// Frame-level BED analysis. Inputs deliberately retain the native context
// flag and logical channel IDs, whose selection belongs to the BED caller.
class DecorrelationFrameAnalysis {
    std::array<DecorrelationChannelBands,6> correlation_{},targets_{};
    std::array<std::array<DecorrelationAnalysisEnergy,6>,6> energy_{};
    DecorrelationChannelBands previousCorrelation_{},previousTargets_{};
    std::array<bool,6> previousParticipating_{};
    std::array<DecorrelationAnalysisEnergy,6> smoothedEnergy_{};
    float varianceWeight_=0;
    std::uint32_t seed_=0;
public:
    // Supply the traced native initial seed; do not invent a reset seed.
    explicit DecorrelationFrameAnalysis(std::uint32_t seed):seed_(seed){}
    const auto& Targets()const noexcept{return targets_;}
    const auto& Correlations()const noexcept{return correlation_;}
    std::uint32_t Seed()const noexcept{return seed_;}
    float VarianceWeight()const noexcept{return varianceWeight_;}
    // decorr_init clears the adaptive energy/variance accumulator and seed,
    // but retains participation, correlations and target matrices. This is
    // narrower than constructing a new analysis instance.
    void Reinitialize()noexcept {
        smoothedEnergy_={};varianceWeight_=0;seed_=0;
    }
    void Process(std::span<const DecorrelationAnalysisBlock> blocks,unsigned channels,
        unsigned codingMode,std::span<const unsigned> channelIds,bool varianceContextFlag) {
        if(blocks.empty() || blocks.size()>6 || !channels || channels>6 || channelIds.size()!=channels)
            throw std::invalid_argument("Invalid decorrelation frame analysis");
        std::array<DecorrelationAnalysisRange,6> ranges;
        std::array<bool,6> strategies{};
        for(unsigned b=0;b<blocks.size();++b) {
            ranges[b]=DecorrelationAnalysisBands(blocks[b].bands.first,blocks[b].bands.end);
            strategies[b]=blocks[b].newStrategy;
        }
        const auto oldParticipation=previousParticipating_;
        for(unsigned b=0;b<blocks.size();++b) {
            const auto& input=blocks[b];const auto range=ranges[b];
            std::array<float,256> reference{};
            const unsigned begin=DecorrelationAnalysisOffset(range.first),end=DecorrelationAnalysisOffset(range.split);
            for(unsigned ch=0;ch<channels;++ch)if(input.participating[ch]) {
                energy_[b][ch]=MeasureDecorrelationAnalysisEnergy(input.spectrum[ch],range);
                for(unsigned bin=begin;bin<end;++bin)reference[bin]+=input.spectrum[ch][bin];
            }
            for(unsigned ch=0;ch<channels;++ch)if(input.participating[ch]) {
                unsigned bin=begin;
                for(unsigned band=range.first;band<range.split;++band) {
                    const unsigned count=DecorrelationAnalysisSizes[band];
                    float value=DecorrelationCorrelation(std::span(input.spectrum[ch]).subspan(bin,count),
                        std::span(reference).subspan(bin,count));
                    if(previousParticipating_[ch]) {
                        const float previous=b?correlation_[b-1][ch][band]:previousCorrelation_[ch][band];
                        // Correlation smoothing reverses FMA operands relative to power smoothing.
                        value=std::fma(value,0.2f,previous*0.8f);
                    }
                    correlation_[b][ch][band]=value;bin+=count;
                }
            }
            previousParticipating_=input.participating;
        }
        const auto groups=GroupDecorrelationBlocks(std::span(strategies).first(blocks.size()));
        for(unsigned g=0;g<groups.count;++g) {
            const auto group=groups.groups[g];const auto range=ranges[group.first];
            varianceWeight_*=0.5f;
            if(!varianceContextFlag)varianceWeight_+=0.5f;
            const float varianceScale=std::fmax(varianceWeight_,0.1f);
            for(unsigned ch=0;ch<channels;++ch) {
                const unsigned id=channelIds[ch];
                if(!DecorrelationChannelEligible(codingMode,id))continue;
                std::array<float,18> samples{};unsigned count=0;
                for(unsigned b=group.first;b<group.first+group.count;++b)if(blocks[b].participating[ch])
                    for(unsigned band=range.first;band<range.split;++band)samples[count++]=correlation_[b][ch][band];
                const auto statistics=MeasureDecorrelationStatistics(std::span(samples).first(count));
                const float spread=varianceScale*statistics.halfDeviation;
                for(unsigned b=group.first;b<group.first+group.count;++b)if(blocks[b].participating[ch]) {
                    const bool wasActive=b?blocks[b-1].participating[ch]:oldParticipation[ch];
                    auto& smooth=smoothedEnergy_[ch];
                    smooth.below=SmoothDecorrelationValue(energy_[b][ch].below,smooth.below,wasActive);
                    smooth.above=SmoothDecorrelationValue(energy_[b][ch].above,smooth.above,wasActive);
                    const auto bias=EstimateDecorrelationEnergyBias(smooth.below,smooth.above);
                    const auto bands=blocks[group.first].bands;
                    if(bias.forceUnity) {
                        std::fill(targets_[b][ch].begin()+bands.first,targets_[b][ch].begin()+bands.end,1.f);
                        continue;
                    }
                    GenerateDecorrelationBandTargets(targets_[b][ch],bands,statistics.mean,spread,bias.amount,
                        b,group.first,previousTargets_[ch],b?targets_[b-1][ch]:previousTargets_[ch],seed_);
                }
            }
        }
        previousCorrelation_=correlation_[blocks.size()-1];
        previousTargets_=targets_[blocks.size()-1];
    }
};
}
