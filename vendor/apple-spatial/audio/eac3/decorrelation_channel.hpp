#pragma once
#include "decorrelation_power.hpp"
#include "decorrelation_level.hpp"
#include "decorrelation_transient.hpp"
#include "decorrelation_envelope.hpp"
#include "decorrelation_mix.hpp"
#include "serialized_allpass.hpp"

namespace MagicAapSpatial::Eac3 {
// One BED decorrelation channel's persistent DSP state. The BED scheduler
// owns the shared cursor, syntax eligibility, band bounds, coefficient family
// and correlation history. Those choices are not inferred here from PCM.
class DecorrelationChannel {
    AllpassHistory input_{},output_{};
    std::array<std::array<float,23>,4> power_{};
    std::array<float,4> levels_{};
    std::array<DecorrelationEnvelope,23> envelopes_{};
    std::array<int,23> polarity_{};
    DecorrelationTransientControl transient_{};
public:
    void Reset()noexcept {
        input_={};output_={};power_={};levels_={};envelopes_={};polarity_={};transient_={};
    }
    // Measurement precedes all-pass processing, as in bed_decfrm. cursor is
    // advanced once per BED block, not once per call/channel.
    void Measure(unsigned cursor,std::span<const float> spectrum,unsigned first,unsigned end,
                 unsigned firstBin,bool adaptive) {
        if(cursor>=4)throw std::invalid_argument("Invalid decorrelation cursor");
        const auto measured=MeasureDecorrelationPower(spectrum,first,end,firstBin);
        power_[cursor]=measured.bands;
        const float level=DecorrelationLevel(measured.groups,DecorrelationPowerGroups[first],
            (end?DecorrelationPowerGroups[end-1]:DecorrelationPowerGroups[first])+1,measured.scaleShift);
        levels_[cursor]=level;
        transient_.Update(DecorrelationTransientAmount(level,levels_[cursor^2]),adaptive);
    }
    float TransientAmount()const noexcept{return transient_.amount;}
    float Level(unsigned cursor)const{return levels_.at(cursor);}
    // Explicit all-pass interval can include still-active previous bands.
    // Decorrelation descriptors f1/f2 both use one block for the energy delay.
    void Allpass(unsigned cursor,std::span<const float,3> coefficients,unsigned begin,unsigned end) {
        if(cursor>=4)throw std::invalid_argument("Invalid decorrelation cursor");
        output_[cursor].fill(0);
        RunSerializedAllpass(begin,end,coefficients,{cursor,(cursor+3)&3,cursor^2,(cursor+1)&3},input_,output_);
    }
    void UpdateEnvelopes(unsigned cursor,unsigned first,unsigned end,std::span<const float,23> correlation) {
        if(cursor>=4 || first>end || end>23)throw std::invalid_argument("Invalid decorrelation envelope interval");
        for(unsigned band=first;band<end;++band) {
            auto& envelope=envelopes_[band];
            envelope.Update(power_[cursor][band],power_[(cursor+3)&3][band]);
            polarity_[band]=UpdateDecorrelationPolarity(polarity_[band],correlation[band],
                envelope.attenuation,transient_.amount);
        }
    }
    // Capture the unmodified spectrum before replacing it with the mix. The
    // native caller conditionally skips capture; make that decision explicit.
    void Capture(unsigned cursor,std::span<const float> spectrum,unsigned begin,unsigned end) {
        if(cursor>=4 || begin>end || end>256 || end>spectrum.size())
            throw std::invalid_argument("Invalid decorrelation capture interval");
        input_[cursor].fill(0);
        std::copy(spectrum.begin()+begin,spectrum.begin()+end,input_[cursor].begin()+begin);
    }
    void Mix(unsigned cursor,std::span<float> spectrum,unsigned first,unsigned end,unsigned firstBin,
             std::span<const float,23> correlation,int direction)const {
        if(cursor>=4 || first>end || end>23)throw std::invalid_argument("Invalid decorrelation mix interval");
        unsigned count=0;for(unsigned band=first;band<end;++band)count+=DecorrelationBandSizes[band];
        if(firstBin>spectrum.size() || count>spectrum.size()-firstBin || firstBin+count>256)
            throw std::invalid_argument("Invalid decorrelation mix spectrum");
        unsigned bin=firstBin;
        for(unsigned band=first;band<end;++band) {
            const auto mix=MakeDecorrelationMix(correlation[band],envelopes_[band].attenuation,
                transient_.amount,polarity_[band],direction);
            const unsigned size=DecorrelationBandSizes[band];
            ApplyDecorrelationMix(spectrum.subspan(bin,size),std::span(output_[cursor]).subspan(bin,size),mix);
            bin+=size;
        }
    }
};
}
