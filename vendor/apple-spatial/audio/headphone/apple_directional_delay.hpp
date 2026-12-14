#pragma once
#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cstddef>
#include <numbers>
#include <span>
#include <stdexcept>
#include <vector>

namespace MagicAapSpatial {
// Shared prototype for the existing static IR path and the moving delay line.
// AudioDSP 0x18a91c: 11 taps, 128 phases, cutoff .9, Kaiser 80 dB.
// The portable I0 series/sinc designer is retained from the Fixed renderer;
// Apple's recursive sine/table-generation numerical sequence differs.
inline const std::array<float,1409>& AppleDirectionalDelayPrototype() {
    static const auto prototype=[] {
        const auto i0=[](double x) {
            const double q=x*x/4;double sum=1,term=1;
            for(int k=1;k<64;++k) {term*=q/(k*k);sum+=term;if(term<sum*1e-16)break;}
            return sum;
        };
        std::array<float,1409> p{};
        constexpr double beta=(80.-8.7)*.1102;
        const double normalization=i0(beta);
        for(int i=1;i<1408;++i) {
            const double pos=double(i-1-703)/703.;
            const float window=float(i0(beta*std::sqrt(std::max(0.,1-pos*pos)))/normalization);
            const double x=.9*std::numbers::pi*(i-704)/128.;
            p[i]=i==704?.9f:float(.9*std::sin(x)/x*window);
        }
        return p;
    }();
    return prototype;
}

inline std::vector<float> BakeAppleDirectionalDelay(std::span<const float> input,float delay) {
    if(!std::isfinite(delay)||delay<0||delay>65536)
        throw std::invalid_argument("Invalid directional delay");
    const auto& prototype=AppleDirectionalDelayPrototype();
    const int q=int((delay+11.f)*1024.f+.5f)+4-512;
    const int phase=(q&1023)>>3,offset=(q>>10)-10;
    std::vector<float> output(input.size()+std::size_t(offset)+10);
    for(std::size_t i=0;i<input.size();++i)for(int k=0;k<11;++k)
        output[i+offset+k]+=input[i]*prototype[128-phase+128*k];
    return output;
}

// Ordinary single-tap DelayLine types5/7, AudioDSP 0x43da00 / 0x43ea64.
// Delay smoothing is separate from FFT-kernel crossfade. The owner supplies
// smoothing (e.g. exp(-1/tauFrames)); route-specific tau is not assumed here.
// Type7 updates in eight-frame subblocks; a shorter trailing block holds the
// current delay. Type6 read-head crossfade is a different, unimplemented mode.
class AppleDirectionalDelay {
public:
    explicit AppleDirectionalDelay(std::size_t maxDelay,std::size_t subblockFrames=1)
        :maximum_(CheckedMaximum(maxDelay)),history_(std::bit_ceil(maximum_+32)),
         prototype_(&AppleDirectionalDelayPrototype()),subblock_(subblockFrames) {
        if(subblock_!=1&&subblock_!=8)throw std::invalid_argument("Directional delay subblock");
    }
    void SetTarget(float samples) {
        if(!std::isfinite(samples)||samples<0)
            throw std::invalid_argument("Invalid directional delay target");
        target_=std::min(samples,float(maximum_))+11.f; // 0x43d8b4
    }
    void SetSmoothing(float coefficient) {
        if(!std::isfinite(coefficient)||coefficient<0||coefficient>=1)
            throw std::invalid_argument("Invalid directional delay smoothing");
        smoothing_=coefficient;
        linear_=false;
    }
    // Native coefficient 2.7182817459 selects integer, call-duration ramps.
    // Keep the native float and fixed-point states separate: the ordinary
    // block ramp updates only the latter (0x43e830..0x43e854).
    void SetLinearRamp() {linear_=true;}
    float Process(float x) {
        float y;Process(std::span(&x,1),std::span(&y,1));return y;
    }
    void Process(std::span<const float> input,std::span<float> output) {
        if(input.size()!=output.size())throw std::invalid_argument("Directional delay buffer sizes");
        // Only the ordinary native block path is ported. Oversized calls use
        // a separate sample-wise native branch, including for type7.
        if(input.size()>history_.size())throw std::invalid_argument("Directional delay block exceeds ring capacity");
        if(input.empty()) {if(linear_)Snap();return;}
        if(reset_) {Snap();reset_=false;}
        if(linear_) {ProcessLinear(input,output);return;}
        const float coefficient=std::pow(smoothing_,float(subblock_));
        std::size_t offset=0;
        while(offset<input.size()) {
            const bool moving=std::abs(Quantize(current_)-Quantize(target_))>32;
            const auto remaining=input.size()-offset;
            std::size_t n=remaining;
            if(moving&&remaining>=subblock_) {
                current_=std::fma(coefficient,current_-target_,target_);n=subblock_;
            } else if(!moving)current_=target_;
            for(std::size_t i=0;i<n;++i)output[offset+i]=Read(input[offset+i],Quantize(current_));
            offset+=n;
        }
    }
    void Reset() {std::fill(history_.begin(),history_.end(),0.f);position_=0;reset_=true;}
    float CurrentDelay() const {return (linear_?float(integerCurrent_)/1024.f:current_)-11.f;}
private:
    void Snap() {current_=target_;integerCurrent_=Quantize(target_);}
    void ProcessLinear(std::span<const float> input,std::span<float> output) {
        const int target=Quantize(target_);
        // Native block entry compares the retained float state, and loop
        // continuation compares the integer state from entry. Neither is
        // advanced by the integer ramp. Preserve this seemingly odd detail.
        const bool enter=std::abs(Quantize(current_)-target)>32;
        const bool keepGoing=std::abs(integerCurrent_-target)>32;
        std::size_t i=0;
        if(enter)do {
            const auto groups=(input.size()-i)/subblock_;
            if(groups==0)break;
            integerCurrent_+=(target-integerCurrent_)/int(groups);
            for(std::size_t j=0;j<subblock_;++j)
                output[i+j]=Read(input[i+j],integerCurrent_);
            i+=subblock_;
        } while(keepGoing&&i<input.size());
        for(;i<input.size();++i)output[i]=Read(input[i],integerCurrent_);
    }
    float Read(float x,int quantized) {
        history_[position_]=x;
        const int q=quantized+4-512;
        const auto offset=std::size_t((q>>10)-10);
        const int phase=(q&1023)>>3;
        float result=0;
        for(std::size_t k=0;k<11;++k)
            result+=history_[(position_-offset-k)&(history_.size()-1)]*(*prototype_)[128-phase+128*k];
        position_=(position_+1)&(history_.size()-1);
        return result;
    }
    static std::size_t CheckedMaximum(std::size_t n) {
        if(n>65536)throw std::invalid_argument("Directional delay capacity too large");
        return n;
    }
    static int Quantize(float x) {return int(x*1024.f+.5f);}
    std::size_t maximum_,position_=0;
    std::vector<float> history_;
    const std::array<float,1409>* prototype_;
    std::size_t subblock_;
    float target_=11,current_=11,smoothing_=0;
    int integerCurrent_=11*1024;
    bool reset_=true,linear_=false;
};
}
