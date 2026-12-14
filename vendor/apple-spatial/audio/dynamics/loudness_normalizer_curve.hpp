#pragma once
#include "../assets_io/apple_asset.hpp"
#include <array>
#include <bit>
#include <cmath>
#include <algorithm>

namespace MagicAapSpatial {
// Verified static portion of AudioDSP 0x3A98F8 / 0x3AB484. This consumes
// the detector's level in dB, NOT PCM amplitude. Not a complete compressor:
// native detector, gain scheduling, lookahead and limiter remain separate work.
class AppleNormalizerCurve {
public:
    explicit AppleNormalizerCurve(const std::filesystem::path& preset) {
        const auto plist=ReadBinaryPlist(ReadAsset(preset));
        const auto& data=plist.At("data").data;
        const auto be=[&](std::size_t p) {
            if(p+4>data.size())throw std::runtime_error("Truncated normalizer preset");
            return (std::uint32_t(data[p])<<24)|(std::uint32_t(data[p+1])<<16)|(std::uint32_t(data[p+2])<<8)|data[p+3];
        };
        if(data.size()!=380||be(0)!=0||be(4)!=0||be(8)!=46)
            throw std::runtime_error("Unsupported normalizer preset payload");
        std::array<float,45> p{};std::array<bool,45> seen{};bool systemVolumeAlias=false;
        for(std::size_t at=12;at<data.size();at+=8) {
            const auto id=be(at);const float value=std::bit_cast<float>(be(at+4));
            if(!std::isfinite(value))throw std::runtime_error("Nonfinite normalizer parameter");
            if(id==1937141612u) {if(systemVolumeAlias)throw std::runtime_error("Duplicate volume alias");systemVolumeAlias=true;continue;}
            if(id>=p.size()||seen[id])throw std::runtime_error("Invalid normalizer parameter");
            p[id]=value;seen[id]=true;
        }
        if(!std::all_of(seen.begin(),seen.end(),[](bool x){return x;})||!systemVolumeAlias)
            throw std::runtime_error("Missing normalizer parameter");
        // AU IDs differ from DSP offsets: external 2 -> internal 5 (target),
        // external 4 -> internal 3 (max gain), external 9 -> internal 13.
        // 0x556E78 mapping, used through the AU metadata at 0x68B4B0.
        if(p[0]!=1||p[15]!=0||p[30]!=0||p[31]!=1||p[32]!=0||p[37]!=1||p[43]!=0||p[4]!=0||p[9]!=0||p[38]<1||p[38]>100)
            throw std::runtime_error("Unsupported normalizer gain-curve mode");
        const float target=p[2],slope=1.f-1.f/p[38];
        std::array<float,21> knots{};
        for(std::size_t i=0;i<knots.size();++i) {
            const float level=-100.f+5.5f*float(i);
            knots[i]=level<target?0.f:(target-level)*slope;
        }
        // Native cubic B-spline coefficients, descending polynomial order.
        for(std::size_t i=0;i<knots.size();++i) {
            const float prev=knots[i?i-1:0],cur=knots[i],next=knots[std::min(i+1,std::size_t(20))],last=knots[std::min(i,std::size_t(18))+2];
            coefficients_[i]={.5f*cur-prev/6.f-.5f*next+last/6.f,
                              -cur+.5f*prev+.5f*next,
                              -.5f*prev+.5f*next,
                              (2.f/3.f)*cur+prev/6.f+next/6.f};
        }
    }
    float GainDb(float detectorDb) const {
        if(!std::isfinite(detectorDb))throw std::invalid_argument("Nonfinite detector level");
        const float position=(std::clamp(detectorDb,-100.f,10.f)+100.f)*(1.f/5.5f);
        const auto index=std::min(std::size_t(position),std::size_t(20));
        const float t=position-std::floor(position);const auto& c=coefficients_[index];
        return ((c[0]*t+c[1])*t+c[2])*t+c[3];
    }
private:
    std::array<std::array<float,4>,21> coefficients_{};
};
}
