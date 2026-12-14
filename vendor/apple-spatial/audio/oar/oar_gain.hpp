#pragma once
#include "../oam/oam_trim.hpp"
#include <algorithm>
#include <array>
#include <cmath>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::AppleOar {
using Position=std::array<float,3>;
// obj_render_process 0x5ec10c uses float bits 0x41000000 (8), plus
// the trim exponent. TrimProgram already combines mantissa and exponent.
// A decoded OAM gain of 4096 therefore represents unity, not +6 dB.
inline constexpr float kRendererGainScale=8.f;
// AudioCodecs hdr_P2powLP 0x5ebec4. Preserve the low-precision polynomial
// rather than replacing it with a nominally more accurate pow(10, db/20).
inline float TrimPower(float db) {
    if(!std::isfinite(db) || std::abs(db)>256.f)throw std::invalid_argument("Invalid OAR trim");
    const float value=db*0.1660964f;
    const float integral=std::floor(value),fraction=value-integral;
    const float square=fraction*fraction;
    // Three explicit FMADD instructions in hdr_P2powLP. Splitting these
    // products changes low bits even when compiler contraction is disabled.
    const float linear=std::fma(fraction,0.6862793f,1.f);
    const float quadratic=std::fma(square,0.25482178f,linear);
    return std::ldexp(std::fma(fraction*square,0.058898926f,quadratic),int(integral));
}
inline void ValidatePosition(const Position& position) {
    for(float v:position)if(!std::isfinite(v))throw std::invalid_argument("Invalid OAR position");
}
// Inputs are converted native trim parameters, NOT raw OAM trim codes.
// 0x5f8aa4 returns frexp mantissa AND exponent; the decompiler loses the
// exponent store. Their product is the full gain returned here.
inline float ManualTrimGain(const Position& position,const std::array<float,3>& trimDb) {
    ValidatePosition(position);for(float v:trimDb)if(!std::isfinite(v))throw std::invalid_argument("Invalid trim parameter");
    const auto [x,y,z]=position;
    float center=0;
    if(trimDb[2]!=0) {
        const float edge=std::max({std::abs(x-.5f)-.05f,y-.05f,std::abs(z)-.05f});
        center=trimDb[2]*(1.f-std::clamp(edge*10.f,0.f,1.f));
    }
    const float row=y>=.5f?trimDb[0]:(y*trimDb[0])+(y*trimDb[0]);
    return TrimPower(center+(z*trimDb[1]+(1.f-z)*row));
}
inline float AutomaticTrimGain(const Position& position,float trimDb) {
    ValidatePosition(position);
    const float row=std::clamp(position[1]/.6f,0.f,1.f);
    const float height=std::clamp((position[2]-.2f)/.8f,0.f,1.f);
    return TrimPower(trimDb*std::clamp(row+height,0.f,1.f));
}
inline unsigned ZoneConfiguration(unsigned zone) {
    // 0x5ec904: this selects a prebuilt room configuration; it is NOT a
    // speaker bitmask to apply to already computed point gains.
    constexpr std::array<unsigned,6> mapping{4,2,1,3,5,6};
    return zone>=1 && zone<=mapping.size()?mapping[zone-1]:0;
}
struct BalanceCurve {
    std::array<float,4> c{1,0,1,.5f};
    explicit BalanceCurve(int adjustment=0) {
        if(adjustment<-16 || adjustment>16)throw std::invalid_argument("Invalid front/back balance");
        if(!adjustment)return;
        const float slope=(float(16-std::abs(adjustment))/16.f)*.8888889f+.11111111f;
        const float other=2.f-slope,offset=.05f-slope*.05f;
        c=adjustment<0?std::array<float,4>{slope,offset,other,slope*.5f+offset}:
                       std::array<float,4>{other,-offset,slope,other*.5f-offset};
    }
    float Map(float y)const{return y<.5f?c[0]*y+c[1]:c[2]*(y-.5f)+c[3];}
};
inline float BalancePosition(float y,float z,const BalanceCurve& floor,const BalanceCurve& ceiling) {
    if(y<=.05f || y>=.95f || (floor.c[2]==1.f && ceiling.c[2]==1.f))return y;
    return (1.f-z)*floor.Map(y)+z*ceiling.Map(y);
}
struct TrimProgram {
    enum class Mode {Automatic,Disabled,Manual};
    Mode mode=Mode::Automatic;
    std::array<float,3> manualDb{};
    float automaticDb=0;
    BalanceCurve floor,ceiling;
    float Gain(const Position& position,bool bypass)const {
        if(bypass || mode==Mode::Disabled)return 1.f;
        return mode==Mode::Manual?ManualTrimGain(position,manualDb):AutomaticTrimGain(position,automaticDb);
    }
};
// oamd_trans_read_oamdi + omg_panner_program_metadata_set. The selected
// layout index and auto trim level must come from native layout setup.
inline TrimProgram ConfigureTrim(const AppleOam::DimensionalTrim* metadata,int layout,
                                 bool centerPresent,float automaticDb) {
    constexpr std::array<float,17> gainDb{0,6,3,1.5f,.75f,-.75f,-1.5f,-3,-4.5f,-6,-7.5f,-9,-10.5f,-12,-13.5f,-15,-36};
    if(layout<-1 || layout>=int(AppleOam::kDimensionalTrimLayouts))throw std::invalid_argument("Invalid trim layout");
    TrimProgram result;result.automaticDb=automaticDb;
    if(!metadata)return result;
    unsigned automatic=0,disabled=0;
    for(const auto& config:metadata->layouts) {
        if(config.automatic)++automatic;
        else if(config.codes==std::array<int,5>{16,16,16,0,0})++disabled;
    }
    if(automatic==AppleOam::kDimensionalTrimLayouts)return result;
    if(disabled==AppleOam::kDimensionalTrimLayouts) {result.mode=TrimProgram::Mode::Disabled;return result;}
    if(layout<0 || metadata->layouts[layout].automatic)return result;
    const auto& codes=metadata->layouts[layout].codes;
    const auto convert=[&](int code){if(code<0 || code>16)throw std::invalid_argument("Invalid trim code");return gainDb[code==16?0:code+1];};
    result.mode=TrimProgram::Mode::Manual;
    result.manualDb={std::min(convert(codes[1]),0.f),std::min(convert(codes[2]),0.f),centerPresent?convert(codes[0]):0.f};
    result.floor=BalanceCurve(codes[4]);result.ceiling=BalanceCurve(codes[3]);
    return result;
}
}
