#pragma once
#include <array>
#include <vector>
#include <span>
#include <cmath>
#include <algorithm>
#include <stdexcept>

namespace MagicAapSpatial::AppleOar {
// OAR dvlim 48-kHz / 32-sample configuration, linked across all speakers.
// Exact Q15 window at 0x914400 and rate coefficients at 0x914c98.
class OutputLimiter {
    static constexpr unsigned Block=32;
    static constexpr std::array<unsigned,Block> WindowQ15{
        20,177,491,958,1573,2331,3224,4244,5381,6624,7961,9379,10864,12403,13980,15580,
        17188,18788,20365,21904,23389,24807,26144,27387,28524,29544,30437,31195,31810,32277,32591,32748};
    std::vector<float> delay_;
    std::array<float,3> hold_{1,1,1};
    unsigned cursor_=0;
    float previousPeak_=0,gain_=1,adaptive_=1,release_=1;
public:
    explicit OutputLimiter(unsigned channels):delay_(std::size_t(channels)*Block) {
        if(!channels)throw std::invalid_argument("Empty OAR limiter layout");
    }
    void Reset(){std::fill(delay_.begin(),delay_.end(),0.f);hold_={1,1,1};cursor_=0;previousPeak_=0;gain_=adaptive_=release_=1;}
    void Process(std::span<float> planar) {
        if(planar.size()!=delay_.size())throw std::invalid_argument("OAR limiter needs one 32-sample block per speaker");
        float peak=0;for(float x:planar)peak=std::max(peak,std::abs(x));
        const float sensed=adaptive_*std::max(peak,previousPeak_);previousPeak_=peak;
        const float target=sensed>1.f?float(1.0/double(sensed)):1.f;
        float minimum=target;for(float value:hold_)minimum=std::min(minimum,value);
        hold_[cursor_]=target;cursor_=(cursor_+1)%hold_.size();
        const float oldGain=gain_,desired=target*adaptive_;
        float smoothing=target;
        if(desired<gain_)release_=target;
        else {
            constexpr float releaseCoefficient=.911712646484375f;
            smoothing=release_*releaseCoefficient+(minimum-minimum*releaseCoefficient);
            release_=smoothing;
        }
        gain_=desired<oldGain?desired:std::min(desired,std::max(oldGain,adaptive_*smoothing));
        if(smoothing<.84140015f)
            adaptive_=adaptive_*.988525390625f+((adaptive_*smoothing)*1.1884952f)*.011474609375f;
        else adaptive_=.002899169921875f+adaptive_*.997100830078125f;
        // Native multiplies gains by boost=2^-8, then output by2^8. Preserve
        // those operations and its fused window accumulation rather than
        // collapsing them into a different rounding path.
        const float current=gain_*(1.f/256),previous=oldGain*(1.f/256);
        for(unsigned i=0;i<planar.size();++i) {
            const float value=delay_[i];delay_[i]=planar[i];
            const float window=float(WindowQ15[i%Block])/32768.f;
            const float reverse=float(WindowQ15[Block-1-i%Block])/32768.f;
            planar[i]=std::fma(window,value*current,(value*previous)*reverse)*256.f;
        }
    }
};
}
