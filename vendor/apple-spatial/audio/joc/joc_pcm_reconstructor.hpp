#pragma once
#include <vector>
#include "joc_schedule.hpp"
#include "joc_recovery_policy.hpp"
#include <algorithm>

namespace MagicAapSpatial::AppleJoc {
// Valid 48-kHz, 24-slot PCM route plus short metadata hold. No base concealment,
// resampling or presentation trimming. Output plane zero is delayed LFE;
// subsequent planes are reconstructed JOC signals, before OAM reordering.
class JocPcmReconstructor {
public:
    static constexpr unsigned FrameSamples=FrameSlots*QmfBlockSamples;
    static constexpr unsigned AnalysisDelay=640,LfeDelay=1217;
private:
    std::array<QmfBank,MaxDownmixChannels> analysis_;
    std::array<QmfBank,MaxObjects> synthesis_;
    std::array<QmfPhase,2> phase_;
    std::array<std::array<float,AnalysisDelay>,MaxDownmixChannels> delay_{};
    std::array<float,LfeDelay> lfe_{};
    MatrixSchedule schedule_;
    unsigned delayCursor_=0,lfeCursor_=0,channels_=0;
    unsigned retainedBlocks_=0;
    float gain_=-1;
public:
    void Reset() {
        for(auto& bank:analysis_)bank.Reset();for(auto& bank:synthesis_)bank.Reset();
        for(auto& phase:phase_)phase.Reset();delay_={};lfe_={};schedule_.Reset();
        delayCursor_=lfeCursor_=channels_=retainedBlocks_=0;gain_=-1;
    }
    void ResetAfterAbsence() {
        // Processor metadata reset does not clear the synthesis-bank tail.
        schedule_.Reset();retainedBlocks_=0;gain_=-1;
    }
    std::vector<float> Process(const ParameterFrame& parameters,std::span<const float> base) {
        auto output=ProcessFrame(parameters,base);
        retainedBlocks_=0;
        return output;
    }
    // jocd_process_one_frame input status 7 with prior object state 1:
    // retain metadata, continue QMF/phase/delay histories, and report status 6.
    // The sixth lost six-block frame enters mode 3, whose object/base transition
    // is not implemented here. Do not silently extend the hold past that point.
    std::vector<float> ProcessRetainedMetadata(std::span<const float> base) {
        if(retainedBlocks_>=RecoveryBoundaryBlocks)
            throw std::runtime_error("JOC prolonged metadata loss needs the base transition renderer");
        auto output=ProcessFrame(schedule_.RetainedFrame(),base,true);
        retainedBlocks_+=6;
        return output;
    }
    unsigned RetainedBlocks()const noexcept{return retainedBlocks_;}
    void UpdateRetainedClipGain(unsigned code){schedule_.UpdateRetainedClipGain(code);}
    void AdvanceClipGainWithoutPcm(unsigned code){gain_=DecodeClipGain(code);}
    void FlushAbsentMetadata(std::span<const float> base) {
        std::vector<float> zero(base.size());
        (void)ProcessFrame(schedule_.RetainedFrame(),zero,true);
    }
    // Parser state 3 selects apzerochannels at 0x3AB488 with the configured
    // loss-flush flag. Advance histories using zero input, while the caller
    // emits delayed base PCM. Real input here corrupts the resumed QMF tail.
    void AdvanceMetadataLossTransition(std::span<const float> base) {
        if(retainedBlocks_!=RecoveryBoundaryBlocks)
            throw std::logic_error("JOC base transition requires exactly five retained frames");
        std::vector<float> zero(base.size());
        (void)ProcessFrame(schedule_.RetainedFrame(),zero,true);
        retainedBlocks_+=6;
    }
private:
    std::vector<float> ProcessFrame(const ParameterFrame& parameters,std::span<const float> base,bool retained=false) {
        const unsigned channels=parameters.downmixChannels;
        if((channels!=5 && channels!=7) || parameters.downmixIndex>=Tables::DownmixChannels.size() ||
           unsigned(Tables::DownmixChannels[parameters.downmixIndex])!=channels ||
           base.size()!=std::size_t(channels+1)*FrameSamples)
            throw std::invalid_argument("JOC PCM frame dimensions mismatch");
        if(channels_ && channels_!=channels)throw std::runtime_error("Reset JOC PCM at layout changes");
        if(retained)schedule_.BeginRetained();else schedule_.Begin(parameters);
        channels_=channels;
        const float current=DecodeClipGain(parameters.field8),previous=gain_<0?current:gain_;gain_=current;
        const bool rotate=parameters.downmixIndex==3 || parameters.downmixIndex==4;
        std::vector<float> output(std::size_t(parameters.objectCount+1)*FrameSamples);
        std::array<QmfSlot,MaxDownmixChannels> downmix;
        std::array<QmfSlot,MaxObjects> objects;
        for(unsigned slot=0;slot<FrameSlots;++slot) {
            for(unsigned channel=0;channel<channels;++channel) {
                const unsigned baseChannel=channel<3?channel:channel+1;
                QmfTimeBlock pcm;
                std::copy_n(base.data()+std::size_t(baseChannel)*FrameSamples+slot*QmfBlockSamples,
                    QmfBlockSamples,pcm.begin());
                // 0x3AA988 applies clip gain to the newly appended input in
                // the delay ring. Retained samples keep their earlier gain;
                // applying the new ramp after reading the ring is different
                // whenever the payload's clip-gain code changes.
                ApplyClipGain(pcm,slot,previous,current);
                if(channel!=3 && channel!=4)
                for(unsigned sample=0;sample<QmfBlockSamples;++sample) {
                    const auto at=(delayCursor_+sample)%AnalysisDelay;
                    std::swap(pcm[sample],delay_[channel][at]);
                }
                downmix[channel]=analysis_[channel].Analyze(pcm);
                if(channel==3 || channel==4)phase_[channel-3].Process(std::span(&downmix[channel],1),rotate);
            }
            schedule_.Process(std::span(downmix).first(channels),std::span(objects).first(parameters.objectCount));
            for(unsigned object=0;object<parameters.objectCount;++object)if(parameters.objects[object].active) {
                const auto pcm=synthesis_[object].Synthesize(objects[object]);
                for(unsigned sample=0;sample<QmfBlockSamples;++sample)
                    output[std::size_t(object+1)*FrameSamples+slot*QmfBlockSamples+sample]=std::clamp(pcm[sample]*16.f,-1.f,1.f);
            }
            QmfTimeBlock lfe;
            std::copy_n(base.data()+3*FrameSamples+slot*QmfBlockSamples,QmfBlockSamples,lfe.begin());
            ApplyClipGain(lfe,slot,previous,current);
            for(unsigned sample=0;sample<QmfBlockSamples;++sample) {
                output[slot*QmfBlockSamples+sample]=std::clamp(lfe_[lfeCursor_]*16.f,-1.f,1.f);
                lfe_[lfeCursor_]=lfe[sample];lfeCursor_=(lfeCursor_+1)%LfeDelay;
            }
            delayCursor_=(delayCursor_+QmfBlockSamples)%AnalysisDelay;
        }
        return output;
    }
};
}
